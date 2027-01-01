//! 播放器：控制一个 mpv 进程，只管播放给它的地址。

mod channel;
mod spectrum;

use std::collections::HashMap;
use std::fmt;
use std::io::{BufRead, BufReader, Write};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{Receiver, Sender, channel as queue};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

pub use spectrum::BANDS;

const REPLY_TIMEOUT: Duration = Duration::from_secs(3);

/// 一次 [`Player::load`] 的编号，用来分清事件属于哪一首。
pub type Entry = i64;

#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    /// 已经出声。
    Started,
    /// 自然播完。
    Finished(Entry),
    Failed(Entry, String),
    /// mpv 退出了，这个播放器不能再用。
    Exited,
}

#[derive(Debug, Clone)]
pub struct Error(pub String);

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Error {}

type Reply = Result<Value, Error>;

/// 等待回复的命令。通道断开后为 `None`，新命令立即失败。
type Pending = Arc<Mutex<Option<HashMap<u64, Sender<Reply>>>>>;

pub struct Player {
    child: Child,
    writer: Mutex<(channel::Stream, u64)>,
    pending: Pending,
}

impl Player {
    /// 启动 mpv。`extra` 是附加的 mpv 参数。
    pub fn spawn(extra: &[&str]) -> Result<(Self, Receiver<Event>), Error> {
        let mut command = Command::new("mpv");
        command
            .args([
                "--no-config",
                "--idle=yes",
                "--no-video",
                "--no-terminal",
                "--ytdl=no",
                "--cache=yes",
                "--demuxer-max-bytes=32MiB",
                "--demuxer-max-back-bytes=16MiB",
                "--audio-client-name=ybfm",
            ])
            .args(extra)
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        let (child, stream) = channel::spawn(&mut command).map_err(|e| match e.kind() {
            std::io::ErrorKind::NotFound => Error("没有找到 mpv，请先安装".into()),
            _ => Error(format!("mpv 启动失败：{e}")),
        })?;
        let pending = Pending::new(Mutex::new(Some(HashMap::new())));
        let (sender, events) = queue();
        // 先包成 Player，后面出错时 Drop 会收拾 mpv
        let reader = stream.try_clone();
        let player = Self {
            child,
            writer: Mutex::new((stream, 0)),
            pending: pending.clone(),
        };
        let reader = reader.map_err(|e| Error(e.to_string()))?;
        thread::spawn(move || read_loop(reader, &pending, &sender));
        player.command(json!(["get_property", "mpv-version"]))?;
        Ok((player, events))
    }

    fn command(&self, command: Value) -> Reply {
        let (sender, reply) = queue();
        let id = {
            let mut writer = lock(&self.writer);
            writer.1 += 1;
            let id = writer.1;
            lock(&self.pending)
                .as_mut()
                .ok_or_else(gone)?
                .insert(id, sender);
            let line = format!("{}\n", json!({ "command": command, "request_id": id }));
            writer.0.write_all(line.as_bytes()).map_err(|_| gone())?;
            id
        };
        reply.recv_timeout(REPLY_TIMEOUT).unwrap_or_else(|_| {
            if let Some(pending) = lock(&self.pending).as_mut() {
                pending.remove(&id);
            }
            Err(Error("mpv 没有响应".into()))
        })
    }

    fn set(&self, property: &str, value: Value) -> Result<(), Error> {
        self.command(json!(["set_property", property, value]))
            .map(drop)
    }

    /// 换成播放这个地址，并取消暂停。
    pub fn load(&self, url: &str, headers: &[(String, String)]) -> Result<Entry, Error> {
        let headers: Vec<String> = headers.iter().map(|(k, v)| format!("{k}: {v}")).collect();
        self.set("http-header-fields", json!(headers))?;
        let data = self.command(json!(["loadfile", url, "replace"]))?;
        self.set("pause", json!(false))?;
        data["playlist_entry_id"]
            .as_i64()
            .ok_or_else(|| Error("mpv 版本过旧".into()))
    }

