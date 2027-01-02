//! 播放器：下载、解码并播放给它的地址。
//!
//! 每个播放器有一个工作线程负责解码和声音输出，下载另开线程，
//! 它们和调用方之间只通过 [`Shared`] 交换数据。

mod decode;
mod layout;
mod live;
mod net;
mod output;
#[cfg(target_os = "linux")]
mod pulse;
mod shared;
mod spectrum;
mod worker;

use std::fmt;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, channel};
use std::thread::{self, JoinHandle};

pub use output::Output;
use shared::{Shared, Task};
pub use spectrum::BANDS;

/// 一次 [`Player::load`] 的编号，用来分清事件属于哪一首。
pub type Entry = u64;

#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    /// 已经出声。
    Started(Entry),
    /// 跳转之后重新缓冲好，从新的位置出声。
    Moved(Entry),
    /// 自然播完。
    Finished(Entry),
    Failed(Entry, String),
    /// 声音设备用不了，与歌曲无关。
    NoOutput(Entry, String),
}

#[derive(Debug, Clone)]
pub struct Error(pub String);

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Error {}

pub struct Player {
    shared: Arc<Shared>,
    worker: Option<JoinHandle<()>>,
}

impl Player {
    pub fn new(output: Output) -> (Self, Receiver<Event>) {
        let (sender, events) = channel();
        let shared = Arc::new(Shared::default());
        let worker = {
            let shared = shared.clone();
            thread::spawn(move || worker::run(&shared, output, &sender))
        };
        let player = Self {
            shared,
            worker: Some(worker),
        };
        (player, events)
    }

    /// 换成播放这个音频，从第 `at` 秒开始，并取消暂停。
    /// `urls` 是内容相同的几个地址，前面的不行就用后面的。
    pub fn load<S: AsRef<str>>(&self, urls: &[S], headers: &[(String, String)], at: f64) -> Entry {
        self.start(urls, headers, at, false)
    }

    /// 收听直播（FLV）。位置从 `at` 开始累计，只表示听了多久。不会自然播完，断开后
    /// 会自己重连，连不上才报告失败。
    pub fn load_live<S: AsRef<str>>(
        &self,
        urls: &[S],
        headers: &[(String, String)],
        at: f64,
    ) -> Entry {
        self.start(urls, headers, at, true)
    }

    fn start<S: AsRef<str>>(
        &self,
        urls: &[S],
        headers: &[(String, String)],
        at: f64,
        live: bool,
    ) -> Entry {
        let mut state = self.shared.lock();
        state.entries += 1;
        let entry = state.entries;
        state.task = Some(Arc::new(Task {
            entry,
            urls: urls.iter().map(|u| u.as_ref().to_owned()).collect(),
            headers: headers.to_vec(),
            live,
        }));
        state.duration = None;
        state.paused = false;
        state.restart(at);
        self.shared.changed.notify_all();
        entry
    }

    pub fn stop(&self) {
        let mut state = self.shared.lock();
        state.task = None;
        state.restart(0.0);
        self.shared.changed.notify_all();
    }

    pub fn set_pause(&self, paused: bool) {
        self.shared.lock().paused = paused;
        self.shared.changed.notify_all();
    }

    pub fn set_volume(&self, percent: u8) {
        // 人耳对音量的感觉接近立方关系
        self.shared.lock().volume = (f32::from(percent.min(100)) / 100.0).powi(3);
    }

    pub fn set_mute(&self, muted: bool) {
        self.shared.lock().muted = muted;
    }

    pub fn seek(&self, seconds: f64) {
        self.shared.lock().restart(seconds);
        self.shared.changed.notify_all();
    }

    /// 播放到第几秒。播完或出错之后停在最后的位置。
    pub fn position(&self) -> f64 {
        self.shared.lock().position()
    }

    /// 实际时长，单位秒。开始播放之后才知道。
    pub fn duration(&self) -> Option<f64> {
        self.shared.lock().duration
    }

    /// 刚刚放出的声音里，各频段从低到高的音量，0 到 1。只在调用时计算。
    pub fn spectrum(&self) -> [f32; BANDS] {
        let (samples, rate) = {
            let state = self.shared.lock();
            (state.recent(spectrum::WINDOW), state.rate)
        };
        spectrum::analyze(&samples, rate)
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        {
            let mut state = self.shared.lock();
            state.closed = true;
            state.task = None;
            state.restart(0.0);
        }
        self.shared.changed.notify_all();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}
