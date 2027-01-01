//! 直播：持续接收 FLV，取出其中的 AAC，加上 ADTS 头交给解码器。

use std::fs::File;
use std::io::{self, BufReader, Read};
use std::sync::Arc;
use std::sync::mpsc::{RecvTimeoutError, sync_channel};
use std::thread;
use std::time::{Duration, Instant};

use ureq::Agent;

use crate::shared::{Shared, Task};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
/// 这么久没有新数据就当作断了。
const STALL: Duration = Duration::from_secs(8);
/// 一条连接最多用这么久，防止卡死的连接一直留着。
const MAX_CONNECTION: Duration = Duration::from_secs(6 * 3600);
/// 连续失败累计到这么多就放弃。断网要多试几次，地址失效则重试几乎没有用。
const MAX_FAILURES: u32 = 9;
const REFUSED: u32 = 4;
const MAX_WAIT: Duration = Duration::from_secs(4);
/// 收到过这么久的数据才算连上了，失败次数重新算。
const SETTLED: Duration = Duration::from_secs(10);
/// 积压超过这么多（约 20 秒）就丢掉，直接听最新的。
const MAX_BACKLOG: usize = 480 << 10;
/// 正常的一帧远小于这个值。
const MAX_TAG: usize = 16 << 20;

/// 一次连接为什么结束了。
struct End {
    reason: String,
    /// 服务器明确拒绝，要重新取地址。
    refused: bool,
}

impl From<String> for End {
    fn from(reason: String) -> Self {
        let refused = false;
        Self { reason, refused }
    }
}

/// 一直接收，直到换歌或者连不上。
pub fn download(shared: &Arc<Shared>, turn: u64, task: &Arc<Task>) {
    let mut failures = 0;
    for attempt in 0.. {
        let begin = Instant::now();
        let end = receive(shared, turn, task, attempt);
        if shared.lock().turn != turn {
            return;
        }
        if begin.elapsed() > SETTLED + STALL {
            failures = 0;
        }
        failures += if end.refused { REFUSED } else { 1 };
        if failures >= MAX_FAILURES {
            let mut state = shared.lock();
            if state.turn == turn {
                state.download = Some(Err(end.reason));
                shared.changed.notify_all();
            }
            return;
        }
        if !end.refused {
            thread::sleep((Duration::from_millis(300) * failures).min(MAX_WAIT));
        }
    }
}

/// 连接一次，直到断开。
fn receive(shared: &Arc<Shared>, turn: u64, task: &Arc<Task>, attempt: usize) -> End {
    let (sender, frames) = sync_channel(256);
    let reader = task.clone();
    // 读取可能一直卡住，所以另开线程，由这边计时
    thread::spawn(move || {
        let url = match reader.urls.len() {
            0 => "",
            count => &reader.urls[attempt % count],
        };
        let result = connect(url, &reader.headers).and_then(|mut stream| {
            let mut flv = Flv::open(&mut stream).map_err(broken)?;
            while let Some(frame) = flv.next().map_err(broken)? {
                if sender.send(Ok(frame)).is_err() {
                    break;
                }
            }
            Ok(())
        });
        if let Err(e) = result {
            let _ = sender.send(Err(e));
        }
    });
    loop {
        match frames.recv_timeout(STALL) {
            Ok(Ok(frame)) => {
                let mut state = shared.lock();
                if state.turn != turn {
                    return String::new().into();
                }
                if state.chunks.iter().map(Vec::len).sum::<usize>() > MAX_BACKLOG {
                    state.chunks.clear();
                }
                state.chunks.push_back(frame);
                shared.changed.notify_all();
            }
            Ok(Err(e)) => return e,
            Err(RecvTimeoutError::Timeout) => return String::from("直播长时间没有数据").into(),
            Err(RecvTimeoutError::Disconnected) => return String::from("直播已中断").into(),
        }
    }
}

fn connect(url: &str, headers: &[(String, String)]) -> Result<Box<dyn Read>, End> {
    if !url.starts_with("http") {
        let file = File::open(url).map_err(|e| End {
            reason: format!("读取失败：{e}"),
            refused: true,
        })?;
        return Ok(Box::new(BufReader::new(file)));
    }
    let config = Agent::config_builder()
        .timeout_connect(Some(CONNECT_TIMEOUT))
        .timeout_recv_response(Some(CONNECT_TIMEOUT))
        .timeout_recv_body(Some(MAX_CONNECTION))
        .build();
    let mut request = Agent::from(config).get(url);
    for (name, value) in headers {
        request = request.header(name, value);
    }
    let response = request.call().map_err(|e| match e {
        ureq::Error::StatusCode(code) => End {
            reason: format!("直播地址已失效（{code}）"),
            refused: code < 500,
        },
        e => format!("网络连接失败：{e}").into(),
    })?;
    Ok(Box::new(BufReader::new(response.into_body().into_reader())))
}

