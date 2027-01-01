//! 把分段 MP4 换成 FLV 封装，画面和声音的数据不变。

/// 一条轨道，信息来自开头那一段。
#[derive(Debug, Default, Clone)]
struct Track {
    id: u32,
    scale: u64,
    /// 正式内容从这里开始，前面的是编码器补的。
    skip: i64,
    codec: Option<Codec>,
    config: Vec<u8>,
    /// 每帧的默认时长、大小和标志。
    defaults: [u32; 3],
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Codec {
    Aac,
    Avc,
    Hevc,
}

pub(crate) struct Remuxer {
    tracks: Vec<Track>,
    /// 第一帧的时间，单位是毫秒。
    start: Option<f64>,
}

/// 一帧，时间的单位是毫秒。
struct Frame<'a> {
    time: f64,
    /// 显示比解码晚多少。
    delay: f64,
    key: bool,
    codec: Codec,
    data: &'a [u8],
}

impl Remuxer {
    /// 返回 FLV 的开头。没有认识的编码时返回空。
    pub fn new(init: &[u8]) -> Option<(Self, Vec<u8>)> {
        let mut tracks = Vec::new();
        let mut defaults = Vec::new();
        for (kind, body) in blocks(blocks(init).find(|b| b.0 == b"moov")?.1) {
            match kind {
                b"trak" => tracks.push(read_track(body).unwrap_or_default()),
                b"mvex" => {
                    for (_, body) in blocks(body).filter(|b| b.0 == b"trex") {
                        let values = [word(body, 12)?, word(body, 16)?, word(body, 20)?];
                        defaults.push((word(body, 4)?, values));
                    }
                }
                _ => {}
            }
        }
        tracks.retain(|t| t.codec.is_some() && t.scale > 0);
        let has = |audio| {
            tracks
                .iter()
                .any(|t| (t.codec == Some(Codec::Aac)) == audio)
        };
        if tracks.is_empty() {
            return None;
        }
        let kinds = u8::from(has(true)) << 2 | u8::from(has(false));
        let mut out = vec![b'F', b'L', b'V', 1, kinds, 0, 0, 0, 9, 0, 0, 0, 0];
        for track in &mut tracks {
            if let Some((_, values)) = defaults.iter().find(|(id, _)| *id == track.id) {
                track.defaults = *values;
            }
            match track.codec? {
                Codec::Aac => tag(&mut out, 8, 0, &[0xaf, 0], &track.config),
                Codec::Avc => tag(&mut out, 9, 0, &[0x17, 0, 0, 0, 0], &track.config),
                Codec::Hevc => tag(&mut out, 9, 0, b"\x90hvc1", &track.config),
            }
        }
        let remuxer = Self {
            tracks,
            start: None,
        };
        Some((remuxer, out))
    }

    pub fn convert(&mut self, segment: &[u8]) -> Vec<u8> {
        let mut frames = Vec::new();
        for (kind, body) in blocks(segment) {
            if kind == b"moof" {
                // 帧的位置从这个数据块的开头算起
                let base = body.as_ptr() as usize - segment.as_ptr() as usize - 8;
                for (_, body) in blocks(body).filter(|b| b.0 == b"traf") {
                    self.read_fragment(body, &segment[base..], &mut frames);
                }
            }
        }
        frames.sort_by(|a, b| a.time.total_cmp(&b.time));
        let mut out = Vec::with_capacity(segment.len() + frames.len() * 24);
        let Some(first) = frames.first() else {
            return out;
        };
        // 各轨减去同一个起点，声音和画面才不会错开
        let start = *self.start.get_or_insert(first.time);
        for frame in &frames {
            let time = (frame.time - start).round().max(0.0) as u32;
            let delay = (frame.delay.round() as i32).to_be_bytes();
            let kind = if frame.key { 0x10 } else { 0x20 };
            match frame.codec {
                Codec::Aac => tag(&mut out, 8, time, &[0xaf, 1], frame.data),
                Codec::Avc => {
                    let head = [kind | 7, 1, delay[1], delay[2], delay[3]];
                    tag(&mut out, 9, time, &head, frame.data);
                }
                Codec::Hevc => {
                    let mut head = *b"\0hvc1\0\0\0";
                    head[0] = 0x80 | kind | 1;
                    head[5..].copy_from_slice(&delay[1..]);
                    tag(&mut out, 9, time, &head, frame.data);
                }
            }
        }
        out
    }

