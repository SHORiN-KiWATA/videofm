//! 工作线程：解码并管理声音输出。

use std::io::Cursor;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::mpsc::Sender;
use std::sync::{Arc, MutexGuard};
use std::thread;
use std::time::{Duration, Instant};

use crate::decode::{Decoder, Source};
use crate::layout::{Kind, Layout};
use crate::live;
use crate::net::Client;
use crate::output::{Output, Stream};
use crate::shared::{CHANNELS, Shared, State, Task};
use crate::{Entry, Event};

/// 提前解码多少秒。
const DECODE_AHEAD: f64 = 1.0;
/// 提前下载多少字节，普通音质约一分半。
const DOWNLOAD_AHEAD: usize = 3 << 20;
/// 声音设备断开后，最多花多久重新打开。
const REOPEN_LIMIT: Duration = Duration::from_secs(5);
const REOPEN_WAIT: Duration = Duration::from_millis(200);

/// 换歌、跳转或停止了，手上的工作作废。
struct Stale;

enum Stop {
    Stale,
    Failed(String),
    NoOutput(String),
}

impl From<Stale> for Stop {
    fn from(_: Stale) -> Self {
        Self::Stale
    }
}

impl From<String> for Stop {
    fn from(reason: String) -> Self {
        Self::Failed(reason)
    }
}

struct Worker<'a> {
    shared: &'a Arc<Shared>,
    output: Output,
    stream: Option<(u32, Stream)>,
    /// 当前歌曲的分段表，跳转时不用重新取。
    opened: Option<(Entry, Client, Arc<Layout>)>,
    /// 已经出声的是哪一首，以及从哪次跳转开始的。
    started: Option<(Entry, u64)>,
    events: &'a Sender<Event>,
}

pub fn run(shared: &Arc<Shared>, output: Output, events: &Sender<Event>) {
    let mut worker = Worker {
        shared,
        output,
        stream: None,
        opened: None,
        started: None,
        events,
    };
    loop {
        let mut state = shared.lock();
        if state.task.is_none() && !state.closed {
            drop(state);
            // 没有歌就不占着设备
            worker.stream = None;
            worker.opened = None;
            state = shared.lock();
            while state.task.is_none() && !state.closed {
                state = shared.wait(state);
            }
        }
        if state.closed {
            return;
        }
        let (Some(task), turn, at) = (state.task.clone(), state.turn, state.start) else {
            continue;
        };
        drop(state);
        // 解码库遇到少见的数据可能崩溃，只当这一首放不了
        let result = catch_unwind(AssertUnwindSafe(|| worker.play(&task, turn, at)))
            .unwrap_or_else(|_| Err(Stop::Failed("不支持的音频格式".into())));
        let mut state = shared.lock();
        // 结束的同时可能正好跳转或换歌了
        if state.turn != turn {
            continue;
        }
        let event = match result {
            Ok(()) => Event::Finished(task.entry),
            Err(Stop::Failed(reason)) => Event::Failed(task.entry, reason),
            Err(Stop::NoOutput(reason)) => Event::NoOutput(task.entry, reason),
            Err(Stop::Stale) => continue,
        };
        state.task = None;
        drop(state);
        let _ = events.send(event);
    }
}

