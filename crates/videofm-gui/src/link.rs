//! 与后台的连接。网络和等待都在别的线程，界面只收消息。

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread;
use std::time::{Duration, Instant};
use std::{fs, io};

use crate::covers;
use cpui::Waker;
use videofm_core::protocol::{Details, Push, Request, Response, Status, TrackId};
use videofm_core::{Sort, Source, Track};
use videofm_ipc::Connection;

/// 连接后台的方法，必要时会启动它。
pub type Connect = Arc<dyn Fn() -> io::Result<Connection> + Send + Sync>;

const RETRY: Duration = Duration::from_secs(1);
/// 界面这么久没有重画，就当作看不见，停掉频谱。
const UNSEEN: u64 = 1000;

pub enum Event {
    Details(TrackId, Result<Details, String>),
    /// 第几次搜索、哪个音源、第几页的结果。
    Results(u64, Source, u32, Result<Vec<Track>, String>),
    /// 一个合集里的全部视频。
    Collection(TrackId, Result<Vec<Track>, String>),
    /// 封面保存到了哪里。
    Saved(Result<PathBuf, String>),
    Error(String),
}

/// 只留最新的一份。窗口看不见时界面不来取，排队会越积越多。
#[derive(Default)]
pub struct Latest {
    pub status: Option<Box<Status>>,
    pub frame: Option<(f64, Vec<f32>)>,
}

pub struct Link {
    latest: Arc<Mutex<Latest>>,
    connect: Connect,
    waker: Waker,
    sender: Sender<Event>,
    pub events: Receiver<Event>,
    commands: Sender<Request>,
    spectrum: Arc<Spectrum>,
    /// 用户从托盘或命令行退出了，不能再把后台拉起来。
    quitting: Arc<AtomicBool>,
}

struct Spectrum {
    running: AtomicBool,
    wanted: AtomicBool,
    born: Instant,
    /// 界面上次重画的时刻，毫秒。
    seen: AtomicU64,
}

impl Spectrum {
    fn visible(&self) -> bool {
        let now = self.born.elapsed().as_millis() as u64;
        self.wanted.load(Ordering::Relaxed)
            && now.saturating_sub(self.seen.load(Ordering::Relaxed)) < UNSEEN
    }
}

impl Link {
    pub fn new(connect: Connect, waker: Waker) -> Self {
        let (sender, events) = channel();
        let (commands, queue) = channel();
        let quitting = Arc::new(AtomicBool::new(false));
        let connect: Connect = {
            let quitting = quitting.clone();
            Arc::new(move || match quitting.load(Ordering::Relaxed) {
                true => Err(io::ErrorKind::NotConnected.into()),
                false => connect(),
            })
        };
        let link = Self {
            quitting,
            latest: Arc::default(),
            connect,
            waker,
            sender,
            events,
            commands,
            spectrum: Arc::new(Spectrum {
                running: AtomicBool::new(false),
                wanted: AtomicBool::new(false),
                born: Instant::now(),
                seen: AtomicU64::new(0),
            }),
        };
        link.watch();
        link.run_commands(queue);
        link
    }

    pub fn quitting(&self) -> bool {
        self.quitting.load(Ordering::Relaxed)
    }

    fn watch(&self) {
        let quitting = self.quitting.clone();
        let (connect, sender, waker, latest) = (
            self.connect.clone(),
            self.sender.clone(),
            self.waker.clone(),
            self.latest.clone(),
        );
        thread::spawn(move || {
            let mut reported = false;
            loop {
                match connect().and_then(|c| c.watch(false)) {
                    Ok(pushes) => {
                        for push in pushes {
                            match push {
                                Push::Status(status) => {
                                    reported = false;
                                    lock(&latest).status = Some(status);
                                    waker.wake();
                                }
                                Push::Quit => {
                                    quitting.store(true, Ordering::Relaxed);
                                    waker.wake();
                                    return;
                                }
                                Push::Frame { .. } => {}
                            }
                        }
                    }
                    Err(_) if reported => {}
                    Err(e) => {
                        reported = true;
                        if sender.send(Event::Error(e.to_string())).is_err() {
                            return;
                        }
                        waker.wake();
                    }
                }
                thread::sleep(RETRY);
            }
        });
    }

