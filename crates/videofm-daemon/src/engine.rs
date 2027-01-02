//! 播放引擎。全部状态归一个线程所有，网络请求在别的线程做完再送回来。

mod collections;

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::thread;
use std::time::{Duration, Instant};

use crate::video::{Job, Watching};
use videofm_core::protocol::{
    self, Account, Details, Download, DownloadState, Login, LoginPhase, Mode, Part, Place,
    Playback, Push, Request, Response, Status, TrackId,
};
use videofm_core::{EndBehavior, FavMode, Favorite, Settings, Sort, Source, Track};
use videofm_player::{Entry, Event, Output, Player};
use videofm_source::{
    Album, Comment, Comments, Error, MAX_PAGE, OFFLINE, Poll, Progress, Rules, Sources, Stream,
    Ticket, Video,
};

use crate::Store;
use crate::albums::Albums;
use crate::fm::{Pool, RECOMMEND, search_words};
use crate::login::{Attempt, Update};
use crate::session::{Session, Shelf};
use crate::store::Account as Saved;

const FRAME: Duration = Duration::from_millis(33);
const TICK: Duration = Duration::from_secs(1);
/// 直链会过期，预先取得的超过这个时间就重新取。
const STREAM_LIFETIME: Duration = Duration::from_secs(30 * 60);
/// 直播随时会下播，地址只用来马上播放。
const LIVE_LIFETIME: Duration = Duration::from_secs(5);
/// 连续这么多首放不出来就停下。搜索结果里常有已失效的视频，少了会误停。
const MAX_FAILURES: u32 = 6;
/// 下载记录最多留这么多条。
const MAX_DOWNLOADS: usize = 20;
const MAX_HISTORY: usize = 50;
const MAX_TIMER: u32 = 360;
const MAX_SEARCHES: usize = 10;
/// 重新取直链之后又放了这么多秒，再断开就再取一次。
const RETRY_AGAIN: f64 = 30.0;
const MAX_PLAYED: usize = 100;
/// 播放时隔多久存一次进度；有别的变化时只等一小会儿，好把连着的几次合成一次。
const SAVE_PROGRESS: Duration = Duration::from_secs(30);
const SAVE_SOON: Duration = Duration::from_secs(2);
/// 播过几秒之后，「上一首」先回到开头。
const RESTART_AFTER: f64 = 4.0;

/// 搜索和取得直链的一方。测试时换成假的。
pub trait Backend: Send + Sync + 'static {
    fn search(
        &self,
        source: Source,
        query: &str,
        page: u32,
        music: bool,
        sort: Sort,
    ) -> Result<Vec<Track>, Error>;
    fn resolve(&self, track: &Track) -> Result<Stream, Error>;
    /// 视频所在的合集。
    fn album(&self, track: &Track) -> Result<Option<Album>, Error>;
    fn set_login(&self, cookie: Option<String>);
    fn login_start(&self) -> Result<Ticket, Error>;
    fn login_poll(&self, ticket: &Ticket) -> Result<Poll, Error>;
    fn account(&self, cookie: &str) -> Result<Option<String>, Error>;
    fn set_browser(&self, browser: Option<String>);
    fn video(&self, track: &Track) -> Result<Video, Error>;
    fn comments(&self, video: &Video) -> Comments;
    fn live_rules(&self, track: &Track) -> Rules;
    /// 一直接收，直到 `alive` 返回假。
    fn live_comments(&self, track: &Track, alive: &dyn Fn() -> bool, send: &mut dyn FnMut(Comment));
    fn download(&self, track: &Track, path: &Path, progress: Progress<'_>) -> Result<(), Error>;
    fn browsers(&self) -> Vec<String>;
    fn browser_logged_in(&self, browser: &str) -> Result<bool, Error>;
}

impl Backend for Sources {
    fn search(
        &self,
        source: Source,
        query: &str,
        page: u32,
        music: bool,
        sort: Sort,
    ) -> Result<Vec<Track>, Error> {
        Sources::search(self, source, query, page, music, sort)
    }
    fn resolve(&self, track: &Track) -> Result<Stream, Error> {
        Sources::resolve(self, track)
    }
    fn album(&self, track: &Track) -> Result<Option<Album>, Error> {
        Sources::album(self, track)
    }
    fn set_login(&self, cookie: Option<String>) {
        Sources::set_login(self, cookie);
    }
    fn login_start(&self) -> Result<Ticket, Error> {
        Sources::login_start(self)
    }
    fn login_poll(&self, ticket: &Ticket) -> Result<Poll, Error> {
        Sources::login_poll(self, ticket)
    }
    fn account(&self, cookie: &str) -> Result<Option<String>, Error> {
        Sources::account(self, cookie)
    }
    fn set_browser(&self, browser: Option<String>) {
        Sources::set_browser(self, browser);
    }
    fn video(&self, track: &Track) -> Result<Video, Error> {
        Sources::video(self, track)
    }
    fn comments(&self, video: &Video) -> Comments {
        Sources::comments(self, video)
    }
    fn live_rules(&self, track: &Track) -> Rules {
        Sources::live_rules(self, track)
    }
    fn live_comments(
        &self,
        track: &Track,
        alive: &dyn Fn() -> bool,
        send: &mut dyn FnMut(Comment),
    ) {
        Sources::live_comments(self, track, alive, send);
    }
    fn download(&self, track: &Track, path: &Path, progress: Progress<'_>) -> Result<(), Error> {
        Sources::download(self, track, path, progress)
    }
    fn browsers(&self) -> Vec<String> {
        Sources::browsers(self)
    }
    fn browser_logged_in(&self, browser: &str) -> Result<bool, Error> {
        Sources::browser_logged_in(self, browser)
    }
}

enum Message {
    Request(Request, Sender<Response>),
    Watch {
        spectrum: bool,
        sender: Sender<Push>,
    },
    Observe(Sender<Now>),
    Position(Sender<f64>),
    Player(Event),
    Found {
        search: u64,
        result: Result<Vec<Track>, Error>,
    },
    Resolved {
        track: Track,
        result: Result<Stream, Error>,
    },
    /// 刚加入播放列表的视频属于哪个合集。
    Joining(Track, Result<Option<Album>, Error>),
    /// 这一批加入的都查完了。
    Joined(Vec<TrackId>),
    /// 直接播放的视频所在的合集。
    Opened(TrackId, Result<Option<Album>, Error>),
    /// 重新查到了一个合集。
    Refreshed(Album),
    Login(Arc<AtomicBool>, Update),
    /// 启动时核对登录是否还有效。
    Checked(Result<Option<String>, Error>),
    BrowserChecked(String, Result<bool, Error>),
    /// 以下各条都带着编号，过时的不理会。
    Video(u64, Result<Video, Error>),
    Comments(u64, Comments),
    Window(u64, videofm_video::Event),
    Download(u64, DownloadState),
}

/// 正在放什么，给托盘和系统的媒体控制显示。
#[derive(Debug, Clone, PartialEq)]
pub struct Now {
    pub track: Option<Track>,
    /// 当前视频有多集时，这一集的标题。
    pub part: Option<String>,
    pub playback: Playback,
    /// 正在看视频时才有，为真表示没有暂停。
    pub video: Option<bool>,
    pub duration: f64,
    pub volume: u8,
    pub muted: bool,
    /// 位置不是自然走到的次数，变了就该重新取 [`Handle::position`]。
    pub jumps: u32,
}

impl Default for Now {
    fn default() -> Self {
        Self {
            track: None,
            part: None,
            playback: Playback::Stopped,
            video: None,
            duration: 0.0,
            volume: 0,
            muted: false,
            jumps: 0,
        }
    }
}

impl Now {
    /// 正在听，或者马上就能听到。
    pub fn playing(&self) -> bool {
        matches!(self.playback, Playback::Playing | Playback::Loading)
    }
}

/// 引擎的入口，可以随意复制给各个连接。
#[derive(Clone)]
pub struct Handle(Sender<Message>);

impl Handle {
    pub fn request(&self, request: Request) -> Response {
        let (sender, reply) = channel();
        let _ = self.0.send(Message::Request(request, sender));
        reply
            .recv()
            .unwrap_or_else(|_| Response::Error("后台已停止".into()))
    }

    /// 持续接收状态，丢掉接收端就停止。
    pub fn watch(&self, spectrum: bool) -> Receiver<Push> {
        let (sender, receiver) = channel();
        let _ = self.0.send(Message::Watch { spectrum, sender });
        receiver
    }

    /// 先收到现在的情况，之后有变化时才收到，正常播放时不会一直通知。
    pub fn observe(&self) -> Receiver<Now> {
        let (sender, receiver) = channel();
        let _ = self.0.send(Message::Observe(sender));
        receiver
    }

    /// 现在放到第几秒。
    pub fn position(&self) -> f64 {
        let (sender, reply) = channel();
        let _ = self.0.send(Message::Position(sender));
        reply.recv().unwrap_or_default()
    }
}

/// 一个视频和它的第几集。
type Episode = (TrackId, u32);

fn episode(track: &Track) -> Episode {
    (track.into(), track.part)
}

/// 收藏里接下来放的视频。`place` 是它在合集里的位置，单独收藏的没有。
struct Pick {
    track: Track,
    place: Option<Shelf>,
}

struct Ready {
    stream: Stream,
    at: Instant,
}

struct Watcher {
    spectrum: bool,
    sender: Sender<Push>,
}

pub struct Engine {
    backend: Arc<dyn Backend>,
    store: Store,
    inbox: Receiver<Message>,
    outbox: Sender<Message>,

