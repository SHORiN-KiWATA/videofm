//! 看视频和下载。

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::time::{Duration, Instant};

use videofm_core::Danmaku;
use videofm_core::protocol::{self, Download};
use videofm_source::{Comments, Video};
use videofm_video::{Chat, Event, Options, Window};

/// 直播至少看了这么久，断流后才重新打开。
const REOPEN_AFTER: Duration = Duration::from_secs(10);

/// 正在看的视频。丢弃时关闭窗口。
pub struct Watching {
    pub serial: u64,
    pub state: protocol::Video,
    pub paused: bool,
    display: Vec<(String, String)>,
    start: f64,
    window: Option<Window>,
    retried: bool,
    opened: Instant,
    size: (u32, u32),
    comments: Option<Comments>,
    /// 直播的弹幕，接收的一方发现它没了就停下。
    chat: Option<Arc<Chat>>,
    /// 弹幕文件，已经交给 mpv 时才有。
    file: Option<PathBuf>,
}

impl Watching {
    pub fn new(serial: u64, start: f64, display: Vec<(String, String)>) -> Self {
        Self {
            serial,
            state: protocol::Video::Opening,
            paused: false,
            display,
            start,
            window: None,
            retried: false,
            opened: Instant::now(),
            size: (0, 0),
            comments: None,
            chat: None,
            file: None,
        }
    }

    pub fn start_chat(&mut self, style: &Danmaku) -> Arc<Chat> {
        self.chat.insert(Arc::new(Chat::new(style))).clone()
    }

    pub fn position(&self) -> f64 {
        self.window.as_ref().map_or(self.start, Window::position)
    }

    pub fn open(
        &mut self,
        video: &Video,
        title: &str,
        (volume, muted): (u8, bool),
        hidden: bool,
        events: impl Fn(Event) + Send + 'static,
    ) -> io::Result<()> {
        self.size = video.size;
        self.opened = Instant::now();
        let options = Options {
            title,
            start: self.start,
            volume,
            muted,
            display: &self.display,
            paused: self.paused,
            hidden,
            chat: self.chat.clone(),
        };
        self.window = Some(Window::open(video, &options, events)?);
        Ok(())
    }

    /// 直播断流后准备重新打开。刚打开就断的不再试，返回假。
    pub fn reopen(&mut self) -> bool {
        self.start = self.position();
        self.window = None;
        self.state = protocol::Video::Opening;
        self.opened.elapsed() > REOPEN_AFTER
    }

    /// 没放出来时是否再试一次，只有第一次为真。
    pub fn retry(&mut self) -> bool {
        self.window = None;
        !std::mem::replace(&mut self.retried, true)
    }

    pub fn set_sound(&self, (volume, muted): (u8, bool)) {
        if let Some(window) = &self.window {
            window.set_sound(volume, muted);
        }
    }

    pub fn seek(&mut self, seconds: f64) {
        self.start = seconds;
        if let Some(window) = &self.window {
            window.seek(seconds);
        }
    }

    /// 窗口还没打开时先记着，打开时就是暂停的。
    pub fn set_pause(&mut self, paused: bool) {
        self.paused = paused;
        if let Some(window) = &self.window {
            window.set_pause(paused);
        }
    }

    pub fn add_comments(&mut self, comments: Comments) {
        self.comments = Some(comments);
    }

    /// 显示弹幕，或者换成新的样式。画面和弹幕都准备好之后才有效果。
    pub fn show_comments(&mut self, style: &Danmaku) {
        if let Some(window) = &self.window {
            window.restyle_chat(style);
        }
        let (Some(window), Some(comments)) = (&self.window, &self.comments) else {
            return;
        };
        if self.state != protocol::Video::Playing || comments.list.is_empty() {
            return;
        }
        let first = self.file.is_none();
        let file = self.file.get_or_insert_with(|| subtitle_file(self.serial));
        let text = videofm_video::subtitles(comments, style, self.size);
        if let Err(e) = replace(file, &text) {
            eprintln!("弹幕保存失败：{e}");
            return;
        }
        if first {
            window.add_subtitles(file);
        } else {
            window.reload_subtitles();
        }
        window.show_subtitles(style.on);
    }
}

impl Drop for Watching {
    fn drop(&mut self) {
        if let Some(file) = &self.file {
            let _ = fs::remove_file(file);
        }
    }
}

fn subtitle_file(serial: u64) -> PathBuf {
    let dir = std::env::var_os("XDG_RUNTIME_DIR").map_or_else(std::env::temp_dir, PathBuf::from);
    dir.join(format!("videofm-{}-{serial}.ass", std::process::id()))
}

/// 先写到旁边再换过去，免得 mpv 读到一半。
fn replace(file: &Path, text: &str) -> io::Result<()> {
    let new = file.with_extension("new");
    fs::write(&new, text)?;
    fs::rename(new, file)
}

/// 一次下载。
pub struct Job {
    pub info: Download,
    pub serial: u64,
    control: Arc<Control>,
}

#[derive(Default)]
pub struct Control {
    cancelled: AtomicBool,
    /// 上次汇报到百分之几。
    percent: AtomicU32,
}

impl Control {
    /// 走满了百分之一才需要汇报。
    pub fn advanced(&self, done: f32) -> bool {
        let percent = (done * 100.0) as u32;
        self.percent.swap(percent, Ordering::Relaxed) != percent
    }

    pub fn cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Relaxed)
    }
}

impl Job {
    pub fn new(info: Download, serial: u64) -> (Self, Arc<Control>) {
        let control = Arc::new(Control::default());
        let job = Self {
            info,
            serial,
            control: control.clone(),
        };
        (job, control)
    }

    pub fn running(&self) -> bool {
        matches!(self.info.state, protocol::DownloadState::Running(_))
    }

    pub fn cancel(&self) {
        self.control.cancelled.store(true, Ordering::Relaxed);
    }

    pub fn cancelled(&self) -> bool {
        self.control.cancelled()
    }
}