    fn run_commands(&self, queue: Receiver<Request>) {
        let (connect, sender, waker) = (
            self.connect.clone(),
            self.sender.clone(),
            self.waker.clone(),
        );
        thread::spawn(move || {
            let mut connection: Option<Connection> = None;
            let mut next = None;
            while let Some(request) = next.take().or_else(|| queue.recv().ok()) {
                next = queue.try_recv().ok();
                // 拖动音量时只保存最后一次
                if matches!(
                    (&request, &next),
                    (
                        Request::SetSettings { .. },
                        Some(Request::SetSettings { .. })
                    )
                ) {
                    continue;
                }
                let mut result = Err(io::ErrorKind::NotConnected.into());
                if let Some(c) = &mut connection {
                    result = c.request(&request);
                }
                if result.is_err() {
                    result = connect().and_then(|c| connection.insert(c).request(&request));
                }
                let error = match result {
                    Ok(Response::Error(e)) => e,
                    Ok(_) => continue,
                    Err(e) => {
                        connection = None;
                        e.to_string()
                    }
                };
                if sender.send(Event::Error(error)).is_err() {
                    return;
                }
                waker.wake();
            }
        });
    }

    pub fn take_latest(&self) -> Latest {
        std::mem::take(&mut lock(&self.latest))
    }

    pub fn send(&self, request: Request) {
        let _ = self.commands.send(request);
    }

    pub fn describe(&self, track: Track) {
        let id = TrackId::from(&track);
        self.ask(Request::Describe { track }, |response| {
            let result = match response {
                Ok(Response::Details(details)) => Ok(details),
                Ok(Response::Error(e)) | Err(e) => Err(e),
                Ok(_) => Err("后台返回了无效数据".into()),
            };
            Event::Details(id, result)
        });
    }

    pub fn collection(&self, id: TrackId) {
        let request = Request::Collection { track: id.clone() };
        self.ask(request, |response| {
            let result = match response {
                Ok(Response::Results(list)) => Ok(list),
                Ok(Response::Error(e)) | Err(e) => Err(e),
                Ok(_) => Err("后台返回了无效数据".into()),
            };
            Event::Collection(id, result)
        });
    }

    pub fn search(&self, serial: u64, query: String, source: Source, page: u32, sort: Sort) {
        let request = Request::Search {
            query,
            source,
            page,
            sort: Some(sort),
        };
        self.ask(request, move |response| {
            let result = match response {
                Ok(Response::Results(list)) => Ok(list),
                Ok(Response::Error(e)) | Err(e) => Err(e),
                Ok(_) => Err("后台返回了无效数据".into()),
            };
            Event::Results(serial, source, page, result)
        });
    }

    /// 保存原图，不经过后台。
    pub fn save_cover(&self, url: String, path: PathBuf) {
        let (sender, waker) = (self.sender.clone(), self.waker.clone());
        thread::spawn(move || {
            let result = covers::download(&url)
                .map_err(|e| e.to_string())
                .and_then(|bytes| {
                    let folder = path.parent().unwrap_or(&path);
                    fs::create_dir_all(folder)
                        .and_then(|()| fs::write(&path, bytes))
                        .map_err(|e| e.to_string())
                });
            let _ = sender.send(Event::Saved(result.map(|()| path)));
            waker.wake();
        });
    }

    /// 可能要等网络的请求，单独连接，不挡住别的操作。
    fn ask(
        &self,
        request: Request,
        event: impl FnOnce(Result<Response, String>) -> Event + Send + 'static,
    ) {
        let (connect, sender, waker) = (
            self.connect.clone(),
            self.sender.clone(),
            self.waker.clone(),
        );
        thread::spawn(move || {
            let response = connect().and_then(|mut c| c.request(&request));
            let _ = sender.send(event(response.map_err(|e| e.to_string())));
            waker.wake();
        });
    }

    /// 每次重画时调用。频谱在看得见的时候才接收。
    pub fn want_spectrum(&self, wanted: bool) {
        let state = &self.spectrum;
        state
            .seen
            .store(state.born.elapsed().as_millis() as u64, Ordering::Relaxed);
        state.wanted.store(wanted, Ordering::Relaxed);
        if !wanted || state.running.swap(true, Ordering::Relaxed) {
            return;
        }
        let quitting = self.quitting.clone();
        let (connect, latest, waker, state) = (
            self.connect.clone(),
            self.latest.clone(),
            self.waker.clone(),
            state.clone(),
        );
        thread::spawn(move || {
            if let Ok(pushes) = connect().and_then(|c| c.watch(true)) {
                for push in pushes {
                    if !state.visible() {
                        break;
                    }
                    match push {
                        Push::Frame { position, levels } => {
                            lock(&latest).frame = Some((position, levels));
                            waker.wake();
                        }
                        Push::Quit => quitting.store(true, Ordering::Relaxed),
                        Push::Status(_) => {}
                    }
                }
            }
            state.running.store(false, Ordering::Relaxed);
        });
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

/// 跨线程的队列，供几个工作线程一起取。
pub type Shared<T> = Arc<Mutex<Receiver<T>>>;