    settings: Settings,
    favorites: Vec<Favorite>,
    /// 搜索过的关键词，最近的在前。
    searches: Vec<String>,
    /// 这一轮实际拿去搜索的词。
    played: Vec<Track>,
    disliked: Vec<Track>,
    /// 不感兴趣的视频和合集，以及那些合集里的全部视频。
    unwanted: HashSet<TrackId>,
    /// 播放列表里还没放的。合集放着的时候也在，整个放完才移出。
    queue: Vec<Track>,
    /// 播放列表里正在放的合集，放到第几个记在它自己那里。
    running: Option<String>,
    /// 收藏里正在放的合集，以及放到了第几个。插播时不变，之后从它接着放。
    shelf: Option<Shelf>,
    albums: Albums,
    /// 有几批刚加入的视频还在查属于哪个合集。
    gathering: usize,
    /// 正在查的那些视频，移出播放列表后就不再等。
    joining: Vec<TrackId>,
    /// 在搜索结果里点开的视频，正在查它的合集。换到别的视频就不再等。
    opened: Option<TrackId>,
    /// 随机播放时已经抽中的下一个，提前加载的就是它。
    drawn: Option<TrackId>,
    /// 插播之前放的是哪一首，之后从它接着往下放。
    aside: Option<Track>,
    account: Option<Saved>,
    /// 用哪个浏览器里的 YouTube 登录。
    browser: Option<String>,
    login: Option<(Login, Attempt)>,

    video: Option<Watching>,
    has_mpv: bool,
    /// 不打开真的窗口，供测试使用。
    hidden: bool,
    downloads: Vec<Job>,
    /// 看视频和下载共用的编号。
    serial: u64,

    player: Player,
    entry: Option<Entry>,
    spectrum_on: bool,

    playback: Playback,
    mode: Mode,
    track: Option<Track>,
    /// 出声之前要跳到的位置，重新取直链时用。
    resume_at: f64,
    position: f64,
    duration: f64,
    /// 上次重新取直链时放到第几秒。
    retried_at: Option<f64>,
    failures: u32,
    error: Option<String>,

    pool: Pool,
    search: u64,
    searching: usize,
    /// 这个关键词搜到第几页了。
    page: u32,
    found_any: bool,
    /// 搜到之后马上播放，而不是留着备用。
    want_next: bool,
    upcoming: Option<Track>,
    history: Vec<Track>,

    streams: HashMap<Episode, Ready>,
    /// 当前视频各集的标题，只有一集时为空。
    parts: Vec<String>,
    /// 从播放历史里挑的，放完一集接着放下一集。
    picked: bool,
    resolving: Vec<Episode>,
    details: HashMap<TrackId, Details>,
    /// 正在按顺序播放的搜索结果，以及放到了第几个。
    results: (Vec<Track>, usize),
    asked: Vec<(TrackId, Sender<Response>)>,

    timer: Option<(Instant, u32)>,
    watchers: Vec<Watcher>,
    dirty: bool,
    observers: Vec<Sender<Now>>,
    /// 最近一次通知的内容。
    told: Now,
    jumps: u32,

    /// 什么时候把播放进度存下来。
    save_at: Option<Instant>,
}

fn lifetime(track: &Track) -> Duration {
    match track.is_live() {
        true => LIVE_LIFETIME,
        false => STREAM_LIFETIME,
    }
}

impl Engine {
    /// 读取存档并准备好引擎，随后调用 [`Engine::run`]。
    pub fn new(
        backend: Arc<dyn Backend>,
        store: Store,
        output: Output,
    ) -> std::io::Result<(Self, Handle)> {
        let (settings, favorites) = store.load()?;
        let searches = store.load_searches()?;
        let (outbox, inbox) = channel();
        let handle = Handle(outbox.clone());
        let (played, mut disliked) = (store.load_played()?, store.load_disliked()?);
        for track in disliked.iter_mut().filter(|t| t.title.is_empty()) {
            match played.iter().find(|t| t.same(track)) {
                Some(known) => track.clone_from(known),
                None => track.title.clone_from(&track.id),
            }
        }
        let account = store.load_account()?;
        if let Some(Saved { cookie, .. }) = account.clone() {
            backend.set_login(Some(cookie.clone()));
            let (backend, outbox) = (backend.clone(), outbox.clone());
            thread::spawn(move || {
                let _ = outbox.send(Message::Checked(backend.account(&cookie)));
            });
        }
        let browser = store.load_browser()?;
        if let Some(browser) = browser.clone() {
            backend.set_browser(Some(browser.clone()));
            let (backend, outbox) = (backend.clone(), outbox.clone());
            thread::spawn(move || {
                let result = backend.browser_logged_in(&browser);
                let _ = outbox.send(Message::BrowserChecked(browser, result));
            });
        }
        let hidden = matches!(output, Output::Null);
        let (player, events) = Player::new(output);
        player.set_volume(settings.volume);
        player.set_mute(settings.muted);
        {
            let outbox = outbox.clone();
            thread::spawn(move || {
                for event in events {
                    if outbox.send(Message::Player(event)).is_err() {
                        break;
                    }
                }
            });
        }
        let mut engine = Self {
            backend,
            store,
            inbox,
            outbox,
            settings,
            favorites,
            searches,
            played,
            disliked,
            unwanted: HashSet::new(),
            queue: Vec::new(),
            running: None,
            shelf: None,
            albums: Albums::default(),
            gathering: 0,
            opened: None,
            joining: Vec::new(),
            drawn: None,
            aside: None,
            account,
            browser,
            login: None,
            video: None,
            has_mpv: videofm_video::available(),
            hidden,
            downloads: Vec::new(),
            serial: 0,
            player,
            entry: None,
            spectrum_on: false,
            playback: Playback::Stopped,
            mode: Mode::Fm {
                query: RECOMMEND.into(),
            },
            track: None,
            resume_at: 0.0,
            position: 0.0,
            duration: 0.0,
            retried_at: None,
            failures: 0,
            error: None,
            pool: Pool::default(),
            search: 0,
            searching: 0,
            page: 0,
            found_any: false,
            want_next: false,
            upcoming: None,
            history: Vec::new(),
            streams: HashMap::new(),
            parts: Vec::new(),
            picked: false,
            resolving: Vec::new(),
            details: HashMap::new(),
            results: (Vec::new(), 0),
            asked: Vec::new(),
            timer: None,
            watchers: Vec::new(),
            dirty: false,
            observers: Vec::new(),
            told: Now::default(),
            jumps: 0,
            save_at: None,
        };
        if let Some(session) = engine.store.load_session()? {
            engine.restore(session);
        }
        engine.ready_albums();
        Ok((engine, handle))
    }

    /// 一直运行到收到 `Shutdown`。
    pub fn run(mut self) {
        let mut ticked = Instant::now();
        loop {
            let message = match self.wait() {
                Some(limit) => self.inbox.recv_timeout(limit),
                None => self
                    .inbox
                    .recv()
                    .map_err(|_| RecvTimeoutError::Disconnected),
            };
            let mut changed = message.is_ok();
            match message {
                Ok(Message::Request(request @ (Request::Shutdown | Request::Quit), reply)) => {
                    if request == Request::Quit {
                        for watcher in &self.watchers {
                            let _ = watcher.sender.send(Push::Quit);
                        }
                    }
                    self.save_session();
                    self.player.stop();
                    self.video = None;
                    self.stop_downloads();
                    let _ = reply.send(Response::Ok(Box::new(self.status())));
                    return;
                }
                Ok(message) => self.handle(message),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return,
            }
            self.check_timer();
            self.update_spectrum();
            if self.spectrum_on {
                self.push_frame();
            }
            if ticked.elapsed() >= TICK && !self.watchers.is_empty() {
                ticked = Instant::now();
                self.dirty = true;
            }
            if std::mem::take(&mut self.dirty) {
                changed = true;
                self.push_status();
            }
            if changed {
                self.tell_observers();
            }
            self.keep_session();
        }
    }

    fn tell_observers(&mut self) {
        if self.observers.is_empty() {
            return;
        }
        let now = self.summary();
        if now != self.told {
            self.observers.retain(|o| o.send(now.clone()).is_ok());
            self.told = now;
        }
    }

    fn summary(&self) -> Now {
        Now {
            track: self.track.clone(),
            part: (self.track.as_ref())
                .and_then(|t| self.parts.get(t.part as usize))
                .cloned(),
            playback: self.playback,
            video: self.video.as_ref().map(|v| !v.paused),
            duration: self.duration,
            volume: self.settings.volume,
            muted: self.settings.muted,
            jumps: self.jumps,
        }
    }

    // ---- 播放进度存档 ----

    fn save_within(&mut self, limit: Duration) {
        let at = Instant::now() + limit;
        self.save_at = Some(self.save_at.map_or(at, |old| old.min(at)));
    }

    fn keep_session(&mut self) {
        if self.save_at.is_some_and(|at| Instant::now() >= at) {
            self.save_session();
        }
        if self.playback == Playback::Playing || self.video.is_some() {
            self.save_within(SAVE_PROGRESS);
        }
    }

    fn save_session(&mut self) {
        self.save_at = None;
        let session = Session {
            mode: self.mode.clone(),
            track: self.track.clone(),
            position: self.now(),
            duration: self.duration,
            parts: self.parts.clone(),
            picked: self.picked,
            aside: self.aside.clone(),
            queue: self.queue.clone(),
            running: self.running.clone(),
            shelf: self.shelf.clone(),
            results: self.results.clone(),
            history: self.history.clone(),
            upcoming: self.upcoming.clone(),
            pool: self.pool.clone(),
            page: self.page,
        };
        // 没存上不影响播放
        if let Err(e) = self.store.save_session(&session) {
            eprintln!("播放进度保存失败：{e}");
        }
        let favorites = self.favorites.iter().map(|f| &f.track);
        let all = self.queue.iter().chain(favorites).chain(&self.disliked);
        let used = all.filter(|t| t.collection.is_some());
        let used = used.map(|t| t.id.as_str()).collect();
        self.albums.keep(&self.store, &used);
    }

    /// 停在上次的位置，等用户按播放。
    fn restore(&mut self, session: Session) {
        if session.track.is_some() {
            self.playback = Playback::Paused;
        }
        self.mode = session.mode;
        self.track = session.track;
        self.position = session.position;
        self.duration = session.duration;
        // 已经放完的从头开始
        self.resume_at = match session.position < session.duration {
            true => session.position,
            false => 0.0,
        };
        if self.is_live() {
            self.position = 0.0;
        }
        self.parts = session.parts;
        self.picked = session.picked;
        self.aside = session.aside;
        self.queue = session.queue;
        self.running = session.running;
        self.shelf = session.shelf;
        self.results = session.results;
        self.history = session.history;
        self.upcoming = session.upcoming;
        self.pool = session.pool;
        self.page = session.page;
    }

