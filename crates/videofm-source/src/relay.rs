//! 在本机转发视频。mpv 只连这里，由我们分段向网站取数据，一条线路出错就换另一条。
//!
//! 直接交给 mpv 不可靠：它会请求“从这里到结尾”，有的线路不接受，而且它不会换线路。

use std::io::{self, BufRead, BufReader, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::Duration;

use ureq::Agent;

use crate::download::{Part, fetch};
use crate::hls;

/// 跳转后第一段取小一点，早些出画面，之后逐段加倍。
const FIRST: u64 = 256 * 1024;
const CHUNK: u64 = 1024 * 1024;
/// 线路有时会突然卡住，这么久没取完一段就换一条。
const PATIENCE: Duration = Duration::from_secs(2);

struct Shared {
    parts: Vec<Part>,
    headers: Vec<(String, String)>,
    agent: Agent,
    closed: AtomicBool,
    /// 转发的是 HLS 直播，内容是播放列表的地址。
    live: Option<String>,
}

/// 丢弃时停止转发。
pub struct Relay {
    address: SocketAddr,
    shared: Arc<Shared>,
}

impl std::fmt::Debug for Relay {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Relay({})", self.address)
    }
}

impl Relay {
    pub(crate) fn open(parts: Vec<Part>, headers: Vec<(String, String)>) -> io::Result<Self> {
        Self::start(parts, headers, None)
    }

    pub(crate) fn open_live(url: String, headers: Vec<(String, String)>) -> io::Result<Self> {
        Self::start(Vec::new(), headers, Some(url))
    }

    fn start(
        parts: Vec<Part>,
        headers: Vec<(String, String)>,
        live: Option<String>,
    ) -> io::Result<Self> {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let address = listener.local_addr()?;
        let config = Agent::config_builder().timeout_connect(Some(Duration::from_secs(4)));
        let shared = Arc::new(Shared {
            parts,
            headers,
            agent: config.build().into(),
            closed: AtomicBool::new(false),
            live,
        });
        let server = shared.clone();
        thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                if server.closed.load(Ordering::Relaxed) {
                    return;
                }
                let server = server.clone();
                // 对方跳转时会直接断开，不算错误
                thread::spawn(move || serve(stream, &server));
            }
        });
        Ok(Self { address, shared })
    }

    /// 第 `index` 个内容的地址。
    pub(crate) fn url(&self, index: usize) -> String {
        format!("http://{}/{index}.mp4", self.address)
    }
}

impl Drop for Relay {
    fn drop(&mut self) {
        self.shared.closed.store(true, Ordering::Relaxed);
        // 连一下，让等待连接的线程醒来退出
        let _ = TcpStream::connect_timeout(&self.address, Duration::from_millis(200));
    }
}

/// 请求的是第几个内容、从哪里到哪里。没有写范围时为 `None`。
type Wanted = (usize, Option<(u64, Option<u64>)>);

fn read_request(stream: &TcpStream) -> Option<Wanted> {
    stream.set_read_timeout(Some(Duration::from_secs(5))).ok()?;
    let (mut index, mut range) = (None, None);
    for line in BufReader::new(stream).lines() {
        let line = line.ok()?;
        if line.is_empty() {
            return Some((index?, range));
        }
        if let Some(path) = line.strip_prefix("GET /") {
            index = Some(path.split('.').next()?.parse().ok()?);
        } else if let Some(value) = line.to_ascii_lowercase().strip_prefix("range:") {
            let (from, to) = value.trim().strip_prefix("bytes=")?.split_once('-')?;
            range = Some((from.parse().ok()?, to.parse().ok()));
        }
    }
    None
}