    /// 数据不完整时，读到哪里算哪里。
    fn read_fragment<'a>(
        &self,
        body: &[u8],
        data: &'a [u8],
        frames: &mut Vec<Frame<'a>>,
    ) -> Option<()> {
        let find = |kind: &[u8]| blocks(body).find(|b| b.0 == kind).map(|b| b.1);
        let head = find(b"tfhd")?;
        let (flags, id) = (word(head, 0)?, word(head, 4)?);
        let track = self.tracks.iter().find(|t| t.id == id)?;
        let mut at = 8;
        at += if flags & 1 != 0 { 8 } else { 0 };
        at += if flags & 2 != 0 { 4 } else { 0 };
        let mut defaults = track.defaults;
        for (i, value) in defaults.iter_mut().enumerate() {
            if flags & (8 << i) != 0 {
                *value = word(head, at)?;
                at += 4;
            }
        }
        let time = find(b"tfdt")?;
        let mut time = match time.first()? {
            1 => number(time, 4, 8)?,
            _ => number(time, 4, 4)?,
        } as i64
            - track.skip;
        let scale = 1000.0 / track.scale as f64;
        let mut from = 0;
        for (_, run) in blocks(body).filter(|b| b.0 == b"trun") {
            let (flags, count) = (word(run, 0)?, word(run, 4)?);
            let mut at = 8;
            let mut next = |on: bool| {
                let value = on.then(|| word(run, at));
                at += if on { 4 } else { 0 };
                // 该有却没有的是坏数据
                match value {
                    Some(None) => Err(()),
                    Some(value) => Ok(value),
                    None => Ok(None),
                }
            };
            if let Some(offset) = next(flags & 1 != 0).ok()? {
                from = offset as usize;
            }
            let mut first = next(flags & 4 != 0).ok()?;
            for _ in 0..count {
                let duration = next(flags & 0x100 != 0).ok()?.unwrap_or(defaults[0]);
                let size = next(flags & 0x200 != 0).ok()?.unwrap_or(defaults[1]) as usize;
                let own = next(flags & 0x400 != 0).ok()?;
                let delay = next(flags & 0x800 != 0).ok()?.unwrap_or(0) as i32;
                let about = own.or(first.take()).unwrap_or(defaults[2]);
                frames.push(Frame {
                    time: time as f64 * scale,
                    delay: f64::from(delay) * scale,
                    key: about & 0x1_0000 == 0,
                    codec: track.codec?,
                    data: data.get(from..from.checked_add(size)?)?,
                });
                from += size;
                time += i64::from(duration);
            }
        }
        Some(())
    }
}

