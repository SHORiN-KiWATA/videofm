//! 各线程共用的状态。

use std::collections::VecDeque;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};

use crate::layout::Layout;
use crate::{Entry, spectrum};

/// 声音统一成双声道。
pub const CHANNELS: usize = 2;

pub struct Task {
    pub entry: Entry,
    pub urls: Vec<String>,
    pub headers: Vec<(String, String)>,
    /// 直播：没有时长，断开后接着收听最新的。
    pub live: bool,
}

#[derive(Default)]
pub struct Shared {
    state: Mutex<State>,
    pub changed: Condvar,
}

impl Shared {
    pub fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn wait<'a>(&self, state: MutexGuard<'a, State>) -> MutexGuard<'a, State> {
        self.changed.wait(state).unwrap_or_else(|e| e.into_inner())
    }
}

pub struct State {
    pub entries: Entry,
    pub task: Option<Arc<Task>>,
    /// 每次换歌、跳转或停止都加一。线程发现它变了，就放弃手上的工作。
    pub turn: u64,
    pub closed: bool,
    pub paused: bool,
    pub volume: f32,
    pub muted: bool,
    pub duration: Option<f64>,

    /// 从第几秒开始放的。
    pub start: f64,
    /// 从 `start` 起放出了多少帧。
    frames: u64,
    pub rate: u32,

    /// 当前歌曲的分段表，另开线程取，免得卡住换歌。
    pub layout: Option<Result<Arc<Layout>, String>>,

    /// 下载好、等待解码的数据。
    pub chunks: VecDeque<Vec<u8>>,
    /// 下载结束了，或者出错了。
    pub download: Option<Result<(), String>>,

    /// 解码好的声音，最前面 `played` 个采样已经放过，留给频谱用。
    pcm: VecDeque<f32>,
    played: usize,
    /// 当前实际音量，逐渐靠近目标，避免爆音。
    gain: f32,
    /// 声音设备出错了，需要重新打开。
    pub broken: bool,
}

impl Default for State {
    fn default() -> Self {
        Self {
            entries: 0,
            task: None,
            turn: 0,
            closed: false,
            paused: false,
            volume: 1.0,
            muted: false,
            duration: None,
            start: 0.0,
            frames: 0,
            rate: 48000,
            layout: None,
            chunks: VecDeque::new(),
            download: None,
            pcm: VecDeque::new(),
            played: 0,
            gain: 0.0,
            broken: false,
        }
    }
}

impl State {
    /// 丢掉准备好的数据，从第 `at` 秒重新开始。
    pub fn restart(&mut self, at: f64) {
        self.turn += 1;
        self.start = at.max(0.0);
        self.frames = 0;
        self.layout = None;
        self.chunks = VecDeque::new();
        self.download = None;
        self.pcm.clear();
        self.played = 0;
        self.gain = 0.0;
    }

    pub fn position(&self) -> f64 {
        self.start + self.frames as f64 / f64::from(self.rate)
    }

    /// 换采样率。之前的声音要已经放完，位置从 `start` 重新算起。
    pub fn set_rate(&mut self, rate: u32) {
        self.rate = rate;
        self.frames = 0;
        self.pcm.clear();
        self.played = 0;
    }

    /// 还没放出的采样数。
    pub fn pending(&self) -> usize {
        self.pcm.len() - self.played
    }

    pub fn push(&mut self, samples: &[f32]) {
        self.pcm.extend(samples);
    }

    /// 取出接下来的声音，不够的部分填静音。
    pub fn fill(&mut self, out: &mut [f32]) {
        out.fill(0.0);
        if self.paused {
            return;
        }
        let count = self.pending().min(out.len());
        let target = if self.muted { 0.0 } else { self.volume };
        // 约 10 毫秒走完全程
        let step = 100.0 / self.rate as f32;
        let samples = self.pcm.range(self.played..self.played + count);
        for (i, (out, sample)) in out.iter_mut().zip(samples).enumerate() {
            if i % CHANNELS == 0 {
                self.gain += (target - self.gain).clamp(-step, step);
            }
            *out = sample * self.gain;
        }
        self.played += count;
        self.frames += (count / CHANNELS) as u64;
        let extra = self.played.saturating_sub(spectrum::WINDOW * CHANNELS);
        self.pcm.drain(..extra);
        self.played -= extra;
    }

    /// 最近放出的 `frames` 帧，合成单声道，不受音量影响。
    pub fn recent(&self, frames: usize) -> Vec<f32> {
        let from = self.played.saturating_sub(frames * CHANNELS);
        let samples: Vec<f32> = self.pcm.range(from..self.played).copied().collect();
        samples
            .as_chunks::<CHANNELS>()
            .0
            .iter()
            .map(|f| f.iter().sum::<f32>() / CHANNELS as f32)
            .collect()
    }
}