fn broken(error: io::Error) -> End {
    format!("直播已中断：{error}").into()
}

struct Flv<R> {
    input: R,
    /// 取得编码参数之后才有。
    header: Option<Adts>,
}

impl<R: Read> Flv<R> {
    fn open(mut input: R) -> io::Result<Self> {
        let mut head = [0; 9];
        input.read_exact(&mut head)?;
        if !head.starts_with(b"FLV") {
            return Err(io::Error::other("不支持的直播格式"));
        }
        // 文件头后面的部分，以及第一个“上一段长度”
        let rest = u32::from_be_bytes([head[5], head[6], head[7], head[8]]);
        let rest = u64::from(rest.clamp(9, 1024)) - 9 + 4;
        io::copy(&mut input.by_ref().take(rest), &mut io::sink())?;
        Ok(Self {
            input,
            header: None,
        })
    }

    /// 下一帧声音，结束时返回 `None`。
    fn next(&mut self) -> io::Result<Option<Vec<u8>>> {
        loop {
            let mut head = [0; 11];
            match self.input.read_exact(&mut head) {
                Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
                result => result?,
            }
            let size = u32::from_be_bytes([0, head[1], head[2], head[3]]) as usize;
            if size > MAX_TAG {
                return Err(io::Error::other("直播数据有误"));
            }
            let mut body = vec![0; size + 4];
            self.input.read_exact(&mut body)?;
            body.truncate(size);
            // 8 是声音
            if head[0] & 0x1f != 8 || size < 3 {
                continue;
            }
            if body[0] >> 4 != 10 {
                return Err(io::Error::other("不支持的直播音频格式"));
            }
            if body[1] == 0 {
                let header = Adts::parse(&body[2..]);
                self.header = Some(header.ok_or_else(|| io::Error::other("不支持的直播音频格式"))?);
            } else if let Some(header) = self.header {
                let mut frame = header.bytes(size - 2).to_vec();
                frame.extend_from_slice(&body[2..]);
                return Ok(Some(frame));
            }
        }
    }
}

/// 每帧前面要加的编码参数。
#[derive(Debug, Clone, Copy, PartialEq)]
struct Adts {
    /// 从 1 开始，2 是最常见的 LC。
    kind: u8,
    rate: u8,
    channels: u8,
}

impl Adts {
    fn parse(config: &[u8]) -> Option<Self> {
        let bits = (config.iter().take(4)).fold(0u32, |n, b| n << 8 | u32::from(*b));
        let bits = bits.checked_shl(8 * 4u32.saturating_sub(config.len() as u32))?;
        let take = |from: u32, count: u32| (bits >> (32 - from - count) & ((1 << count) - 1)) as u8;
        let (mut kind, rate, channels) = (take(0, 5), take(5, 4), take(9, 4));
        // HE-AAC：真正的编码写在扩展采样率后面
        if matches!(kind, 5 | 29) && take(13, 4) != 15 {
            kind = take(17, 5);
        }
        let valid = (1..=4).contains(&kind) && rate < 13 && (1..=7).contains(&channels);
        valid.then_some(Self {
            kind,
            rate,
            channels,
        })
    }

    fn bytes(self, size: usize) -> [u8; 7] {
        let length = size + 7;
        [
            0xff,
            0xf1,
            (self.kind - 1) << 6 | self.rate << 2 | self.channels >> 2,
            (self.channels & 3) << 6 | (length >> 11) as u8 & 3,
            (length >> 3) as u8,
            (length << 5) as u8 | 0x1f,
            0xfc,
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_codec_settings() {
        let plain = Adts::parse(&[0x12, 0x10]).unwrap();
        assert_eq!((plain.kind, plain.rate, plain.channels), (2, 4, 2));
        // 24 kHz 扩展到 48 kHz 的 HE-AAC
        let high = Adts::parse(&[0x2b, 0x11, 0x88, 0x00]).unwrap();
        assert_eq!((high.kind, high.rate, high.channels), (2, 6, 2));
        assert_eq!(Adts::parse(&[]), None);
        assert_eq!(plain.bytes(456), [0xff, 0xf1, 0x50, 0x80, 0x39, 0xff, 0xfc]);
    }

    #[test]
    fn rejects_other_data() {
        assert!(Flv::open(&b"<html>not found</html>"[..]).is_err());
        assert!(Flv::open(&b"FL"[..]).is_err());
    }
}
