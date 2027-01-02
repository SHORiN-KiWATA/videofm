//! 用 mpv 看视频：打开独立窗口，跟踪播放位置。弹幕以字幕的形式交给它。

mod chat;
mod danmaku;

pub use chat::Chat;
pub use danmaku::subtitles;

use std::io::{self, BufRead, BufReader, Write};
use std::os::fd::OwnedFd;
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread;

use serde_json::{Value, json};
use videofm_core::Danmaku;
use videofm_source::{Relay, Video};

const PROGRAM: &str = "mpv";
/// 设置音量的请求编号。
const SOUND: u64 = 7;

/// 本机有没有装 mpv。
pub fn available() -> bool {
    let Some(path) = std::env::var_os("PATH") else {
        return false;
    };
    std::env::split_paths(&path).any(|dir| dir.join(PROGRAM).is_file())
}

#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    /// 出画面了。
    Started,
    /// 在 mpv 里改了音量，0 到 100。
    Sound { volume: u8, muted: bool },
    /// 暂停或继续了，刚打开时也会通知一次。
    Paused(bool),
    /// 跳到了别的位置。
    Jumped,
    /// 窗口已关闭，`ended` 为放到了结尾。
    Closed { ended: bool },
    /// 没放出来。
    Failed(String),
}

pub struct Options<'a> {
    pub title: &'a str,
    /// 从第几秒开始。
    pub start: f64,
    pub volume: u8,
    pub muted: bool,
    pub paused: bool,
    /// 窗口显示在哪里，来自请求打开的程序。
    pub display: &'a [(String, String)],
    /// 不出画面也不出声，供测试使用。
    pub hidden: bool,
    /// 直播的弹幕。
    pub chat: Option<Arc<Chat>>,
}

/// 丢弃时关闭窗口。
pub struct Window {
    child: Arc<Mutex<Child>>,
    commands: UnixStream,
    position: Arc<AtomicU64>,
    /// 还有几次音量设置没有得到答复。
    setting: Arc<AtomicUsize>,
    chat: Option<Arc<Chat>>,
    _relay: Option<Arc<Relay>>,
}

impl Window {
    pub fn open(
        video: &Video,
        options: &Options<'_>,
        events: impl Fn(Event) + Send + 'static,
    ) -> io::Result<Self> {
        let (ours, theirs) = UnixStream::pair()?;
        let mut command = Command::new(PROGRAM);
        // 其余的都听用户自己的 mpv 配置
        command
            .args(["--no-terminal", "--ytdl=no", "--idle=no", "--keep-open=no"])
            .args(["--loop-file=no", "--loop-playlist=no", "--force-window=yes"])
            .args(["--resume-playback=no", "--save-position-on-quit=no"])
            .args(["--sub-ass-override=no", "--input-ipc-client=fd://0"])
            .arg(format!("--volume={}", options.volume))
            .arg(format!(
                "--mute={}",
                if options.muted { "yes" } else { "no" }
            ))
            .arg(format!(
                "--pause={}",
                if options.paused { "yes" } else { "no" }
            ))
            .arg(format!("--force-media-title={}", options.title))
            .envs(options.display.iter().map(|(k, v)| (k, v)));
        // 直播的位置从零算起，加上之前听过的时间
        let base = match video.live {
            true => {
                // 直播只能在缓存里往回看，所以多留一些。没用完的会让给已经看过的部分
                command.args(["--force-seekable=yes", "--demuxer-max-bytes=160MiB"]);
                command.arg("--demuxer-max-back-bytes=32MiB");
                options.start.max(0.0)
            }
            false => {
                // 默认会缓存两百多 MB，用不着
                command.args([
                    "--demuxer-max-bytes=48MiB",
                    "--demuxer-max-back-bytes=24MiB",
                ]);
                command.arg(format!("--start={:.3}", options.start.max(0.0)));
                0.0
            }
        };
        if video.relay.is_some() {
            // 设了代理时，本机的地址也不能走代理
            for name in ["no_proxy", "NO_PROXY"] {
                let old = std::env::var(name).unwrap_or_default();
                command.env(name, format!("127.0.0.1,{old}"));
            }
        }
        for (name, value) in &video.headers {
            match name.to_ascii_lowercase().as_str() {
                "user-agent" => command.arg(format!("--user-agent={value}")),
                "referer" => command.arg(format!("--referrer={value}")),
                _ => continue,
            };
        }
        if let Some(audio) = &video.audio {
            command.arg(format!("--audio-file={audio}"));
        }
        if video.chat.is_some() || options.chat.is_some() {
            // 弹幕只随画面更新，补到 60 帧才滚动得顺
            command.arg("--vf-append=fps=60");
        }
        if options.hidden {
            command.args(["--no-config", "--vo=null", "--ao=null", "--force-window=no"]);
        }
        let child = command
            .arg("--")
            .arg(&video.url)
            .stdin(Stdio::from(OwnedFd::from(theirs)))
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;
        // 命令里还留着对方那一端，不丢掉就等不到断开
        drop(command);

        let window = Self {
            child: Arc::new(Mutex::new(child)),
            commands: ours.try_clone()?,
            position: Arc::new(AtomicU64::new(options.start.max(0.0).to_bits())),
            setting: Arc::default(),
            chat: options.chat.clone(),
            _relay: video.relay.clone(),
        };
        if let Some(chat) = &window.chat {
            chat.restart();
            window.command(json!(["observe_property", 4, "osd-dimensions"]));
        }
        for (id, name) in [(1, "time-pos"), (2, "volume"), (3, "mute"), (5, "pause")] {
            window.command(json!(["observe_property", id, name]));
        }
        let (child, position) = (window.child.clone(), window.position.clone());
        let (setting, sound) = (window.setting.clone(), (options.volume, options.muted));
        let chat = window.chat.clone();
        thread::spawn(move || {
            let last = follow(
                ours,
                (&position, base),
                &setting,
                sound,
                chat.as_deref(),
                &events,
            );
            let _ = lock(&child).wait();
            events(last);
        });
        Ok(window)
    }

