//! 直播间的实时弹幕，通过 WebSocket 接收。

use std::io::{self, Read};
use std::net::{TcpStream, ToSocketAddrs};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use flate2::read::ZlibDecoder;
use serde_json::{Value, json};
use tungstenite::{Message, client_tls};
use videofm_core::Track;

use crate::bilibili::{Bilibili, bad};
use crate::{Comment, Error, Kind};

const INFO: &str = "https://api.live.bilibili.com/xlive/web-room/v1/index/getDanmuInfo";
const CONNECT_TIMEOUT: Duration = Duration::from_secs(8);
/// 每隔这么久醒来一次，看要不要停、该不该发心跳。
const POLL: Duration = Duration::from_secs(2);
const HEARTBEAT: Duration = Duration::from_secs(30);
/// 心跳都没有答复，就当作断了。
const SILENCE: Duration = Duration::from_secs(75);
const MAX_WAIT: Duration = Duration::from_secs(30);
/// 解压后的上限，防止异常数据占满内存。
const MAX_INFLATED: u64 = 8 << 20;

const OP_HEARTBEAT: u32 = 2;
const OP_NOTICE: u32 = 5;
const OP_JOIN: u32 = 7;
const HEADER: usize = 16;

/// 签名时按这个顺序取密钥里的字符。
const ORDER: [usize; 32] = [
    46, 47, 18, 2, 53, 8, 23, 32, 15, 50, 10, 31, 58, 3, 45, 35, 27, 43, 5, 49, 33, 9, 42, 19, 29,
    28, 14, 39, 12, 38, 41, 13,
];

impl Bilibili {
    pub fn live_comments(
        &self,
        track: &Track,
        alive: &dyn Fn() -> bool,
        send: &mut dyn FnMut(Comment),
    ) {
        let mut wait = Duration::from_secs(1);
        while alive() {
            let begin = Instant::now();
            if let Err(e) = self.receive(track, alive, send) {
                eprintln!("直播弹幕断开：{e}");
            }
            wait = match begin.elapsed() > SILENCE {
                true => Duration::from_secs(1),
                false => (wait * 2).min(MAX_WAIT),
            };
            let end = Instant::now() + wait;
            while alive() && Instant::now() < end {
                thread::sleep(Duration::from_millis(200));
            }
        }
    }

    /// 连接一次，直到断开。
    fn receive(
        &self,
        track: &Track,
        alive: &dyn Fn() -> bool,
        send: &mut dyn FnMut(Comment),
    ) -> Result<(), Error> {
        let (user, keys) = self.identity()?;
        let now = SystemTime::now().duration_since(UNIX_EPOCH);
        let now = now.map_or(0, |d| d.as_secs());
        // 参数要按名字排序
        let text = format!("id={}&type=0&web_location=444.8&wts={now}", track.id);
        let data = self.get_url(&format!("{INFO}?{}", sign(&text, &keys)), &[])?;
        let room: u64 = (track.id.parse()).map_err(|_| bad("直播间不存在"))?;
        let join = json!({
            "uid": user, "roomid": room, "protover": 2, "platform": "web", "type": 2,
            "buvid": self.device_id()?, "key": data["token"],
        });

        let hosts = data["host_list"].as_array().into_iter().flatten();
        let mut last = bad("没有可用的弹幕服务器");
        let connected = hosts.into_iter().find_map(|host| {
            let (name, port) = (host["host"].as_str()?, host["wss_port"].as_u64()?);
            match connect(name, port as u16) {
                Ok(socket) => Some(socket),
                Err(e) => {
                    last = bad(&e.to_string());
                    None
                }
            }
        });
        let mut socket = connected.ok_or(last)?;
        let failed = |e: tungstenite::Error| bad(&e.to_string());
        let join = packet(OP_JOIN, join.to_string().as_bytes());
        socket.send(Message::binary(join)).map_err(failed)?;
        let (mut beat, mut heard) = (None::<Instant>, Instant::now());
        while alive() {
            if beat.is_none_or(|at| at.elapsed() > HEARTBEAT) {
                let message = Message::binary(packet(OP_HEARTBEAT, b""));
                socket.send(message).map_err(failed)?;
                beat = Some(Instant::now());
            }
            match socket.read() {
                Ok(Message::Binary(data)) => {
                    heard = Instant::now();
                    notices(&data, &mut |notice| {
                        if let Some(comment) = parse_comment(notice) {
                            send(comment);
                        }
                    });
                }
                Ok(Message::Close(_)) => return Err(bad("弹幕服务器关闭了连接")),
                Ok(_) => {}
                Err(tungstenite::Error::Io(e))
                    if matches!(
                        e.kind(),
                        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                    ) =>
                {
                    if heard.elapsed() > SILENCE {
                        return Err(bad("弹幕服务器没有答复"));
                    }
                }
                Err(e) => return Err(failed(e)),
            }
        }
        Ok(())
    }
}

type Socket = tungstenite::WebSocket<tungstenite::stream::MaybeTlsStream<TcpStream>>;

fn connect(host: &str, port: u16) -> Result<Socket, Box<dyn std::error::Error>> {
    let mut last = None;
    for address in (host, port).to_socket_addrs()? {
        match TcpStream::connect_timeout(&address, CONNECT_TIMEOUT) {
            Ok(stream) => {
                // 握手时不能半途超时
                stream.set_read_timeout(Some(CONNECT_TIMEOUT))?;
                stream.set_write_timeout(Some(CONNECT_TIMEOUT))?;
                let timer = stream.try_clone()?;
                let (socket, _) =
                    client_tls(format!("wss://{host}/sub"), stream).map_err(|e| e.to_string())?;
                timer.set_read_timeout(Some(POLL))?;
                return Ok(socket);
            }
            Err(e) => last = Some(e),
        }
    }
    Err(last.map_or_else(|| "找不到服务器".into(), Into::into))
}