    /// 最多等多久。没有人看的时候尽量一直等，不占处理器。
    fn wait(&self) -> Option<Duration> {
        if self.spectrum_on {
            return Some(FRAME);
        }
        let active =
            self.playback == Playback::Playing || self.timer.is_some() || self.video.is_some();
        let until = |at: Instant| at.saturating_duration_since(Instant::now());
        [
            (active && !self.watchers.is_empty()).then_some(TICK),
            self.timer.map(|(end, _)| until(end)),
            self.save_at.map(until),
        ]
        .into_iter()
        .flatten()
        .min()
    }

    fn handle(&mut self, message: Message) {
        // 只是查询状态时没有变化可存
        if !matches!(
            message,
            Message::Request(Request::Status, _) | Message::Position(_)
        ) {
            self.save_within(SAVE_SOON);
        }
        match message {
            Message::Request(Request::Describe { track }, reply) => self.describe(track, reply),
            Message::Request(
                Request::Search {
                    query,
                    source,
                    page,
                    sort,
                },
                reply,
            ) => {
                let sort = sort.unwrap_or(self.settings.sort);
                self.list_results(query.trim(), (source, page, sort), reply);
            }
            Message::Request(Request::Collection { track }, reply) => {
                let _ = reply.send(match self.albums.videos(&track.id) {
                    [] => Response::Error("未找到该合集".into()),
                    videos => Response::Results(videos.to_vec()),
                });
            }
            Message::Request(request, reply) => {
                let response = match self.request(request) {
                    Ok(()) => Response::Ok(Box::new(self.status())),
                    Err(e) => Response::Error(e),
                };
                self.dirty = true;
                let _ = reply.send(response);
            }
            Message::Watch { spectrum, sender } => {
                self.has_mpv = videofm_video::available();
                self.watchers.push(Watcher { spectrum, sender });
                self.dirty = true;
            }
            Message::Observe(sender) => {
                if sender.send(self.summary()).is_ok() {
                    self.observers.push(sender);
                }
            }
            Message::Position(reply) => {
                let _ = reply.send(self.now());
            }
            Message::Player(event) => self.player_event(event),
            Message::Found { search, result } if search == self.search => self.found(result),
            Message::Found { .. } => {}
            Message::Resolved { track, result } => self.resolved(track, result),
            Message::Joining(video, result) => self.found_album(&video, result),
            Message::Joined(tracks) => {
                self.gathering -= 1;
                self.joining.retain(|id| !tracks.contains(id));
                self.dirty = true;
            }
            Message::Opened(id, result) => {
                self.gathering -= 1;
                self.opened_album(&id, result);
                self.dirty = true;
            }
            Message::Refreshed(album) => self.refreshed(album),
            Message::Login(stop, update) => {
                if self.login.as_ref().is_some_and(|(_, a)| a.owns(&stop)) {
                    self.login_update(update);
                }
            }
            Message::Checked(result) => self.checked(result),
            Message::BrowserChecked(browser, Ok(false))
                if self.browser == Some(browser.clone()) =>
            {
                self.error = Some(match self.set_browser(None) {
                    Ok(()) => format!("{browser} 中的 YouTube 登录已失效，请重新登录"),
                    Err(e) => e,
                });
                self.dirty = true;
            }
            Message::BrowserChecked(..) => {}
            Message::Video(serial, result) if self.is_watching(serial) => {
                self.video_ready(serial, result);
            }
            Message::Comments(serial, comments) if self.is_watching(serial) => {
                if let Some(video) = &mut self.video {
                    video.add_comments(comments);
                    video.show_comments(&self.settings.danmaku);
                }
            }
            Message::Window(serial, event) if self.is_watching(serial) => {
                self.window_event(event);
            }
            Message::Video(..) | Message::Comments(..) | Message::Window(..) => {}
            Message::Download(serial, state) => self.download_state(serial, state),
        }
    }

    fn request(&mut self, request: Request) -> Result<(), String> {
        match request {
            Request::Status
            | Request::Watch { .. }
            | Request::Describe { .. }
            | Request::Search { .. }
            | Request::Collection { .. }
            | Request::Shutdown
            | Request::Quit => {}
            Request::Fm { query } => self.start_fm(query.trim()),
            Request::PlayResults {
                query,
                tracks,
                index,
            } => self.play_results(query, tracks, index)?,
            Request::PlayFavorites {
                group,
                track,
                video,
            } => self.play_favorites(group, track, video)?,
            Request::Play => self.resume()?,
            Request::Pause => self.pause(),
            Request::Toggle => match self.playback {
                Playback::Playing | Playback::Loading => self.pause(),
                _ => self.resume()?,
            },
            Request::PauseVideo { on } => {
                if let Some(video) = &mut self.video {
                    video.set_pause(on);
                }
            }
            Request::Next => {
                self.failures = 0;
                self.advance(false);
            }
            Request::Prev => self.previous(),
            Request::Seek { seconds } => self.seek(seconds)?,
            Request::PlayHistory { track } => self.play_history(&track)?,
            Request::RemoveHistory { track } => {
                let mut played = self.played.clone();
                played.retain(|t| TrackId::from(t) != track);
                self.save_played(played)?;
            }
            Request::ClearHistory => self.save_played(Vec::new())?,
            Request::AddFavorite { mut track, group } => {
                track.online = None;
                let track = self.rewound(track);
                self.change_favorites(|favorites| {
                    if !favorites.iter().any(|f| f.track.same(&track)) {
                        favorites.insert(0, Favorite { group, track });
                    }
                })?;
            }
            Request::Enqueue { tracks } => self.enqueue(tracks),
            Request::PlayQueued { track, video } => self.play_queued(track, video)?,
            Request::Dequeue { track: Some(track) } => self.dequeue(&track),
            Request::Dequeue { track: None } => {
                self.queue.clear();
                self.joining.clear();
                self.running = None;
            }
            Request::SetDisliked { track, on } => self.set_disliked(track, on)?,
            Request::Login { source, browser } => self.start_login(source, browser)?,
            Request::CancelLogin => self.login = None,
            Request::Logout { source } => {
                self.login = None;
                match source {
                    Source::Bilibili | Source::BiliLive => self.set_account(None)?,
                    Source::Youtube => self.set_browser(None)?,
                }
            }
            Request::OpenVideo { display } => self.open_video(display)?,
            Request::CloseVideo => {
                if self.video.is_some() {
                    self.resume()?;
                }
            }
            Request::Download { track, path } => self.start_download(track, path)?,
            Request::CancelDownload { track } => {
                let id = episode(&track);
                let jobs = self.downloads.iter();
                jobs.filter(|j| (&j.info.track, j.info.part) == (&id.0, id.1))
                    .for_each(Job::cancel);
            }
            Request::ToggleFavorite => self.toggle_favorite()?,
            Request::RemoveFavorites { tracks } => {
                self.change_favorites(|f| {
                    f.retain(|f| !tracks.contains(&TrackId::from(&f.track)))
                })?;
            }
            Request::RenameGroup { from, to } => self.rename_group(&from, to.trim())?,
            Request::SetSettings { settings } => self.set_settings(settings)?,
            Request::ForgetSearches { query } => {
                let mut searches = self.searches.clone();
                searches.retain(|s| query.as_ref().is_some_and(|q| q != s));
                self.save_searches(searches)?;
            }
            Request::Timer { minutes } => {
                if minutes > MAX_TIMER {
                    return Err(format!("定时时长不能超过 {MAX_TIMER} 分钟"));
                }
                let length = Duration::from_secs(u64::from(minutes) * 60);
                self.timer = (minutes > 0).then(|| (Instant::now() + length, minutes * 60));
            }
        }
        Ok(())
    }

    // ---- 选歌 ----

    fn remember_search(&mut self, query: &str) {
        let others = self.searches.iter().filter(|s| *s != query);
        let searches = std::iter::once(query.to_owned())
            .chain(others.cloned())
            .take(MAX_SEARCHES)
            .collect();
        // 历史没存上不影响播放
        if let Err(e) = self.save_searches(searches) {
            eprintln!("{e}");
        }
        self.dirty = true;
    }

    /// 只列出结果，不影响正在播放的。
    fn list_results(
        &mut self,
        query: &str,
        (source, page, sort): (Source, u32, Sort),
        reply: Sender<Response>,
    ) {
        if query.is_empty() {
            let _ = reply.send(Response::Error("请输入关键词".into()));
            return;
        }
        if page <= 1 {
            self.remember_search(query);
        }
        let (backend, query) = (self.backend.clone(), query.to_owned());
        let unwanted = self.unwanted.clone();
        let music = self.settings.music_only;
        thread::spawn(move || {
            let response = match backend.search(source, &query, page.max(1), music, sort) {
                Ok(mut list) => {
                    list.retain(|t| !unwanted.contains(&t.into()));
                    Response::Results(list)
                }
                Err(e) => Response::Error(e.0),
            };
            let _ = reply.send(response);
        });
    }

    fn play_results(
        &mut self,
        query: String,
        tracks: Vec<Track>,
        index: usize,
    ) -> Result<(), String> {
        let track = tracks.get(index).cloned().ok_or("未找到该视频")?;
        let entry = self.album_with(&track);
        self.leave_visited(entry.as_deref());
        self.mode = Mode::Results { query };
        self.results = (tracks, index);
        self.want_next = false;
        self.search += 1;
        self.searching = 0;
        self.upcoming = None;
        self.failures = 0;
        self.start(track.clone(), true);
        match entry {
            Some(id) => self.join_album(id, &track),
            None => self.find_album(&track),
        }
        Ok(())
    }

    /// 结果里的下一个，跳过不感兴趣的。
    fn next_result(&self) -> Option<(usize, Track)> {
        let (tracks, at) = &self.results;
        let mut rest = tracks.iter().enumerate().skip(at + 1);
        rest.find(|(_, t)| !self.dislikes(t))
            .map(|(i, t)| (i, t.clone()))
    }