    pub fn position(&self) -> f64 {
        f64::from_bits(self.position.load(Ordering::Relaxed))
    }

    pub fn seek(&self, seconds: f64) {
        self.command(json!(["seek", seconds, "absolute"]));
    }

    pub fn set_pause(&self, pause: bool) {
        self.command(json!(["set_property", "pause", pause]));
    }

    pub fn set_sound(&self, volume: u8, muted: bool) {
        self.setting.fetch_add(1, Ordering::Relaxed);
        self.command(json!(["set_property", "mute", muted]));
        let command = json!({ "command": ["set_property", "volume", volume], "request_id": SOUND });
        self.write(&command);
    }

    /// 第一次显示字幕。
    pub fn add_subtitles(&self, file: &Path) {
        self.command(json!(["sub-add", file.to_string_lossy(), "select", "弹幕"]));
    }

    /// 字幕文件变了，重新读取。
    pub fn reload_subtitles(&self) {
        self.command(json!(["sub-reload"]));
    }

    pub fn show_subtitles(&self, on: bool) {
        self.command(json!(["set_property", "sub-visibility", on]));
    }

    /// 直播弹幕换成新的样式。
    pub fn restyle_chat(&self, style: &Danmaku) {
        if let Some(command) = self.chat.as_ref().and_then(|c| c.set_style(style)) {
            self.command(command);
        }
    }

    fn command(&self, command: Value) {
        self.write(&json!({ "command": command }));
    }

    /// 窗口可能正好关掉了，写不进去不用管。
    fn write(&self, message: &Value) {
        send(&self.commands, message);
    }
}

fn send(mut mpv: &UnixStream, message: &Value) {
    let _ = mpv.write_all(format!("{message}\n").as_bytes());
}

impl Drop for Window {
    fn drop(&mut self) {
        let _ = lock(&self.child).kill();
    }
}

fn lock(child: &Mutex<Child>) -> MutexGuard<'_, Child> {
    child.lock().unwrap_or_else(|e| e.into_inner())
}

