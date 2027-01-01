//! 音频的分段表：哪一段从第几秒开始、在哪里下载。
//!
//! 支持两种来源：带索引（`sidx`）的分段 MP4，以及 HLS 的 AAC 播放列表。
//! 有了分段表，跳到任何位置都只需要下载那一段。

use std::ops::Range;

use crate::net::Client;

/// 开头先取这么多，通常已经包含完整的索引。
const HEAD: u64 = 64 << 10;
/// 索引再大也不该超过这个值。
const MAX_HEAD: u64 = 4 << 20;

#[derive(Debug, Clone, PartialEq)]
pub struct Part {
    pub start: f64,
    /// 为空表示和音频同一个地址。
    pub url: Option<String>,
    pub range: Option<Range<u64>>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Layout {
    pub kind: Kind,
    /// 每次从中间开始解码，都要先送上这一段。
    pub init: Vec<u8>,
    pub parts: Vec<Part>,
    pub duration: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Mp4,
    Aac,
}

impl Layout {
    pub fn open(client: &Client, alive: impl Fn() -> bool) -> Result<Self, String> {
        let url = client.main();
        let path = url.split('?').next().unwrap_or(url);
        let layout = if path.ends_with(".m3u8") {
            let text = client.get(None, None, alive)?;
            parse_playlist(&String::from_utf8_lossy(&text), url)
        } else {
            let mut size = HEAD;
            loop {
                let head = client.get(None, Some(0..size), &alive)?;
                match parse_mp4(&head) {
                    Parsed::Done(layout) => break Some(layout),
                    Parsed::More(need) if need <= MAX_HEAD && head.len() as u64 == size => {
                        size = need;
                    }
                    _ => break None,
                }
            }
        };
        layout
            .filter(|l| !l.parts.is_empty())
            .ok_or_else(|| "不支持的音频格式".into())
    }

    /// 第 `seconds` 秒在哪一段。
    pub fn find(&self, seconds: f64) -> usize {
        self.parts
            .partition_point(|p| p.start <= seconds)
            .saturating_sub(1)
    }
}

#[derive(Debug)]
enum Parsed {
    Done(Layout),
    /// 至少要取到这个长度。
    More(u64),
    Unsupported,
}

fn number(data: &[u8], at: usize, size: usize) -> Option<u64> {
    let bytes = data.get(at..at + size)?;
    Some(bytes.iter().fold(0, |n, b| n << 8 | u64::from(*b)))
}

/// 依次查看最外层的数据块，直到遇到索引。
fn parse_mp4(data: &[u8]) -> Parsed {
    let mut at = 0;
    let mut init = 0;
    loop {
        let (Some(size), Some(kind)) = (number(data, at, 4), data.get(at + 4..at + 8)) else {
            return Parsed::More((data.len() as u64).saturating_mul(2).max(at as u64 + HEAD));
        };
        let size = match size {
            1 => number(data, at + 8, 8).unwrap_or(0),
            size => size,
        };
        let Some(end) = at.checked_add(size as usize).filter(|_| size >= 8) else {
            return Parsed::Unsupported;
        };
        match kind {
            b"moov" => init = end,
            b"sidx" if init == 0 => return Parsed::Unsupported,
            b"sidx" => {
                let Some(body) = data.get(at + 8..end) else {
                    return Parsed::More(end as u64);
                };
                return match parse_index(body, end as u64) {
                    Some((parts, duration)) => Parsed::Done(Layout {
                        kind: Kind::Mp4,
                        init: data[..init].to_vec(),
                        parts,
                        duration,
                    }),
                    None => Parsed::Unsupported,
                };
            }
            // 没有索引
            b"moof" | b"mdat" => return Parsed::Unsupported,
            _ => {}
        }
        at = end;
    }
}

/// `after` 是索引之后的位置，分段从那里算起。
fn parse_index(body: &[u8], after: u64) -> Option<(Vec<Part>, f64)> {
    let wide = body.first()? != &0;
    let timescale = number(body, 8, 4).filter(|t| *t > 0)? as f64;
    let size = if wide { 8 } else { 4 };
    let mut offset = after + number(body, 12 + size, size)?;
    let at = 12 + size * 2;
    let count = number(body, at + 2, 2)? as usize;
    let mut time = 0;
    let mut parts = Vec::with_capacity(count);
    for i in 0..count {
        let entry = at + 4 + i * 12;
        let length = number(body, entry, 4)?;
        // 最高位表示指向另一张索引，音频不会这样用
        if length >> 31 != 0 {
            return None;
        }
        let duration = number(body, entry + 4, 4)?;
        parts.push(Part {
            start: time as f64 / timescale,
            url: None,
            range: Some(offset..offset + length),
        });
        offset += length;
        time += duration;
    }
    Some((parts, time as f64 / timescale))
}

fn parse_playlist(text: &str, base: &str) -> Option<Layout> {
    // 加密的、或者还在直播的都放不了
    if !text.starts_with("#EXTM3U")
        || text.contains("#EXT-X-KEY")
        || !text.contains("#EXT-X-ENDLIST")
    {
        return None;
    }
    let (mut parts, mut time, mut length) = (Vec::new(), 0.0, 0.0);
    for line in text.lines().map(str::trim) {
        if let Some(info) = line.strip_prefix("#EXTINF:") {
            length = info.split(',').next()?.parse().ok()?;
        } else if !line.is_empty() && !line.starts_with('#') {
            parts.push(Part {
                start: time,
                url: Some(join(base, line)),
                range: None,
            });
            time += length;
        }
    }
    Some(Layout {
        kind: Kind::Aac,
        init: Vec::new(),
        parts,
        duration: time,
    })
}

fn join(base: &str, path: &str) -> String {
    if path.contains("://") || path.starts_with('/') && !base.starts_with("http") {
        return path.to_owned();
    }
    let base = base.split('?').next().unwrap_or(base);
    let root = base.find("://").map_or(0, |i| i + 3);
    let end = if path.starts_with('/') {
        base[root..].find('/').map_or(base.len(), |i| root + i)
    } else {
        base.rfind('/').map_or(0, |i| i + 1)
    };
    format!("{}{path}", &base[..end])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_a_playlist() {
        let text = "#EXTM3U\n#EXT-X-VERSION:3\n#EXTINF:5.5,\nhttps://a/1.aac\n#EXTINF:4,\n2.aac\n#EXTINF:1,\n/3.aac\n#EXT-X-ENDLIST\n";
        let layout = parse_playlist(text, "https://b/x/list.m3u8?k=/1").unwrap();
        let urls: Vec<_> = layout
            .parts
            .iter()
            .map(|p| p.url.as_deref().unwrap())
            .collect();
        assert_eq!(
            urls,
            ["https://a/1.aac", "https://b/x/2.aac", "https://b/3.aac"]
        );
        assert_eq!(layout.duration, 10.5);
        for (at, part) in [(0.0, 0), (5.4, 0), (5.5, 1), (9.5, 2), (99.0, 2)] {
            assert_eq!(layout.find(at), part, "{at}");
        }
        assert_eq!(parse_playlist("<html>", ""), None);
        assert_eq!(parse_playlist("#EXTM3U\n#EXTINF:5,\na.ts\n", ""), None);
    }

    #[test]
    fn broken_data_is_rejected() {
        assert!(matches!(
            parse_mp4(b"<!doctype html>"),
            Parsed::More(_) | Parsed::Unsupported
        ));
        assert!(matches!(parse_mp4(&[0; 64]), Parsed::Unsupported));
        assert!(matches!(
            parse_mp4(&[0xff; 64]),
            Parsed::More(_) | Parsed::Unsupported
        ));
    }
}