    fn start_fm(&mut self, query: &str) {
        let query = if query.is_empty() { RECOMMEND } else { query };
        if query != RECOMMEND {
            self.remember_search(query);
        }
        self.leave_visited(None);
        (self.running, self.opened) = (None, None);
        self.mode = Mode::Fm {
            query: query.to_owned(),
        };
        self.pool = Pool::default();
        self.page = 0;
        self.upcoming = None;
        self.failures = 0;
        self.error = None;
        self.halt();
        self.playback = Playback::Loading;
        self.want_next = true;
        self.start_search();
    }

    fn start_search(&mut self) {
        let Mode::Fm { query } = &self.mode else {
            return;
        };
        let words = search_words(query).to_owned();
        // 先放最相关的，放完再往后翻
        self.page = self.page % MAX_PAGE + 1;
        // 推荐每次换一个词，不用翻得很深
        let page = if query == RECOMMEND {
            fastrand::u32(1..=2)
        } else {
            self.page
        };
        self.search += 1;
        self.found_any = false;
        let music = self.settings.music_only;
        let sort = match query == RECOMMEND {
            true => Sort::Recommended,
            false => self.settings.sort,
        };
        let sources = self.enabled_sources();
        self.searching = sources.len();
        for source in sources {
            let (backend, outbox) = (self.backend.clone(), self.outbox.clone());
            let (words, search) = (words.clone(), self.search);
            thread::spawn(move || {
                let mut result = backend.search(source, &words, page, music, sort);
                // 冷门的词没有那么多页
                if page > 1 && matches!(&result, Ok(list) if list.is_empty()) {
                    result = backend.search(source, &words, 1, music, sort);
                }
                let _ = outbox.send(Message::Found { search, result });
            });
        }
    }

    /// 随机 FM 用哪些音源。直播不会自己放完，只开启了直播时才用。
    fn enabled_sources(&self) -> Vec<Source> {
        let all = self.settings.sources();
        let videos: Vec<_> = all.iter().copied().filter(|s| !s.is_live()).collect();
        if videos.is_empty() { all } else { videos }
    }

    fn found(&mut self, result: Result<Vec<Track>, Error>) {
        self.searching -= 1;
        match result {
            Ok(list) => {
                self.found_any |= list.iter().any(|t| !self.dislikes(t));
                self.pool.add(list);
                let unwanted = &self.unwanted;
                self.pool.retain(|t| !unwanted.contains(&t.into()));
            }
            Err(e) => self.error = Some(e.0),
        }
        if self.want_next {
            if let Some(track) = self.upcoming.take().or_else(|| self.pool.take()) {
                self.want_next = false;
                self.error = None;
                self.start(track, true);
            } else if self.searching == 0 {
                if self.found_any {
                    // 找到的都放过了，从头再来
                    self.pool.forget();
                    self.start_search();
                } else {
                    self.want_next = false;
                    self.playback = Playback::Stopped;
                    self.error.get_or_insert_with(|| "未找到相关内容".into());
                }
            }
        } else if self.playback == Playback::Playing {
            self.prepare_next();
        }
        self.dirty = true;
    }

    fn play_favorites(
        &mut self,
        group: Option<String>,
        id: Option<TrackId>,
        video: Option<String>,
    ) -> Result<(), String> {
        let list = self.favorite_list(group.as_deref());
        let track = match &id {
            Some(id) => list.into_iter().find(|t| TrackId::from(t) == *id),
            None => list.into_iter().find(|t| self.first_pick(t).is_some()),
        };
        let track = track.ok_or("未找到该收藏")?;
        let pick = match video {
            Some(video) => self
                .video_index(&track.id, &video)
                .map(|i| self.pick_at(&track.id, i)),
            None => self.first_pick(&track),
        };
        let pick = pick.ok_or("未找到该视频")?;
        self.leave_visited(None);
        self.mode = Mode::Favorites { group };
        self.want_next = false;
        self.search += 1;
        self.upcoming = None;
        self.failures = 0;
        self.start_favorite(pick, true);
        Ok(())
    }

    fn start_favorite(&mut self, pick: Pick, remember: bool) {
        self.start(pick.track, remember);
        // 合集里的分集视频逐集放，单独收藏的只放那一集
        self.picked = pick.place.is_some();
        self.shelf = pick.place;
        if let Some(Shelf { id, .. }) = self.shelf.clone() {
            self.refresh(&id);
        }
    }

    /// 放一个收藏时先放哪个视频。整个合集都不感兴趣时返回 `None`。
    fn first_pick(&self, track: &Track) -> Option<Pick> {
        let at = match track.collection {
            Some(_) => self.wanted_from(&track.id, 0)?,
            None => {
                return Some(Pick {
                    track: track.clone(),
                    place: None,
                });
            }
        };
        Some(self.pick_at(&track.id, at))
    }

    fn pick_at(&self, id: &str, at: usize) -> Pick {
        let track = self.albums.videos(id)[at].clone();
        let place = Shelf {
            id: id.to_owned(),
            at,
            video: track.id.clone(),
        };
        Pick {
            track,
            place: Some(place),
        }
    }

    fn favorite_list(&self, group: Option<&str>) -> Vec<Track> {
        let list = self
            .favorites
            .iter()
            .filter(|f| group.is_none_or(|g| f.group == g));
        list.map(|f| f.track.clone()).collect()
    }

    /// 收藏里正在放的合集，已经不在列表里的不算。
    fn shelved(&self, list: &[Track]) -> Option<&Shelf> {
        let shelf = self.shelf.as_ref()?;
        let mut all = list.iter().filter(|t| t.collection.is_some());
        all.any(|t| t.id == shelf.id).then_some(shelf)
    }

    /// 收藏模式下的下一首。`None` 表示放完了。
    fn next_favorite(&self, group: Option<&str>) -> Option<Pick> {
        let list = self.favorite_list(group);
        let shelved = self.shelved(&list);
        if let Some(Shelf { id, at, video }) = shelved
            && let Some(next) = self.wanted_from(id, self.after(id, *at, video))
        {
            return Some(self.pick_at(id, next));
        }
        let at = match shelved {
            Some(shelf) => list.iter().position(|f| f.id == shelf.id),
            None => (self.aside.as_ref().or(self.track.as_ref()))
                .and_then(|t| list.iter().position(|f| f.same(t))),
        };
        let rest = &list[at.map_or(0, |i| i + 1)..];
        let again = match self.settings.fav_mode {
            FavMode::Loop => &list[..],
            FavMode::Sequential => &[],
        };
        let mut next = rest.iter().chain(again);
        next.find_map(|t| self.first_pick(t))
    }

    /// 收藏模式下的上一首，到头了就从最后一个接着往前。
    fn previous_favorite(&self, group: Option<&str>) -> Option<Pick> {
        let list = self.favorite_list(group);
        let shelved = self.shelved(&list);
        if let Some(Shelf { id, at, .. }) = shelved
            && let Some(before) = self.wanted_before(id, *at)
        {
            return Some(self.pick_at(id, before));
        }
        let at = match shelved {
            Some(shelf) => list.iter().position(|f| f.id == shelf.id),
            None => (self.track.as_ref()).and_then(|t| list.iter().position(|f| f.same(t))),
        };
        let (before, rest) = list.split_at(at.unwrap_or(0));
        let mut before = before.iter().rev().chain(rest.iter().rev());
        before.find_map(|track| match track.collection {
            Some(_) => {
                let last = self.wanted_before(&track.id, usize::MAX)?;
                Some(self.pick_at(&track.id, last))
            }
            None => self.first_pick(track),
        })
    }

    fn advance(&mut self, ended: bool) {
        if ended && self.settings.end_behavior == EndBehavior::Pause {
            self.finish();
            return;
        }
        if let Some(track) = self.other_part(1) {
            self.start_part(track);
            return;
        }
        if let Some((index, video)) = self.next_video() {
            self.start_video(index, video);
            return;
        }
        if let Some(id) = self.running.take() {
            self.queue.retain(|t| t.id != id);
            // 合集只有第一个进了历史，往回翻时应该先到最后放的这个
            if let Some(track) = self.track.clone() {
                self.remember(track);
            }
        }
        while let Some(index) = self.next_queued() {
            if self.start_queued(index) {
                return;
            }
        }
        match &self.mode {
            Mode::Favorites { group } => match self.next_favorite(group.as_deref()) {
                Some(pick) => self.start_favorite(pick, true),
                None => self.finish(),
            },
            Mode::Results { .. } => match self.next_result() {
                Some((index, track)) => {
                    self.results.1 = index;
                    self.start(track, true);
                }
                None => self.finish(),
            },
            Mode::Fm { .. } => match self.upcoming.take().or_else(|| self.pool.take()) {
                Some(track) => self.start(track, true),
                None => {
                    self.halt();
                    self.playback = Playback::Loading;
                    self.want_next = true;
                    if self.searching == 0 {
                        self.start_search();
                    }
                }
            },
        }
    }

    /// 前后的一集。随机 FM 和收藏只放选中的那一集，免得一直困在一个视频里。
    fn other_part(&self, step: i32) -> Option<Track> {
        if !self.picked && !matches!(self.mode, Mode::Results { .. }) {
            return None;
        }
        let track = self.track.as_ref()?;
        let part = track.part.checked_add_signed(step)?;
        if part as usize >= self.parts.len() || self.dislikes(track) {
            return None;
        }
        Some(Track {
            part,
            ..track.clone()
        })
    }

    fn start_part(&mut self, track: Track) {
        let (picked, aside, running) = (self.picked, self.aside.take(), self.running.take());
        let opened = self.opened.take();
        if let Some(entry) = self
            .queue
            .iter_mut()
            .find(|t| Some(&t.id) == running.as_ref())
            && let Some(place) = &mut entry.collection
        {
            place.part = track.part;
        }
        self.start(track, false);
        (self.picked, self.aside, self.running) = (picked, aside, running);
        self.opened = opened;
    }

    /// 插播一首，放完后继续原来的随机 FM、收藏或搜索结果。
    fn start_aside(&mut self, track: Track) {
        let aside = self.aside.take().or_else(|| self.track.clone());
        self.start(track, true);
        (self.picked, self.aside) = (true, aside);
    }

