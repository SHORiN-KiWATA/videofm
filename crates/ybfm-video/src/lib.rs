//! 用 mpv 看视频：打开独立窗口，跟踪播放位置。弹幕以字幕的形式交给它。

mod danmaku;

pub use danmaku::subtitles;

use std::io::{self, BufRead, BufReader, Write};
use std::os::fd::OwnedFd;
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread;

use serde_json::{Value, json};
use ybfm_source::Video;

const PROGRAM: &str = "mpv";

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
    /// 窗口显示在哪里，来自请求打开的程序。
    pub display: &'a [(String, String)],
    /// 不出画面也不出声，供测试使用。
    pub hidden: bool,
}

/// 丢弃时关闭窗口。
pub struct Window {
    child: Arc<Mutex<Child>>,
    commands: UnixStream,
    position: Arc<AtomicU64>,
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
            .arg(format!("--start={:.3}", options.start.max(0.0)))
            .arg(format!("--volume={}", options.volume))
            .arg(format!(
                "--mute={}",
                if options.muted { "yes" } else { "no" }
            ))
            .arg(format!("--force-media-title={}", options.title))
            .envs(options.display.iter().map(|(k, v)| (k, v)));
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
        if video.chat.is_some() {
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
        };
        window.command(json!(["observe_property", 1, "time-pos"]));
        let (child, position) = (window.child.clone(), window.position.clone());
        thread::spawn(move || {
            let last = follow(ours, &position, &events);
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

    /// 窗口可能正好关掉了，写不进去不用管。
    fn command(&self, command: Value) {
        let line = format!("{}\n", json!({ "command": command }));
        let _ = (&self.commands).write_all(line.as_bytes());
    }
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
fn follow(stream: UnixStream, position: &AtomicU64, events: &impl Fn(Event)) -> Event {
    let (mut started, mut ended, mut reason) = (false, false, None);
    for line in BufReader::new(stream).lines() {
        let Ok(line) = line else { break };
        let Ok(message) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        match message["event"].as_str() {
            Some("property-change") => {
                if let Some(at) = message["data"].as_f64() {
                    position.store(at.max(0.0).to_bits(), Ordering::Relaxed);
                }
            }
            Some("playback-restart") if !started => {
                started = true;
                events(Event::Started);
            }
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
            Some(reason) => format!("视频播放失败：{reason}"),
            None => "视频播放失败".into(),
        }),
    }
}