fn serve(mut stream: TcpStream, shared: &Shared) -> Option<()> {
    let (index, range) = read_request(&stream)?;
    if let Some(url) = &shared.live {
        let alive = || !shared.closed.load(Ordering::Relaxed);
        return hls::serve(&mut stream, &shared.agent, &shared.headers, url, &alive);
    }
    let part = shared.parts.get(index)?;
    let (mut at, last) = range.unwrap_or((0, None));
    let alive = |_| !shared.closed.load(Ordering::Relaxed);
    let get = |at, size| {
        fetch(
            &shared.agent,
            part,
            &shared.headers,
            at,
            (size, PATIENCE),
            &alive,
            0.0,
        )
    };

    let mut size = FIRST;
    let (mut data, total) = match get(at, size) {
        Ok(result) => result,
        Err(e) => {
            eprintln!("视频转发失败：{e}");
            let head = "HTTP/1.1 502 Bad Gateway\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
            return stream.write_all(head.as_bytes()).ok();
        }
    };
    let end = last.map_or(total, |last| total.min(last.saturating_add(1)));
    let status = match range {
        Some(_) => format!(
            "206 Partial Content\r\nContent-Range: bytes {at}-{}/{total}",
            end.saturating_sub(1)
        ),
        None => "200 OK".into(),
    };
    let head = format!(
        "HTTP/1.1 {status}\r\nContent-Type: video/mp4\r\nContent-Length: {}\r\n\
         Accept-Ranges: bytes\r\nConnection: close\r\n\r\n",
        end.saturating_sub(at)
    );
    stream.write_all(head.as_bytes()).ok()?;
    loop {
        data.truncate(end.saturating_sub(at) as usize);
        stream.write_all(&data).ok()?;
        at += data.len() as u64;
        if at >= end || data.is_empty() {
            return Some(());
        }
        size = (size * 2).min(CHUNK);
        data = get(at, size).ok()?.0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;
    use std::sync::atomic::AtomicU32;

    /// 像 Akamai 一样拒绝不限长度的请求。第一条线路总是 403，第二条偶尔 403，还会卡住一次。
    fn site(data: Arc<Vec<u8>>) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let count = AtomicU32::new(0);
        thread::spawn(move || {
            for mut stream in listener.incoming().flatten() {
                let wanted = read_request(&stream);
                let count = count.fetch_add(1, Ordering::Relaxed);
                if count == 3 {
                    thread::spawn(move || {
                        thread::sleep(Duration::from_secs(20));
                        drop(stream);
                    });
                    continue;
                }
                let refuse = count % 4 == 2;
                let Some((1, Some((from, Some(to))))) = wanted.filter(|_| !refuse) else {
                    let _ = stream.write_all(
                        b"HTTP/1.1 403 No\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                    );
                    continue;
                };
                let body = &data[from as usize..data.len().min(to as usize + 1)];
                let head = format!(
                    "HTTP/1.1 206 OK\r\nContent-Length: {}\r\nContent-Range: bytes {from}-{}/{}\r\n\
                     Connection: close\r\n\r\n",
                    body.len(),
                    from as usize + body.len() - 1,
                    data.len()
                );
                let _ = stream.write_all(head.as_bytes());
                let _ = stream.write_all(body);
            }
        });
        url
    }

    #[test]
    fn hides_refusals() {
        let data: Arc<Vec<u8>> =
            Arc::new((0..CHUNK * 8 + 99).map(|i| (i * 7 % 251) as u8).collect());
        let url = site(data.clone());
        let part = Part::new([format!("{url}/0.mp4"), format!("{url}/1.mp4")]);
        let relay = Relay::open(vec![part], Vec::new()).unwrap();
        let begin = std::time::Instant::now();
        let get = |range: &str| {
            let mut request = ureq::get(relay.url(0));
            if !range.is_empty() {
                request = request.header("Range", range);
            }
            let mut response = request.call().unwrap();
            let mut body = Vec::new();
            (response.body_mut().as_reader().read_to_end(&mut body)).unwrap();
            (response.status().as_u16(), body)
        };
        assert!(get("") == (200, data.to_vec()));
        assert!(get("bytes=0-") == (206, data.to_vec()));
        assert!(get("bytes=5000000-") == (206, data[5_000_000..].to_vec()));
        assert!(get("bytes=10-19") == (206, data[10..20].to_vec()));

        assert!(begin.elapsed() < Duration::from_secs(8), "卡住时马上换");

        let address = relay.address;
        drop(relay);
        thread::sleep(Duration::from_millis(100));
        assert!(TcpStream::connect(address).is_err());
    }
}