/// 一直读到 mpv 退出，返回最后的结果。
fn follow(
    stream: UnixStream,
    (position, base): (&AtomicU64, f64),
    setting: &AtomicUsize,
    mut sound: (u8, bool),
    chat: Option<&Chat>,
    events: &impl Fn(Event),
) -> Event {
    let (mut started, mut ended, mut reason) = (false, false, None);
    let mut jumped = false;
    let overlay = |command: Option<Value>| {
        if let Some(command) = command {
            send(&stream, &json!({ "command": command }));
        }
    };
    for line in BufReader::new(&stream).lines() {
        let Ok(line) = line else { break };
        let Ok(message) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        if message["request_id"] == SOUND {
            setting.fetch_sub(1, Ordering::Relaxed);
        }
        match message["event"].as_str() {
            Some("property-change") if message["name"] == "osd-dimensions" => {
                let ratio = message["data"]["aspect"].as_f64();
                overlay(chat.zip(ratio).and_then(|(chat, ratio)| chat.resize(ratio)));
            }
            Some("property-change") if message["name"] == "pause" => {
                if let Some(paused) = message["data"].as_bool() {
                    events(Event::Paused(paused));
                }
            }
            Some("property-change") if message["name"] != "time-pos" => {
                let mut now = sound;
                match &message["data"] {
                    Value::Bool(muted) => now.1 = *muted,
                    data => match data.as_f64() {
                        // mpv 可以放大到 100 以上
                        Some(volume) => now.0 = volume.round().clamp(0.0, 100.0) as u8,
                        None => continue,
                    },
                }
                let changed = now != sound;
                sound = now;
                // 我们自己设置的还没生效完，这时收到的是旧值
                if changed && setting.load(Ordering::Relaxed) == 0 {
                    let (volume, muted) = now;
                    events(Event::Sound { volume, muted });
                }
            }
            Some("property-change") => {
                if let Some(at) = message["data"].as_f64() {
                    overlay(chat.and_then(|chat| chat.advance(at)));
                    position.store((base + at.max(0.0)).to_bits(), Ordering::Relaxed);
                    // 等新的位置到了再通知
                    if std::mem::take(&mut jumped) {
                        events(Event::Jumped);
                    }
                }
            }
            Some("playback-restart") if !started => {
                started = true;
                events(Event::Started);
            }
            Some("playback-restart") => jumped = true,
            Some("end-file") => {
                ended = message["reason"] == "eof";
                reason = message["file_error"].as_str().map(str::to_owned);
            }
            _ => {}
        }
    }
    match started {
        true => Event::Closed { ended },
        false => Event::Failed(match reason {
            Some(reason) if reason != "loading failed" => format!("视频播放失败：{reason}"),
            Some(_) => "视频加载失败，请检查网络后重试".into(),
            None => "视频播放失败".into(),
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::channel;

    #[test]
    fn reports_pauses_and_jumps() {
        let (ours, mut theirs) = UnixStream::pair().unwrap();
        let (sender, events) = channel();
        let change = |name: &str, data: Value| {
            json!({ "event": "property-change", "name": name, "data": data }).to_string() + "\n"
        };
        let restart = json!({ "event": "playback-restart" }).to_string() + "\n";
        let text = change("pause", json!(false))
            + &restart
            + &change("time-pos", json!(1.0))
            + &change("pause", json!(true))
            + &restart
            + &change("time-pos", json!(40.0))
            + &change("time-pos", json!(41.0));
        theirs.write_all(text.as_bytes()).unwrap();
        drop(theirs);
        let position = AtomicU64::new(0);
        let setting = AtomicUsize::new(0);
        follow(ours, (&position, 0.0), &setting, (75, false), None, &|e| {
            let at = f64::from_bits(position.load(Ordering::Relaxed));
            let _ = sender.send((e, at));
        });
        drop(sender);
        let seen: Vec<_> = events.iter().collect();
        assert_eq!(
            seen,
            [
                (Event::Paused(false), 0.0),
                (Event::Started, 0.0),
                (Event::Paused(true), 1.0),
                (Event::Jumped, 40.0)
            ]
        );
    }

    /// 代替 mpv 说话，检查哪些音量变化会上报。
    #[test]
    fn reports_volume_changes_made_in_mpv() {
        let (ours, mut theirs) = UnixStream::pair().unwrap();
        let setting = Arc::new(AtomicUsize::new(1));
        let (sender, events) = channel();
        let change = |name: &str, data: Value| {
            json!({ "event": "property-change", "name": name, "data": data }).to_string() + "\n"
        };
        // 我们设成 40 的过程中收到的不算，之后的才是用户改的
        let text = change("volume", json!(75.0))
            + &change("volume", json!(40.0))
            + &json!({ "request_id": SOUND, "error": "success" }).to_string()
            + "\n"
            + &change("volume", json!(55.0))
            + &change("volume", json!(130.0))
            + &change("mute", json!(true));
        theirs.write_all(text.as_bytes()).unwrap();
        drop(theirs);
        follow(
            ours,
            (&AtomicU64::new(0), 0.0),
            &setting,
            (75, false),
            None,
            &|e| {
                let _ = sender.send(e);
            },
        );
        drop(sender);
        let sound = |volume, muted| Event::Sound { volume, muted };
        let seen: Vec<Event> = events.iter().collect();
        assert_eq!(
            seen,
            [sound(55, false), sound(100, false), sound(100, true)]
        );
    }
}