fn sign(query: &str, keys: &str) -> String {
    let keys: Vec<char> = keys.chars().collect();
    let key: String = ORDER.iter().filter_map(|i| keys.get(*i)).collect();
    format!("{query}&w_rid={:x}", md5::compute(format!("{query}{key}")))
}

fn packet(kind: u32, body: &[u8]) -> Vec<u8> {
    let mut out = ((HEADER + body.len()) as u32).to_be_bytes().to_vec();
    out.extend((HEADER as u16).to_be_bytes());
    out.extend(1u16.to_be_bytes());
    out.extend(kind.to_be_bytes());
    out.extend(1u32.to_be_bytes());
    out.extend(body);
    out
}

/// 一条消息里可能有好几个包，也可能整个压缩过。
fn notices(mut data: &[u8], found: &mut dyn FnMut(&Value)) {
    while let Some(head) = data.first_chunk::<HEADER>() {
        let word = |i: usize| u32::from_be_bytes([head[i], head[i + 1], head[i + 2], head[i + 3]]);
        let (size, skip) = (
            word(0) as usize,
            usize::from(head[4]) << 8 | usize::from(head[5]),
        );
        let version = u16::from_be_bytes([head[6], head[7]]);
        let Some(body) = data.get(skip..size).filter(|_| skip >= HEADER) else {
            return;
        };
        if word(8) == OP_NOTICE {
            match version {
                2 => {
                    let mut inner = Vec::new();
                    let mut plain = ZlibDecoder::new(body).take(MAX_INFLATED);
                    // 里面都是没有压缩的包
                    if plain.read_to_end(&mut inner).is_ok() && inner.get(7) != Some(&2) {
                        notices(&inner, found);
                    }
                }
                _ => {
                    if let Ok(notice) = serde_json::from_slice(body) {
                        found(&notice);
                    }
                }
            }
        }
        data = &data[size..];
    }
}

/// 出现的时间由收到的一方决定，这里先填 0。
fn parse_comment(notice: &Value) -> Option<Comment> {
    // 后面可能跟着 `:4:0:2:2:2:0` 这样的参数
    let name = notice["cmd"].as_str()?;
    if name.split(':').next() != Some("DANMU_MSG") {
        return None;
    }
    let info = &notice["info"];
    let head = &info[0];
    let text = info[1].as_str()?.trim();
    let number = |i: usize| head[i].as_u64();
    let comment = Comment {
        at: 0.0,
        kind: match number(1) {
            Some(4) => Kind::Bottom,
            Some(5) => Kind::Top,
            _ => Kind::Scroll,
        },
        size: number(2).unwrap_or(25) as u32,
        color: number(3).unwrap_or(0xff_ffff) as u32 & 0xff_ffff,
        colorful: false,
        user: head[7].as_str().unwrap_or_default().to_owned(),
        text: text.to_owned(),
        weight: 0,
    };
    (!text.is_empty()).then_some(comment)
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::Compression;
    use flate2::write::ZlibEncoder;
    use std::io::Write;

    fn notice(text: &str) -> Vec<u8> {
        let head = json!([0, 5, 25, 14893055, 0, 0, 0, "1a2b"]);
        let body = json!({ "cmd": "DANMU_MSG:4:0", "info": [head, text, [7, "名字"]] });
        packet(OP_NOTICE, body.to_string().as_bytes())
    }

    fn texts(data: &[u8]) -> Vec<String> {
        let mut list = Vec::new();
        notices(data, &mut |n| {
            list.extend(parse_comment(n).map(|c| c.text));
        });
        list
    }

    #[test]
    fn reads_plain_and_packed_comments() {
        let mut inner = notice("一");
        inner.extend(packet(OP_NOTICE, br#"{"cmd":"WATCHED_CHANGE"}"#));
        inner.extend(notice("二"));
        assert_eq!(texts(&inner), ["一", "二"]);
        let mut encoder = ZlibEncoder::new(Vec::new(), Compression::default());
        encoder.write_all(&inner).unwrap();
        let mut packed = packet(OP_NOTICE, &encoder.finish().unwrap());
        packed[7] = 2;
        assert_eq!(texts(&packed), ["一", "二"]);
        // 坏数据不会出错，也不会一直循环
        assert!(texts(&packed[..30]).is_empty());
        assert!(texts(&[0; 64]).is_empty());

        let body: Value = serde_json::from_slice(&notice("顶")[HEADER..]).unwrap();
        let comment = parse_comment(&body).unwrap();
        assert_eq!((comment.kind, comment.color), (Kind::Top, 14893055));
        assert_eq!(comment.user, "1a2b");
    }

    /// 用公开资料里的例子核对签名。
    #[test]
    fn signs_like_the_site() {
        let keys = "7cd084941338484aae1ad9425b84077c4932caff0ff746eab6f01bf08b70ac45";
        let signed = sign("bar=514&foo=114&wts=1702204169&zab=1919810", keys);
        assert!(
            signed.ends_with("&w_rid=8f6f2b5b3d485fe1886cec6a0be8c5d4"),
            "{signed}"
        );
    }

    #[test]
    fn hashes_users() {
        assert_eq!(crate::danmaku::user_hash(123456789), "cbf43926");
    }
}