fn read_track(body: &[u8]) -> Option<Track> {
    let mut track = Track::default();
    for (kind, body) in blocks(body) {
        match kind {
            b"tkhd" => track.id = word(body, if body.first()? == &1 { 20 } else { 12 })?,
            b"edts" => {
                let Some((_, list)) = blocks(body).find(|b| b.0 == b"elst") else {
                    continue;
                };
                let skip = match list.first()? {
                    1 => number(list, 16, 8)? as i64,
                    _ => i64::from(word(list, 12)? as i32),
                };
                track.skip = skip.max(0);
            }
            b"mdia" => {
                for (kind, body) in blocks(body) {
                    match kind {
                        b"mdhd" => {
                            let at = if body.first()? == &1 { 20 } else { 12 };
                            track.scale = word(body, at)?.into();
                        }
                        b"minf" => {
                            let table = blocks(body).find(|b| b.0 == b"stbl")?.1;
                            let list = blocks(table).find(|b| b.0 == b"stsd")?.1;
                            let (kind, entry) = blocks(list.get(8..)?).next()?;
                            (track.codec, track.config) = read_codec(kind, entry)?;
                        }
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }
    Some(track)
}

fn read_codec(kind: &[u8], entry: &[u8]) -> Option<(Option<Codec>, Vec<u8>)> {
    let (codec, skip, name) = match kind {
        b"avc1" | b"avc3" => (Codec::Avc, 78, b"avcC"),
        b"hvc1" | b"hev1" => (Codec::Hevc, 78, b"hvcC"),
        b"mp4a" => (Codec::Aac, 28, b"esds"),
        _ => return None,
    };
    let config = blocks(entry.get(skip..)?).find(|b| b.0 == name)?.1;
    let config = match codec {
        Codec::Aac => audio_config(config.get(4..)?)?,
        _ => config,
    };
    Some((Some(codec), config.to_vec()))
}

/// 解码参数在第 5 类描述里，外面还包着第 3、4 类。
fn audio_config(mut data: &[u8]) -> Option<&[u8]> {
    loop {
        let (kind, mut at, mut size) = (*data.first()?, 1, 0);
        loop {
            let byte = *data.get(at)?;
            at += 1;
            size = size << 7 | usize::from(byte & 0x7f);
            if byte & 0x80 == 0 || at > 4 {
                break;
            }
        }
        data = match kind {
            3 => data.get(at + 3..)?,
            4 => data.get(at + 13..)?,
            5 => return data.get(at..at + size),
            _ => data.get(at + size..)?,
        };
    }
}

fn tag(out: &mut Vec<u8>, kind: u8, time: u32, head: &[u8], body: &[u8]) {
    let size = (head.len() + body.len()) as u32;
    let [high, time @ ..] = time.to_be_bytes();
    out.push(kind);
    out.extend(&size.to_be_bytes()[1..]);
    out.extend(time);
    out.extend([high, 0, 0, 0]);
    out.extend(head);
    out.extend(body);
    out.extend((size + 11).to_be_bytes());
}

fn number(data: &[u8], at: usize, size: usize) -> Option<u64> {
    let bytes = data.get(at..at + size)?;
    Some(bytes.iter().fold(0, |n, b| n << 8 | u64::from(*b)))
}

fn word(data: &[u8], at: usize) -> Option<u32> {
    number(data, at, 4).map(|n| n as u32)
}

/// 依次取出各个数据块的类型和内容。
fn blocks(mut data: &[u8]) -> impl Iterator<Item = (&[u8], &[u8])> {
    std::iter::from_fn(move || {
        let size = word(data, 0)? as usize;
        let (head, size) = match size {
            0 => (8, data.len()),
            1 => (16, number(data, 8, 8)? as usize),
            _ => (8, size),
        };
        let kind = data.get(4..8)?;
        let body = data.get(head..size)?;
        data = &data[size..];
        Some((kind, body))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    /// 用 ffmpeg 生成分段 MP4，换成 FLV 后每一帧的内容和时间都要一样。
    #[test]
    fn keeps_every_frame() {
        let dir = std::env::temp_dir().join(format!("videofm-remux-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = |name: &str| dir.join(name).to_string_lossy().into_owned();
        for (encoder, tag) in [("libx264", "avc1"), ("libx265", "hvc1")] {
            let made = Command::new("ffmpeg")
                .args(["-v", "error", "-y", "-f", "lavfi", "-i"])
                .arg("testsrc2=s=320x180:r=30:d=3")
                .args(["-f", "lavfi", "-i", "sine=r=48000:d=3", "-c:v", encoder])
                .args([
                    "-tag:v",
                    tag,
                    "-g",
                    "30",
                    "-c:a",
                    "aac",
                    "-output_ts_offset",
                    "5000",
                ])
                .args(["-movflags", "frag_keyframe+empty_moov+default_base_moof"])
                .arg(path("a.mp4"))
                .status();
            if !made.is_ok_and(|s| s.success()) {
                eprintln!("没有 ffmpeg，跳过");
                return;
            }
            let data = std::fs::read(path("a.mp4")).unwrap();
            let split = data.windows(4).position(|w| w == b"moof").unwrap() - 4;
            let (mut remuxer, mut out) = Remuxer::new(&data[..split]).unwrap();
            out.extend(remuxer.convert(&data[split..]));
            std::fs::write(path("a.flv"), out).unwrap();
            let frames = |name: &str, stream: &str| {
                let out = Command::new("ffmpeg")
                    .args(["-v", "error", "-i", &path(name), "-map", stream])
                    .args(["-f", "framemd5", "-"])
                    .output()
                    .unwrap();
                assert!(
                    out.stderr.is_empty(),
                    "{}",
                    String::from_utf8_lossy(&out.stderr)
                );
                let text = String::from_utf8(out.stdout).unwrap();
                let hashes = text.lines().filter(|l| !l.starts_with('#'));
                let hashes = hashes.filter_map(|l| l.rsplit(',').next());
                hashes.map(|h| h.trim().to_owned()).collect::<Vec<_>>()
            };
            let video = frames("a.flv", "0:v");
            assert_eq!(video.len(), 90);
            assert_eq!(video, frames("a.mp4", "0:v"));
            // 开头补的那一小段可能去掉，也可能留着
            let (new, old) = (frames("a.flv", "0:a"), frames("a.mp4", "0:a"));
            assert!(
                new.len().abs_diff(old.len()) <= 1,
                "{} {}",
                new.len(),
                old.len()
            );
            assert!(new.ends_with(&old[2..]));

            // 坏数据不会出错
            for cut in [split + 5, split + 60, split + 200, data.len() - 50] {
                remuxer.convert(&data[split..cut]);
            }
            for cut in (0..split).step_by(7) {
                let _ = Remuxer::new(&data[..cut]);
            }
        }
        let _ = std::fs::remove_dir_all(dir);
    }
}