    /// 播放列表里接下来放哪一个，正在放的合集不算。
    fn next_queued(&mut self) -> Option<usize> {
        let waiting = |t: &Track| Some(&t.id) != self.running.as_ref();
        let waiting = (0..self.queue.len()).filter(|i| waiting(&self.queue[*i]));
        let waiting: Vec<usize> = waiting.collect();
        let first = *waiting.first()?;
        if !self.settings.queue_shuffle {
            return Some(first);
        }
        let drawn = self.drawn.as_ref();
        let drawn = drawn.and_then(|d| self.queue.iter().position(|t| TrackId::from(t) == *d));
        let drawn = drawn.filter(|i| waiting.contains(i));
        let index = drawn.unwrap_or_else(|| waiting[fastrand::usize(..waiting.len())]);
        self.drawn = Some(TrackId::from(&self.queue[index]));
        Some(index)
    }

    /// 开始放播放列表里的第 `index` 个。返回假表示它没有能放的，已经移出。
    fn start_queued(&mut self, index: usize) -> bool {
        let (track, video) = match self.opening(index) {
            Some(opening) => opening,
            None => {
                self.queue.remove(index);
                return false;
            }
        };
        match video {
            Some(video) => self.enter(index, video, track),
            None => {
                self.queue.remove(index);
                self.start_aside(track);
            }
        }
        true
    }

    /// 播放列表里的第 `index` 个从哪个视频开始放。是合集时还有这个视频排在第几。
    fn opening(&self, index: usize) -> Option<(Track, Option<usize>)> {
        let entry = &self.queue[index];
        let Some(place) = &entry.collection else {
            return Some((entry.clone(), None));
        };
        let at = place.at as usize;
        let video = self.queued_from(entry, at)?;
        let part = if video == at { place.part } else { 0 };
        let track = self.albums.videos(&entry.id)[video].clone();
        Some((Track { part, ..track }, Some(video)))
    }

    fn play_queued(&mut self, id: Option<TrackId>, video: Option<String>) -> Result<(), String> {
        let index = match &id {
            Some(id) => self.queue.iter().position(|t| TrackId::from(t) == *id),
            // 正放着合集就接着放它
            None => self.running_index().or_else(|| self.next_queued()),
        };
        let index = index.ok_or("未找到该视频")?;
        self.failures = 0;
        let same = self.running_index() == Some(index);
        if let Some(video) = video {
            let entry = &self.queue[index].id;
            let at = self.video_index(entry, &video).ok_or("未找到该视频")?;
            if same {
                self.start_video(index, at);
                return Ok(());
            }
            // 点名要听的，标记过不感兴趣也放
            let track = self.albums.videos(entry)[at].clone();
            self.enter(index, at, track);
            return Ok(());
        }
        if same {
            return self.resume();
        }
        match self.start_queued(index) {
            true => Ok(()),
            false => Err("该合集里的视频都已标记为不感兴趣".into()),
        }
    }

    fn enqueue(&mut self, tracks: Vec<Track>) {
        let mut unknown = Vec::new();
        for mut track in tracks {
            let mut queue = self.queue.iter_mut();
            if let Some(entry) = queue.find(|t| t.stands_for(track.source, &track.id)) {
                if let Some(place) = entry.collection.as_mut().filter(|c| c.visiting) {
                    place.visiting = false;
                    place.added.push(entry.id.clone());
                }
                continue;
            }
            if track.collection.is_some() {
                track = self.rewound(track);
                if let Some(place) = &mut track.collection {
                    // 记下是整个加进来的，撤销其中一个视频时还留着
                    place.added.push(track.id.clone());
                }
            } else if track.source == Source::Bilibili {
                // 同一个合集已经在播放列表里，不用再查
                let mut queue = self.queue.iter().filter(|t| t.collection.is_some());
                let known = queue.find(|t| self.video_index(&t.id, &track.id).is_some());
                if let Some(entry) = known.cloned() {
                    self.queue.push(track);
                    self.gather(entry, None);
                    continue;
                }
                unknown.push(track.clone());
            }
            self.queue.push(track);
        }
        self.find_albums(unknown);
        if self.track.is_none() && self.playback == Playback::Stopped {
            self.failures = 0;
            self.advance(false);
        } else if self.playback == Playback::Playing {
            self.prepare_next();
        }
    }

    /// 移出一项。给的是合集里的视频时，只撤销加入它的那一次，全都撤销了才移出合集。
    fn dequeue(&mut self, id: &TrackId) {
        self.joining.retain(|joining| joining != id);
        let same = |t: &Track| t.stands_for(id.source, &id.id);
        let Some(index) = self.queue.iter().position(same) else {
            return;
        };
        let entry = &mut self.queue[index];
        let running = self.running.as_ref() == Some(&entry.id);
        if let Some(place) = entry.collection.as_mut().filter(|_| entry.id != id.id) {
            place.added.retain(|v| *v != id.id);
            if !place.added.is_empty() {
                let videos = self.albums.videos(&entry.id);
                let whole = place.added.contains(&entry.id);
                let first = |t: &Track| whole || place.added.contains(&t.id);
                let first = videos.iter().position(first);
                if let Some(at) = first.filter(|_| place.video == id.id && !running) {
                    self.aim(index, at, 0);
                }
                return;
            }
        }
        if running {
            self.running = None;
        }
        self.queue.remove(index);
    }

    /// 停在这一首的末尾，再按播放会从头开始。
    fn finish(&mut self) {
        self.halt();
        self.playback = Playback::Paused;
        self.position = self.duration;
        self.resume_at = 0.0;
        self.dirty = true;
    }

    fn previous(&mut self) {
        self.failures = 0;
        if !self.is_live() && self.now() > RESTART_AFTER {
            let _ = self.seek(0.0);
            return;
        }
        if let Some(track) = self.other_part(-1) {
            self.start_part(track);
            return;
        }
        if let Some((index, at)) = self.previous_video() {
            self.start_video(index, at);
            return;
        }
        if let Some(track) = self.aside.take() {
            let collection = self.queue.iter().find(|t| {
                let place = t.collection.as_ref();
                place.is_some_and(|c| t.source == track.source && c.video == track.id)
            });
            let collection = collection.map(|t| t.id.clone());
            self.start(track, false);
            // 插播之前在放合集的，回去之后接着放合集
            self.picked = collection.is_some() || self.shelf_place().is_some();
            self.running = collection;
            return;
        }
        if let Mode::Favorites { group } = &self.mode
            && let Some(pick) = self.previous_favorite(group.as_deref())
        {
            self.start_favorite(pick, false);
            return;
        }
        if matches!(self.mode, Mode::Results { .. }) {
            let (tracks, at) = &self.results;
            let before = tracks.iter().enumerate().take(*at).rev();
            let mut before = before.filter(|(_, t)| !self.dislikes(t));
            if let Some((index, track)) = before.next().map(|(i, t)| (i, t.clone())) {
                self.results.1 = index;
                self.start(track, false);
                return;
            }
        }
        if self.history.len() > 1 {
            self.history.pop();
            if let Some(track) = self.history.last().cloned() {
                self.start(track, false);
                return;
            }
        }
        let _ = self.seek(0.0);
    }

    /// 提前取好下一首的直链，切歌时不用等。
    fn prepare_next(&mut self) {
        if let Some(track) = self.other_part(1) {
            self.prepare(&track);
            return;
        }
        if let Some((index, at)) = self.next_video() {
            let track = self.albums.videos(&self.queue[index].id)[at].clone();
            self.prepare(&track);
            return;
        }
        if let Some((track, _)) = self.next_queued().and_then(|index| self.opening(index)) {
            self.prepare(&track);
            return;
        }
        let next = match &self.mode {
            Mode::Favorites { group } => {
                let next = self.next_favorite(group.as_deref());
                next.map(|pick| pick.track)
            }
            Mode::Results { .. } => self.next_result().map(|(_, track)| track),
            Mode::Fm { .. } => {
                if self.upcoming.is_none() {
                    self.upcoming = self.pool.take();
                }
                if self.pool.is_empty() && self.searching == 0 && self.upcoming.is_none() {
                    self.start_search();
                }
                self.upcoming.clone()
            }
        };
        if let Some(track) = next {
            self.prepare(&track);
        }
    }

    // ---- 播放 ----

    fn start(&mut self, track: Track, remember: bool) {
        self.halt();
        if remember {
            self.remember(track.clone());
        }
        self.playback = Playback::Loading;
        self.want_next = false;
        self.position = 0.0;
        self.resume_at = 0.0;
        self.retried_at = None;
        self.duration = f64::from(track.duration);
        if !self.track.as_ref().is_some_and(|t| t.same(&track)) {
            self.parts.clear();
        }
        self.picked = false;
        self.aside = None;
        self.running = None;
        self.opened = None;
        self.track = Some(track);
        self.dirty = true;
        self.load();
    }

    fn remember(&mut self, track: Track) {
        if self.history.last() != Some(&track) {
            self.history.push(track);
        }
        if self.history.len() > MAX_HISTORY {
            self.history.remove(0);
        }
    }

    /// 播放当前歌曲，直链还没有就先去取。
    fn load(&mut self) {
        let Some(track) = self.track.clone() else {
            return;
        };
        let id = episode(&track);
        let fresh = self
            .streams
            .get(&id)
            .filter(|r| r.at.elapsed() < lifetime(&track));
        let Some(stream) = fresh.map(|r| r.stream.clone()) else {
            self.resolve(&track);
            return;
        };
        self.parts.clone_from(&stream.parts);
        let at = std::mem::take(&mut self.resume_at);
        self.position = at;
        self.entry = Some(match track.is_live() {
            true => self.player.load_live(&stream.urls, &stream.headers, at),
            false => self.player.load(&stream.urls, &stream.headers, at),
        });
        if let (Some(title), Some(track)) = (stream.title, &mut self.track) {
            track.title = title;
        }
        self.dirty = true;
    }

    fn prepare(&mut self, track: &Track) {
        if !track.is_live() {
            self.resolve(track);
        }
    }