impl Worker<'_> {
    fn play(&mut self, task: &Arc<Task>, turn: u64, at: f64) -> Result<(), Stop> {
        if task.live {
            return self.play_live(task, turn);
        }
        let (client, layout) = self.open(task, turn)?;
        let first = layout.find(at);
        let from = layout.parts[first].start;
        {
            let mut state = self.current(turn)?;
            state.duration = Some(layout.duration);
        }
        let source = Source {
            shared: self.shared.clone(),
            turn,
            chunk: Cursor::new(layout.init.clone()),
        };
        let kind = layout.kind;
        {
            let shared = self.shared.clone();
            thread::spawn(move || download(&shared, turn, &client, &layout, first));
        }
        let mut decoder = Decoder::new(source, kind)?;
        // 从分段开头解码，丢掉目标位置之前的部分
        let mut skip = None;
        while let Some(block) = decoder.next()? {
            let frames = block.samples.len() / CHANNELS;
            let skip = skip.get_or_insert(((at - from).max(0.0) * f64::from(block.rate)) as usize);
            let drop = frames.min(*skip);
            *skip -= drop;
            if drop < frames {
                self.queue(task, turn, block.rate, &block.samples[drop * CHANNELS..])?;
            }
        }
        // 设备里还存着约 100 毫秒的声音，补一小段静音，等它放完
        {
            let mut state = self.current(turn)?;
            let silence = vec![0.0; state.rate as usize * 3 / 20 * CHANNELS];
            state.push(&silence);
        }
        self.wait_until(turn, |state| state.pending() == 0)?;
        Ok(())
    }

    fn play_live(&mut self, task: &Arc<Task>, turn: u64) -> Result<(), Stop> {
        let source = Source {
            shared: self.shared.clone(),
            turn,
            chunk: Cursor::default(),
        };
        {
            let (shared, task) = (self.shared.clone(), task.clone());
            thread::spawn(move || live::download(&shared, turn, &task));
        }
        let mut decoder = Decoder::new(source, Kind::Aac)?;
        while let Some(block) = decoder.next()? {
            self.queue(task, turn, block.rate, block.samples)?;
        }
        Err(Stop::Failed("直播已中断".into()))
    }

    fn open(&mut self, task: &Task, turn: u64) -> Result<(Client, Arc<Layout>), Stop> {
        if let Some((entry, client, layout)) = &self.opened
            && *entry == task.entry
        {
            return Ok((client.clone(), layout.clone()));
        }
        self.opened = None;
        let client = Client::new(&task.urls, &task.headers);
        {
            let (shared, client) = (self.shared.clone(), client.clone());
            thread::spawn(move || {
                let alive = || shared.lock().turn == turn;
                let layout = Layout::open(&client, alive).map(Arc::new);
                let mut state = shared.lock();
                if state.turn == turn {
                    state.layout = Some(layout);
                    shared.changed.notify_all();
                }
            });
        }
        let mut state = self.current(turn)?;
        let layout = loop {
            if let Some(layout) = state.layout.take() {
                break layout?;
            }
            state = self.shared.wait(state);
            if state.turn != turn {
                return Err(Stop::Stale);
            }
        };
        drop(state);
        self.opened = Some((task.entry, client.clone(), layout.clone()));
        Ok((client, layout))
    }

    fn current(&self, turn: u64) -> Result<MutexGuard<'_, State>, Stale> {
        let state = self.shared.lock();
        if state.turn == turn {
            Ok(state)
        } else {
            Err(Stale)
        }
    }

    /// 排进待播放的声音里，够多了就等一等。
    fn queue(&mut self, task: &Task, turn: u64, rate: u32, samples: &[f32]) -> Result<(), Stop> {
        // 采样率很少会中途改变，变了就等前面的放完再换
        if self.current(turn)?.rate != rate {
            self.wait_until(turn, |state| state.pending() == 0)?;
            let mut state = self.current(turn)?;
            state.start = state.position();
            state.set_rate(rate);
        }
        self.current(turn)?.push(samples);
        if self.started != Some((task.entry, turn)) {
            self.keep_output(turn)?;
            let moved = self.started.is_some_and(|(entry, _)| entry == task.entry);
            self.started = Some((task.entry, turn));
            let _ = self.events.send(match moved {
                true => Event::Moved(task.entry),
                false => Event::Started(task.entry),
            });
        }
        let limit = (f64::from(rate) * DECODE_AHEAD) as usize * CHANNELS;
        self.wait_until(turn, |state| state.pending() < limit)
    }

    /// 等到条件满足，期间按需打开、关闭或重开声音设备。
    fn wait_until(&mut self, turn: u64, ready: impl Fn(&State) -> bool) -> Result<(), Stop> {
        loop {
            self.keep_output(turn)?;
            let mut state = self.current(turn)?;
            loop {
                if ready(&state) {
                    return Ok(());
                }
                if state.paused == self.stream.is_some() || state.broken {
                    break;
                }
                state = self.shared.wait(state);
                if state.turn != turn {
                    return Err(Stop::Stale);
                }
            }
        }
    }

    /// 播放时保持设备打开，暂停时关闭。
    fn keep_output(&mut self, turn: u64) -> Result<(), Stop> {
        let end = Instant::now() + REOPEN_LIMIT;
        loop {
            let (paused, rate) = {
                let mut state = self.current(turn)?;
                if std::mem::take(&mut state.broken) {
                    drop(state);
                    self.stream = None;
                    state = self.current(turn)?;
                }
                (state.paused, state.rate)
            };
            if paused {
                self.stream = None;
                return Ok(());
            }
            if self.stream.as_ref().is_some_and(|(r, _)| *r == rate) {
                return Ok(());
            }
            self.stream = None;
            match self.output.open(rate, self.shared) {
                Ok(stream) => {
                    self.stream = Some((rate, stream));
                    return Ok(());
                }
                Err(e) if Instant::now() > end => return Err(Stop::NoOutput(e)),
                Err(_) => thread::sleep(REOPEN_WAIT),
            }
        }
    }
}

/// 从第 `first` 段起依次下载，提前量够了就等一等。
fn download(shared: &Shared, turn: u64, client: &Client, layout: &Layout, first: usize) {
    let alive = || shared.lock().turn == turn;
    for part in &layout.parts[first..] {
        let result = client
            .get(part.url.as_deref(), part.range.clone(), alive)
            .and_then(|data| {
                let whole = part
                    .range
                    .as_ref()
                    .is_none_or(|r| data.len() as u64 == r.end - r.start);
                whole.then_some(data).ok_or("音频数据不完整".into())
            });
        let mut state = shared.lock();
        if state.turn != turn {
            return;
        }
        match result {
            Ok(mut data) => {
                if layout.kind == Kind::Aac {
                    strip_id3(&mut data);
                }
                state.chunks.push_back(data);
                shared.changed.notify_all();
            }
            Err(e) => {
                state.download = Some(Err(e));
                shared.changed.notify_all();
                return;
            }
        }
        while state.chunks.iter().map(Vec::len).sum::<usize>() > DOWNLOAD_AHEAD {
            state = shared.wait(state);
            if state.turn != turn {
                return;
            }
        }
    }
    let mut state = shared.lock();
    if state.turn == turn {
        state.download = Some(Ok(()));
        shared.changed.notify_all();
    }
}

/// HLS 的每段开头都有一个时间戳标签，夹在中间会妨碍解码。
fn strip_id3(data: &mut Vec<u8>) {
    if data.starts_with(b"ID3") && data.len() >= 10 {
        let size = data[6..10].iter().fold(0, |n, b| n << 7 | usize::from(*b));
        data.drain(..(size + 10).min(data.len()));
    }
}