    pub fn stop(&self) -> Result<(), Error> {
        self.command(json!(["stop"])).map(drop)
    }

    pub fn set_pause(&self, paused: bool) -> Result<(), Error> {
        self.set("pause", json!(paused))
    }

    pub fn set_volume(&self, percent: u8) -> Result<(), Error> {
        self.set("volume", json!(percent.min(100)))
    }

    pub fn set_mute(&self, muted: bool) -> Result<(), Error> {
        self.set("mute", json!(muted))
    }

    pub fn seek(&self, seconds: f64) -> Result<(), Error> {
        self.command(json!(["seek", seconds.max(0.0), "absolute+exact"]))
            .map(drop)
    }

    /// 播放到第几秒。没有在播时为 `None`。
    pub fn position(&self) -> Option<f64> {
        self.command(json!(["get_property", "time-pos"]))
            .ok()?
            .as_f64()
    }

    /// 实际时长，单位秒。
    pub fn duration(&self) -> Option<f64> {
        self.command(json!(["get_property", "duration"]))
            .ok()?
            .as_f64()
    }

    /// 打开或关闭频谱分析。要在出声之后打开，换歌后重新打开。分析要占处理器，没有人看时应当关上。
    pub fn set_spectrum(&self, on: bool) -> Result<(), Error> {
        let label = format!("@{}", spectrum::LABEL);
        self.command(if on {
            let rate = self.command(json!(["get_property", "audio-params/samplerate"]));
            json!([
                "af",
                "add",
                spectrum::filter(rate.ok().and_then(|r| r.as_u64()))
            ])
        } else {
            json!(["af", "remove", label])
        })
        .map(drop)
    }

    /// 各频段从低到高的音量，0 到 1。
    pub fn spectrum(&self) -> Option<[f32; BANDS]> {
        let property = format!("af-metadata/{}", spectrum::LABEL);
        spectrum::parse(&self.command(json!(["get_property", property])).ok()?)
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        let _ = lock(&self.writer).0.shutdown(std::net::Shutdown::Both);
        let deadline = Instant::now() + Duration::from_secs(1);
        while Instant::now() < deadline {
            if !matches!(self.child.try_wait(), Ok(None)) {
                return;
            }
            thread::sleep(Duration::from_millis(10));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

fn gone() -> Error {
    Error("mpv 已经退出".into())
}

fn read_loop(stream: channel::Stream, pending: &Pending, events: &Sender<Event>) {
    for line in BufReader::new(stream).lines() {
        let Ok(line) = line else { break };
        let Ok(mut message) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        if let Some(name) = message["event"].as_str() {
            if let Some(event) = parse_event(name, &message) {
                let _ = events.send(event);
            }
        } else if let Some(id) = message["request_id"].as_u64() {
            let reply = match message["error"].as_str() {
                Some("success") => Ok(message["data"].take()),
                error => Err(Error(format!("mpv：{}", error.unwrap_or("未知错误")))),
            };
            if let Some(sender) = lock(pending).as_mut().and_then(|p| p.remove(&id)) {
                let _ = sender.send(reply);
            }
        }
    }
    for (_, sender) in lock(pending).take().into_iter().flatten() {
        let _ = sender.send(Err(gone()));
    }
    let _ = events.send(Event::Exited);
}

fn parse_event(name: &str, message: &Value) -> Option<Event> {
    match name {
        "playback-restart" => Some(Event::Started),
        "end-file" => {
            let entry = message["playlist_entry_id"].as_i64()?;
            match message["reason"].as_str()? {
                "eof" => Some(Event::Finished(entry)),
                "error" => {
                    let reason = match message["file_error"].as_str() {
                        Some("loading failed") | None => "音频加载失败",
                        Some(reason) => reason,
                    };
                    Some(Event::Failed(entry, reason.to_owned()))
                }
                // 主动换歌或停止，不用通知
                _ => None,
            }
        }
        _ => None,
    }
}