    fn resolve(&mut self, track: &Track) {
        let id = episode(track);
        let fresh = self
            .streams
            .get(&id)
            .is_some_and(|r| r.at.elapsed() < lifetime(track));
        if fresh || self.resolving.contains(&id) {
            return;
        }
        self.resolving.push(id);
        let (backend, outbox, track) = (self.backend.clone(), self.outbox.clone(), track.clone());
        thread::spawn(move || {
            let result = backend.resolve(&track);
            let _ = outbox.send(Message::Resolved { track, result });
        });
    }

    fn resolved(&mut self, track: Track, result: Result<Stream, Error>) {
        let id = TrackId::from(&track);
        self.resolving.retain(|r| *r != episode(&track));
        let response = match &result {
            Ok(stream) => {
                let details = Details {
                    quality: stream.quality.clone(),
                    views: stream.views,
                    published: stream.published,
                    description: stream.description.clone(),
                };
                self.details.insert(id.clone(), details.clone());
                Response::Details(details)
            }
            Err(e) => Response::Error(e.0.clone()),
        };
        self.asked.retain(|(asked, reply)| {
            let hit = *asked == id;
            if hit {
                let _ = reply.send(response.clone());
            }
            !hit
        });
        let waiting = self.playback == Playback::Loading
            && self.entry.is_none()
            && self
                .track
                .as_ref()
                .is_some_and(|t| episode(t) == episode(&track));
        if let (Ok(stream), Some(current)) = (&result, &self.track)
            && episode(current) == episode(&track)
        {
            self.parts.clone_from(&stream.parts);
        }
        // 合集标记之后又更新了，新的视频取得资料时才认得出来
        let album = result.as_ref().ok().and_then(|s| s.collection.as_ref());
        if album.is_some_and(|id| self.disliked.iter().any(|t| t.id == *id))
            && matches!(self.mode, Mode::Fm { .. })
        {
            self.unwanted.insert(id.clone());
            if let Some(album) = album.cloned() {
                self.refresh(&album);
            }
            if self
                .upcoming
                .take_if(|t| TrackId::from(&*t) == id)
                .is_some()
            {
                self.prepare_next();
                return;
            }
            if waiting && !self.picked {
                self.advance(false);
                return;
            }
        }
        match result {
            Ok(stream) => {
                self.streams.retain(|_, r| r.at.elapsed() < STREAM_LIFETIME);
                self.streams.insert(
                    episode(&track),
                    Ready {
                        stream,
                        at: Instant::now(),
                    },
                );
                if waiting {
                    self.load();
                }
            }
            Err(e) if waiting => self.failed(e.0),
            Err(_) => {
                // 备用的这首放不了，换一首备用
                if self.upcoming.as_ref().is_some_and(|t| t.same(&track)) {
                    self.upcoming = None;
                }
            }
        }
    }

    fn player_event(&mut self, event: Event) {
        self.dirty = true;
        match event {
            Event::Started(entry) if self.entry == Some(entry) => {
                if let Some(duration) = self.player.duration() {
                    self.duration = duration;
                }
                self.playback = Playback::Playing;
                // 取地址和缓冲花了时间，位置到这时才开始走
                self.jumps += 1;
                self.failures = 0;
                self.error = None;
                self.note_played();
                self.prepare_next();
            }
            Event::Moved(entry) if self.entry == Some(entry) => self.jumps += 1,
            Event::Finished(entry) if self.entry == Some(entry) => {
                self.entry = None;
                self.advance(true);
            }
            Event::Failed(entry, reason) if self.entry == Some(entry) => {
                if self.video.is_some() {
                    // 暂停太久断开了，关掉视频后会重新加载
                    self.entry = None;
                    return;
                }
                self.position = self.player.position();
                self.entry = None;
                // 刚重新取过又失败，就不再试了
                if (self.retried_at).is_some_and(|at| self.position < at + RETRY_AGAIN) {
                    self.failed(reason);
                } else {
                    self.reload();
                }
            }
            // 换一首也一样放不了，停在原处等设备恢复
            Event::NoOutput(entry, reason) if self.entry == Some(entry) => {
                self.entry = None;
                self.position = self.player.position();
                self.resume_at = self.position;
                self.playback = Playback::Paused;
                self.error = Some(reason);
            }
            _ => {}
        }
    }

    /// 直链可能过期了，重新取一次，从断开的地方接着放。
    fn reload(&mut self) {
        self.retried_at = Some(self.position);
        self.resume_at = self.position;
        self.playback = Playback::Loading;
        if let Some(track) = &self.track {
            self.streams.remove(&episode(track));
        }
        self.load();
    }

    fn is_live(&self) -> bool {
        self.track.as_ref().is_some_and(Track::is_live)
    }

    /// 直播放不下去了，是否停在这里。自动轮到的换下一个，自己选的和听过的停下。
    fn stays_on_live(&self) -> bool {
        self.is_live()
            && self.queue.is_empty()
            && self.aside.is_none()
            && match self.mode {
                Mode::Results { .. } => true,
                Mode::Favorites { .. } => self.position > 0.0,
                Mode::Fm { .. } => false,
            }
    }

    fn failed(&mut self, mut reason: String) {
        if reason == OFFLINE && self.position > 0.0 {
            reason = protocol::ENDED.into();
        }
        if self.stays_on_live() {
            self.finish();
            self.error = Some(reason);
            return;
        }
        self.failures += 1;
        if self.failures >= MAX_FAILURES
            || matches!(self.mode, Mode::Favorites { .. })
                && self.favorites.len() < 2
                && self.running.is_none()
                && self.shelf.is_none()
        {
            self.halt();
            self.playback = Playback::Stopped;
        } else {
            self.advance(false);
        }
        self.error = Some(reason);
        self.dirty = true;
    }

    /// 让播放器静下来，不改变当前歌曲。
    fn halt(&mut self) {
        self.video = None;
        if self.entry.take().is_some() {
            self.player.stop();
        }
    }

    /// 现在放到第几秒。
    fn now(&mut self) -> f64 {
        if let Some(video) = &self.video {
            self.position = video.position();
        } else if self.playback == Playback::Playing && self.entry.is_some() {
            self.position = self.player.position();
        }
        self.position
    }

    fn pause(&mut self) {
        if let Some(video) = &mut self.video {
            video.set_pause(true);
            return;
        }
        match self.playback {
            // 直播不能停在原处，继续时重新连接，收听最新的
            Playback::Playing if self.is_live() => {
                self.resume_at = self.now();
                self.halt();
                self.playback = Playback::Paused;
            }
            Playback::Playing => {
                self.now();
                self.player.set_pause(true);
                self.playback = Playback::Paused;
            }
            Playback::Loading => {
                self.halt();
                self.resume_at = self.position;
                self.want_next = false;
                self.playback = Playback::Paused;
            }
            _ => {}
        }
    }

    /// 正在看视频时关掉它，从看到的地方接着听。
    fn resume(&mut self) -> Result<(), String> {
        if let Some(video) = self.video.take() {
            match self.is_live() {
                true => {
                    self.resume_at = video.position();
                    self.position = self.resume_at;
                }
                false => self.seek(video.position())?,
            }
        }
        if matches!(self.playback, Playback::Playing | Playback::Loading) {
            return Ok(());
        }
        let ended = !self.is_live() && self.entry.is_none() && self.position >= self.duration;
        let waiting = |t: &Track| Some(&t.id) != self.running.as_ref();
        let more = self.next_video().is_some() || self.queue.iter().any(waiting);
        if ended && more {
            self.failures = 0;
            self.advance(false);
            return Ok(());
        }
        if self.track.is_none() {
            let Mode::Fm { query } = self.mode.clone() else {
                return Ok(());
            };
            self.start_fm(&query);
            return Ok(());
        }
        if self.entry.is_some() {
            self.player.set_pause(false);
            self.playback = Playback::Playing;
            return Ok(());
        }
        self.failures = 0;
        self.retried_at = None;
        self.error = None;
        self.position = self.resume_at;
        self.playback = Playback::Loading;
        self.load();
        Ok(())
    }

    fn seek(&mut self, seconds: f64) -> Result<(), String> {
        if !seconds.is_finite() {
            return Err("播放位置无效".into());
        }
        if self.is_live() {
            return Err("直播不能跳转".into());
        }
        let seconds = seconds.clamp(0.0, (self.duration - 1.0).max(0.0));
        if let Some(video) = &mut self.video {
            // mpv 跳到之后会再通知
            video.seek(seconds);
            self.position = seconds;
            return Ok(());
        }
        self.jumps += 1;
        if self.entry.is_some() {
            self.player.seek(seconds);
        } else {
            self.resume_at = seconds;
        }
        self.position = seconds;
        Ok(())
    }

    fn check_timer(&mut self) {
        if self.timer.is_some_and(|(end, _)| Instant::now() >= end) {
            self.timer = None;
            self.pause();
            self.dirty = true;
        }
    }

    // ---- 播放历史和不感兴趣 ----

    /// 真正出声之后才记入历史。重复播放的只留最近一次。
    fn note_played(&mut self) {
        let Some(mut track) = self.track.clone() else {
            return;
        };
        // 人气很快就过时了，不存
        track.online = None;
        if self
            .played
            .last()
            .is_some_and(|t| episode(t) == episode(&track))
        {
            return;
        }
        let mut played = self.played.clone();
        played.retain(|t| !t.same(&track));
        played.push(track);
        played.drain(..played.len().saturating_sub(MAX_PLAYED));
        // 历史没存上不影响播放
        if let Err(e) = self.save_played(played) {
            eprintln!("{e}");
        }
    }

    fn save_played(&mut self, played: Vec<Track>) -> Result<(), String> {
        (self.store.save_played(&played)).map_err(|e| format!("播放历史保存失败：{e}"))?;
        self.played = played;
        Ok(())
    }

    /// 放完这一首后，继续原来的随机 FM 或收藏。
    fn play_history(&mut self, id: &TrackId) -> Result<(), String> {
        let track = self.played.iter().find(|t| TrackId::from(*t) == *id);
        let track = track.cloned().ok_or("未找到该歌曲")?;
        self.failures = 0;
        self.start_aside(track);
        Ok(())
    }

    fn dislikes(&self, track: &Track) -> bool {
        self.unwanted.contains(&track.into())
    }

