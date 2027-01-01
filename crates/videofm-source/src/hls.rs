//! 把 HLS 直播接成一条连续的 FLV，并让时间从零开始。
//!
//! 直接交给播放器时，它只认播放列表里的最近几秒，不能往回看。
//! 接成 MP4 也不行：跳到还没收到的地方时，mpv 会当成已经放完。

use std::io::Write;
use std::net::TcpStream;
use std::thread;
use std::time::{Duration, Instant};

use ureq::Agent;

use crate::remux::Remuxer;

const TIMEOUT: Duration = Duration::from_secs(8);
const POLL: Duration = Duration::from_millis(500);
/// 从倒数第几段开始，要留一点余量才不会卡顿。
const BEHIND: usize = 4;
/// 这么久没有新的一段，就当作断了。
const STALL: Duration = Duration::from_secs(15);

/// 一直转发，直到对方断开、直播中断或 `alive` 返回假。
pub(crate) fn serve(
    stream: &mut TcpStream,
    agent: &Agent,
    headers: &[(String, String)],
    url: &str,
    alive: &dyn Fn() -> bool,
) -> Option<()> {
    let get = |url: &str| {
        let mut request = agent
            .get(url)
            .config()
            .timeout_global(Some(TIMEOUT))
            .build();
        for (name, value) in headers {
            request = request.header(name, value);
        }
        request.call().ok()?.body_mut().read_to_vec().ok()
    };
    let path = url.split('?').next()?;
    let base = &path[..path.rfind('/')? + 1];
    let head = b"HTTP/1.1 200 OK\r\nContent-Type: video/x-flv\r\nConnection: close\r\n\r\n";
    stream.write_all(head).ok()?;
    let mut remuxer: Option<Remuxer> = None;
    let (mut last, mut fresh) = (None, Instant::now());
    while alive() && fresh.elapsed() < STALL {
        let Some(list) = get(url).map(|d| parse(&String::from_utf8_lossy(&d))) else {
            thread::sleep(POLL);
            continue;
        };
        if remuxer.is_none() {
            let Some(init) = list
                .init
                .as_ref()
                .and_then(|name| get(&format!("{base}{name}")))
            else {
                thread::sleep(POLL);
                continue;
            };
            let (new, head) = Remuxer::new(&init)?;
            stream.write_all(&head).ok()?;
            remuxer = Some(new);
        }
        let from = match last {
            None => list.start(),
            // 落后太多，中间的已经没有了
            Some(last) => list
                .segments
                .iter()
                .position(|s| s.number > last)
                .unwrap_or(list.segments.len()),
        };
        for segment in &list.segments[from..] {
            if !alive() {
                return None;
            }
            // 个别取不到就跳过
            if let Some(data) = get(&format!("{base}{}", segment.name)) {
                stream.write_all(&remuxer.as_mut()?.convert(&data)).ok()?;
                fresh = Instant::now();
            }
            last = Some(segment.number);
        }
        thread::sleep(POLL);
    }
    Some(())
}

#[derive(Default)]
struct List {
    init: Option<String>,
    segments: Vec<Segment>,
}

struct Segment {
    number: u64,
    name: String,
    /// 以关键帧开头，可以从这里开始放。
    key: bool,
}

impl List {
    fn start(&self) -> usize {
        let latest = self.segments.len().saturating_sub(BEHIND);
        let before = self.segments[..self.segments.len().min(latest + 1)].iter();
        before
            .rev()
            .position(|s| s.key)
            .map_or(latest, |back| latest - back)
    }
}

fn parse(text: &str) -> List {
    let mut list = List::default();
    let (mut number, mut key) = (0, false);
    for line in text.lines().map(str::trim) {
        if let Some(value) = line.strip_prefix("#EXT-X-MEDIA-SEQUENCE:") {
            number = value.parse().unwrap_or(0);
        } else if let Some(value) = line.strip_prefix("#EXT-X-MAP:URI=\"") {
            list.init = value.split('"').next().map(str::to_owned);
        } else if let Some(value) = line.strip_prefix("#EXT-BILI-AUX:") {
            key = value.split('|').nth(1) == Some("K");
        } else if !line.is_empty() && !line.starts_with('#') {
            list.segments.push(Segment {
                number,
                name: line.to_owned(),
                key,
            });
            number += 1;
            key = false;
        }
    }
    list
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn starts_from_a_key_frame() {
        let list = |keys: &str| {
            let body = keys.chars().enumerate();
            let body: String = body
                .map(|(i, k)| format!("#EXT-BILI-AUX:1|{k}|2\n#EXTINF:1\n{i}.m4s\n"))
                .collect();
            parse(&format!(
                "#EXTM3U\n#EXT-X-MEDIA-SEQUENCE:70\n#EXT-X-MAP:URI=\"h.m4s\"\n{body}"
            ))
        };
        let long = list("KNKNKN");
        assert_eq!(long.init.as_deref(), Some("h.m4s"));
        assert_eq!((long.segments[5].number, long.segments.len()), (75, 6));
        assert_eq!(long.start(), 2);
        assert_eq!(list("KNNNNN").start(), 0);
        assert_eq!(list("NNNNNN").start(), 2);
        assert_eq!(list("K").start(), 0);
        assert_eq!(parse("").start(), 0);
    }
}