    fn save_disliked(&mut self, disliked: Vec<Track>) -> Result<(), String> {
        if disliked != self.disliked {
            (self.store.save_disliked(&disliked)).map_err(|e| format!("保存失败：{e}"))?;
            self.disliked = disliked;
        }
        Ok(())
    }

    fn set_disliked(&mut self, track: Track, on: bool) -> Result<(), String> {
        let track = self.rewound(track);
        let id = TrackId::from(&track);
        let mut disliked = self.disliked.clone();
        disliked.retain(|d| !d.same(&track));
        if on {
            disliked.push(track.clone());
        }
        self.save_disliked(disliked)?;
        self.list_unwanted();
        if !on {
            return Ok(());
        }
        // 标记合集时，里面的视频也都不再放
        let mut all = HashSet::from([id.clone()]);
        if track.collection.is_some() {
            all.extend(self.albums.videos(&track.id).iter().map(TrackId::from));
        }
        let wanted = |t: &Track| !all.contains(&t.into());
        for entry in &mut self.queue {
            if let Some(place) = &mut entry.collection
                && entry.source == id.source
                && place.added.contains(&id.id)
            {
                // 加入之后才标记的，不再算特意要听的
                place.added.retain(|v| *v != id.id && *v != entry.id);
                place.added.push(entry.id.clone());
            }
        }
        self.pool.retain(wanted);
        self.queue.retain(wanted);
        self.aside = self.aside.take().filter(wanted);
        self.upcoming = self.upcoming.take().filter(wanted);
        self.history.retain(wanted);
        let current = self.track.as_ref().is_some_and(|t| !wanted(t));
        let running = self.running.is_some();
        if self.running_index().is_none() {
            self.running = None;
        }
        // 移出收藏之后就不知道下一首是谁了，所以先找好
        let next = match &self.mode {
            Mode::Favorites { group } if current && !running => {
                self.next_favorite(group.as_deref())
            }
            _ => None,
        };
        // 合集里单独收藏的视频留着
        self.change_favorites(|f| f.retain(|f| TrackId::from(&f.track) != id))?;
        if current {
            self.failures = 0;
            match next.filter(|pick| wanted(&pick.track)) {
                Some(pick) => self.start_favorite(pick, true),
                None if matches!(self.mode, Mode::Favorites { .. }) && !running => self.finish(),
                None => self.advance(false),
            }
        }
        Ok(())
    }

    // ---- 登录 ----

    fn start_login(&mut self, source: Source, browser: Option<String>) -> Result<(), String> {
        let browser = match source {
            Source::Bilibili | Source::BiliLive => None,
            Source::Youtube => Some(browser.ok_or("请选择浏览器")?),
        };
        let outbox = self.outbox.clone();
        let attempt = Attempt::start(self.backend.clone(), browser, move |stop, update| {
            let _ = outbox.send(Message::Login(stop.clone(), update));
        });
        let login = Login {
            source,
            url: String::new(),
            phase: LoginPhase::Preparing,
        };
        self.login = Some((login, attempt));
        Ok(())
    }

    fn login_update(&mut self, update: Update) {
        let phase = match update {
            Update::Phase(phase) => phase,
            Update::Code(url) => {
                if let Some((login, _)) = &mut self.login {
                    login.url = url;
                }
                LoginPhase::Waiting
            }
            Update::Done(account) => match self.set_account(Some(account)) {
                Ok(()) => LoginPhase::Done,
                Err(e) => LoginPhase::Failed(e),
            },
            Update::Browser(browser) => match self.set_browser(Some(browser)) {
                Ok(()) => LoginPhase::Done,
                Err(e) => LoginPhase::Failed(e),
            },
        };
        if let Some((login, _)) = &mut self.login {
            login.phase = phase;
        }
        self.dirty = true;
    }

    fn set_account(&mut self, account: Option<Saved>) -> Result<(), String> {
        (self.store.save_account(account.as_ref()))
            .map_err(|e| format!("登录信息保存失败：{e}"))?;
        self.backend
            .set_login(account.as_ref().map(|a| a.cookie.clone()));
        self.account = account;
        self.search_again();
        Ok(())
    }

    fn set_browser(&mut self, browser: Option<String>) -> Result<(), String> {
        (self.store.save_browser(browser.as_deref()))
            .map_err(|e| format!("登录设置保存失败：{e}"))?;
        self.backend.set_browser(browser.clone());
        self.browser = browser;
        self.search_again();
        Ok(())
    }

    /// 换账号后搜索结果会不同，还没放的重新搜。
    fn search_again(&mut self) {
        if matches!(self.mode, Mode::Fm { .. }) {
            self.pool.discard();
            self.upcoming = None;
            self.page = 0;
            self.search += 1;
            self.searching = 0;
            if self.want_next {
                self.start_search();
            } else if self.playback == Playback::Playing {
                self.prepare_next();
            }
        }
    }

    fn checked(&mut self, result: Result<Option<String>, Error>) {
        match (result, &mut self.account) {
            (Ok(Some(name)), Some(account)) => account.name = name,
            (Ok(None), Some(_)) => {
                let saved = self.set_account(None);
                self.error = Some(match saved {
                    Ok(()) => "Bilibili 登录已过期，请重新登录".into(),
                    Err(e) => e,
                });
            }
            // 网络不通时先当作有效
            _ => {}
        }
        self.dirty = true;
    }

    // ---- 看视频和下载 ----

    fn is_watching(&self, serial: u64) -> bool {
        self.video.as_ref().is_some_and(|v| v.serial == serial)
    }

    fn open_video(&mut self, display: Vec<(String, String)>) -> Result<(), String> {
        if !self.settings.watch {
            return Err("视频观看功能已在设置中关闭".into());
        }
        self.has_mpv = videofm_video::available();
        if !self.has_mpv {
            return Err("看视频需要先安装 mpv".into());
        }
        if self.video.is_some() {
            return Ok(());
        }
        let track = self.track.clone().ok_or("当前没有播放内容")?;
        let start = match self.playback {
            Playback::Playing => self.now(),
            _ if self.entry.is_some() => self.position,
            _ => self.resume_at,
        };
        self.pause();
        self.playback = Playback::Paused;
        self.error = None;
        self.serial += 1;
        let serial = self.serial;
        let mut video = Watching::new(serial, start, display);
        if track.is_live() {
            let chat = Arc::downgrade(&video.start_chat(&self.settings.danmaku));
            let (backend, track) = (self.backend.clone(), track.clone());
            thread::spawn(move || {
                let rules = backend.live_rules(&track);
                if let Some(chat) = chat.upgrade() {
                    chat.set_rules(rules);
                }
                let alive = || chat.strong_count() > 0;
                backend.live_comments(&track, &alive, &mut |comment| {
                    if let Some(chat) = chat.upgrade() {
                        chat.push(comment);
                    }
                });
            });
        }
        self.video = Some(video);
        self.find_video(serial, track, true);
        Ok(())
    }

    fn find_video(&self, serial: u64, track: Track, comments: bool) {
        let (backend, outbox) = (self.backend.clone(), self.outbox.clone());
        thread::spawn(move || {
            let result = backend.video(&track);
            let video = result.as_ref().ok().cloned();
            if outbox.send(Message::Video(serial, result)).is_err() || !comments {
                return;
            }
            // 弹幕晚一点到没关系，不耽误出画面
            if let Some(video) = video.filter(|v| v.chat.is_some()) {
                let _ = outbox.send(Message::Comments(serial, backend.comments(&video)));
            }
        });
    }

    fn video_ready(&mut self, serial: u64, result: Result<Video, Error>) {
        let (Some(track), Some(watching)) = (&self.track, &mut self.video) else {
            return;
        };
        let video = match result {
            Ok(video) => video,
            Err(e) => return self.video_failed(e.0),
        };
        if video.duration > 0.0 {
            self.duration = video.duration;
        }
        let part = self.parts.get(track.part as usize);
        let title = track.full_title(part.map(String::as_str));
        let sound = (self.settings.volume, self.settings.muted);
        let outbox = self.outbox.clone();
        let opened = watching.open(&video, &title, sound, self.hidden, move |event| {
            let _ = outbox.send(Message::Window(serial, event));
        });
        if let Err(e) = opened {
            self.video_failed(format!("无法打开 mpv：{e}"));
        }
        self.dirty = true;
    }

    fn window_event(&mut self, event: videofm_video::Event) {
        use videofm_video::Event;
        self.dirty = true;
        match event {
            Event::Started => {
                if let Some(video) = &mut self.video {
                    video.state = protocol::Video::Playing;
                    video.show_comments(&self.settings.danmaku);
                }
                self.jumps += 1;
                self.failures = 0;
                self.note_played();
            }
            Event::Paused(paused) => {
                if let Some(video) = &mut self.video {
                    video.paused = paused;
                }
            }
            Event::Jumped => self.jumps += 1,
            Event::Closed { ended: true } if self.is_live() => {
                // 断流了就重新打开，已经下播的会在取地址时发现
                let again = self.video.as_mut().is_some_and(Watching::reopen);
                if let (true, Some(video), Some(track)) = (again, &self.video, &self.track) {
                    self.find_video(video.serial, track.clone(), false);
                } else if let Err(e) = self.resume() {
                    self.error = Some(e);
                }
            }
            Event::Closed { ended: true } => {
                self.video = None;
                self.advance(true);
            }
            Event::Closed { ended: false } => {
                if let Err(e) = self.resume() {
                    self.error = Some(e);
                }
            }
            Event::Sound { volume, muted } => {
                let mut settings = self.settings.clone();
                (settings.volume, settings.muted) = (volume, muted);
                if settings != self.settings {
                    if let Err(e) = self.store.save_settings(&settings) {
                        eprintln!("设置保存失败：{e}");
                    }
                    self.settings = settings;
                    self.player.set_volume(volume);
                    self.player.set_mute(muted);
                }
            }
            Event::Failed(reason) => {
                // 地址可能刚好失效，重新取一次
                if let (Some(video), Some(track)) = (&mut self.video, &self.track)
                    && video.retry()
                {
                    let (serial, track) = (video.serial, track.clone());
                    self.find_video(serial, track, false);
                } else {
                    self.video_failed(reason);
                }
            }
        }
    }

    /// 视频放不了就接着听。
    fn video_failed(&mut self, reason: String) {
        let paused = self.video.as_ref().is_some_and(|v| v.paused);
        let _ = self.resume();
        if paused {
            self.pause();
        }
        self.error = Some(reason);
        self.dirty = true;
    }

    fn start_download(&mut self, track: Track, path: PathBuf) -> Result<(), String> {
        if track.is_live() {
            return Err("直播不能下载".into());
        }
        let folder = path.parent().filter(|_| path.is_absolute());
        let folder = folder.ok_or("保存位置应为完整路径")?;
        let id = episode(&track);
        let mut running = self.downloads.iter().filter(|j| j.running());
        if running.any(|j| j.info.path == path || (&j.info.track, j.info.part) == (&id.0, id.1)) {
            return Err("该视频正在下载".into());
        }
        std::fs::create_dir_all(folder).map_err(|e| format!("无法创建目录：{e}"))?;
        while self.downloads.len() >= MAX_DOWNLOADS
            && let Some(old) = self.downloads.iter().position(|j| !j.running())
        {
            self.downloads.remove(old);
        }
        self.serial += 1;
        let serial = self.serial;
        let info = Download {
            track: id.0,
            part: id.1,
            path: path.clone(),
            state: DownloadState::Running(0.0),
        };
        let (job, control) = Job::new(info, serial);
        self.downloads.push(job);
        let (backend, outbox) = (self.backend.clone(), self.outbox.clone());
        thread::spawn(move || {
            let progress = |done: f32| {
                if control.advanced(done) {
                    let state = DownloadState::Running(done);
                    let _ = outbox.send(Message::Download(serial, state));
                }
                !control.cancelled()
            };
            let state = match backend.download(&track, &path, &progress) {
                Ok(()) => DownloadState::Done,
                Err(e) => DownloadState::Failed(e.0),
            };
            let _ = outbox.send(Message::Download(serial, state));
        });
        Ok(())
    }

    fn download_state(&mut self, serial: u64, state: DownloadState) {
        let Some(at) = self.downloads.iter().position(|j| j.serial == serial) else {
            return;
        };
        self.downloads[at].info.state = state;
        if !self.downloads[at].running() && self.downloads[at].cancelled() {
            self.downloads.remove(at);
        }
        self.dirty = true;
    }

    /// 退出前停掉下载，删掉没下载完的文件。
    fn stop_downloads(&mut self) {
        self.downloads.iter().for_each(Job::cancel);
        let end = Instant::now() + Duration::from_secs(2);
        while self.downloads.iter().any(Job::running) {
            let left = end.saturating_duration_since(Instant::now());
            match self.inbox.recv_timeout(left) {
                Ok(Message::Download(serial, state)) => self.download_state(serial, state),
                Ok(_) => {}
                Err(_) => return,
            }
        }
    }

    // ---- 收藏和设置 ----

    fn toggle_favorite(&mut self) -> Result<(), String> {
        let track = self.track.clone().ok_or("当前没有播放歌曲")?;
        let group = match &self.mode {
            Mode::Fm { query } | Mode::Results { query } => query.clone(),
            Mode::Favorites { group } => group.clone().unwrap_or_else(|| "默认收藏".into()),
        };
        self.change_favorites(|favorites| {
            let before = favorites.len();
            favorites.retain(|f| !f.track.same(&track));
            if favorites.len() == before {
                favorites.insert(0, Favorite { group, track });
            }
        })
    }

    fn rename_group(&mut self, from: &str, to: &str) -> Result<(), String> {
        if to.is_empty() {
            return Err("分组名称不能为空".into());
        }
        if !self.favorites.iter().any(|f| f.group == from) {
            return Err("未找到该分组".into());
        }
        self.change_favorites(|favorites| {
            for favorite in favorites.iter_mut().filter(|f| f.group == from) {
                favorite.group = to.to_owned();
            }
        })?;
        if let Mode::Favorites { group: Some(group) } = &mut self.mode
            && group == from
        {
            *group = to.to_owned();
        }
        Ok(())
    }

    fn save_searches(&mut self, searches: Vec<String>) -> Result<(), String> {
        (self.store.save_searches(&searches)).map_err(|e| format!("搜索历史保存失败：{e}"))?;
        self.searches = searches;
        Ok(())
    }

    /// 存盘成功才算改成功。
    fn change_favorites(&mut self, change: impl FnOnce(&mut Vec<Favorite>)) -> Result<(), String> {
        let mut favorites = self.favorites.clone();
        change(&mut favorites);
        // 同组的排在一起，播放顺序就和列表上看到的一样
        let mut groups: Vec<String> = Vec::new();
        for favorite in &favorites {
            if !groups.contains(&favorite.group) {
                groups.push(favorite.group.clone());
            }
        }
        favorites.sort_by_key(|f| groups.iter().position(|g| *g == f.group));
        if favorites != self.favorites {
            self.store
                .save_favorites(&favorites)
                .map_err(|e| format!("收藏保存失败：{e}"))?;
            self.favorites = favorites;
        }
        Ok(())
    }

    fn set_settings(&mut self, mut settings: Settings) -> Result<(), String> {
        if settings.sources().is_empty() {
            return Err("请至少保留一个音源".into());
        }
        settings.volume = settings.volume.min(100);
        if settings == self.settings {
            return Ok(());
        }
        self.store
            .save_settings(&settings)
            .map_err(|e| format!("设置保存失败：{e}"))?;
        let danmaku = self.settings.danmaku != settings.danmaku;
        let sound = (settings.volume, settings.muted);
        if sound != (self.settings.volume, self.settings.muted)
            && let Some(video) = &self.video
        {
            video.set_sound(sound);
        }
        let shuffle = self.settings.queue_shuffle != settings.queue_shuffle;
        self.settings = settings;
        if shuffle {
            self.drawn = None;
            if self.playback == Playback::Playing {
                self.prepare_next();
            }
        }
        if danmaku && let Some(video) = &mut self.video {
            video.show_comments(&self.settings.danmaku);
        }
        let sources = self.enabled_sources();
        self.pool.retain(|t| sources.contains(&t.source));
        self.upcoming = self.upcoming.take().filter(|t| sources.contains(&t.source));
        self.player.set_volume(self.settings.volume);
        self.player.set_mute(self.settings.muted);
        Ok(())
    }

    fn describe(&mut self, track: Track, reply: Sender<Response>) {
        let id = TrackId::from(&track);
        if let Some(details) = self.details.get(&id) {
            let _ = reply.send(Response::Details(details.clone()));
            return;
        }
        self.asked.push((id, reply));
        self.resolve(&track);
    }

    // ---- 推送 ----

    /// 当前视频是收藏里的合集放到的，返回合集和位置。
    fn shelf_place(&self) -> Option<(String, usize)> {
        let Shelf { id, at, .. } = self.shelf.clone()?;
        let track = self.track.as_ref()?;
        let current = (self.albums.videos(&id).get(at)).is_some_and(|t| t.same(track));
        (current && matches!(self.mode, Mode::Favorites { .. })).then_some((id, at))
    }

    fn place(&self) -> Option<Place> {
        let (entry, at) = match self.running_index() {
            Some(index) => {
                let entry = &self.queue[index];
                let place = entry.collection.as_ref()?;
                // 已经从合集里删掉的视频，没有第几个可说
                let at = self.video_index(&entry.id, &place.video)?;
                (entry, at)
            }
            None => {
                let (id, at) = self.shelf_place()?;
                let mut favorites = self.favorites.iter().map(|f| &f.track);
                (favorites.find(|t| t.id == id)?, at)
            }
        };
        Some(Place {
            id: entry.into(),
            number: at as u32 + 1,
            count: entry.collection.as_ref()?.count,
            title: entry.title.clone(),
        })
    }

    fn status(&mut self) -> Status {
        let position = self.now();
        Status {
            playback: self.playback,
            mode: self.mode.clone(),
            favorite: self
                .track
                .as_ref()
                .is_some_and(|t| self.favorites.iter().any(|f| f.track.same(t))),
            track: self.track.clone(),
            part: self.track.as_ref().and_then(|t| {
                Some(Part {
                    number: t.part + 1,
                    count: self.parts.len() as u32,
                    title: self.parts.get(t.part as usize)?.clone(),
                })
            }),
            collection: self.place(),
            gathering: self.gathering > 0,
            position,
            duration: self.duration,
            favorites: self.favorites.clone(),
            queue: self.queue.clone(),
            searches: self.searches.clone(),
            played: self.played.clone(),
            disliked: self.disliked.clone(),
            accounts: {
                let bilibili = self.account.as_ref().map(|a| (Source::Bilibili, &a.name));
                let youtube = self.browser.as_ref().map(|b| (Source::Youtube, b));
                (bilibili.into_iter().chain(youtube))
                    .map(|(source, name)| Account {
                        source,
                        name: name.clone(),
                    })
                    .collect()
            },
            video: self.video.as_ref().map(|v| v.state),
            has_mpv: self.has_mpv,
            downloads: self.downloads.iter().map(|j| j.info.clone()).collect(),
            browsers: self.backend.browsers(),
            login: self.login.as_ref().map(|(login, _)| login.clone()),
            settings: self.settings.clone(),
            timer: self.timer.map(|(end, total)| {
                let left = end.saturating_duration_since(Instant::now());
                (left.as_secs_f64().ceil() as u32, total)
            }),
            error: self.error.clone(),
        }
    }

    fn push_status(&mut self) {
        if self.watchers.is_empty() {
            return;
        }
        let status = Box::new(self.status());
        self.watchers
            .retain(|w| w.sender.send(Push::Status(status.clone())).is_ok());
    }

    /// 频谱只在有人看、而且正在播放时计算。
    fn update_spectrum(&mut self) {
        self.spectrum_on =
            self.playback == Playback::Playing && self.watchers.iter().any(|w| w.spectrum);
    }

    fn push_frame(&mut self) {
        let frame = Push::Frame {
            position: self.now(),
            levels: self.player.spectrum().to_vec(),
        };
        self.watchers
            .retain(|w| !w.spectrum || w.sender.send(frame.clone()).is_ok());
    }
}
