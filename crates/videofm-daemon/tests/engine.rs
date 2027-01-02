//! 用假的音源和真实的播放器测试引擎，声音输出到空设备。

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::Receiver;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use videofm_core::protocol::{
    DownloadState, LoginPhase, Mode, Playback, Push, Request, Response, Status, TrackId, Video,
};
use videofm_core::{Collection, EndBehavior, FavMode, Settings, Sort, Source, Track};
use videofm_daemon::{Backend, Engine, Handle, Now, Store};
use videofm_player::Output;
use videofm_source::{
    Album, Comment, Comments, Error, OFFLINE, Poll, Progress, Rules, Stream, Ticket, Video as Movie,
};

/// 关键词就是剧本：`短` 每首半秒，`坏` 全部放不了，`空` 搜不到，`断网` 搜索出错。
/// 含有 `组` 的，第一页的六个视频是一个合集。
#[derive(Default)]
struct Fake {
    searches: AtomicU32,
    music: AtomicBool,
    offline: AtomicBool,
    /// 正在接收几个直播间的弹幕。
    chatting: AtomicU32,
    sort: Mutex<Sort>,
    videos: AtomicU32,
    polls: AtomicU32,
    comments: AtomicU32,
    /// 查询了几次合集。
    albums: AtomicU32,
    /// 合集开头新增了几个视频。
    newer: AtomicU32,
    /// 合集里原来的第几个视频被删了，1 是第二个。0 为没有删。
    gone: AtomicU32,
    /// 合集原来的前几个都删了。
    cut: AtomicU32,
    /// 查询合集要等很久。
    slow: AtomicBool,
    login: Mutex<Option<String>>,
    browser: Mutex<Option<String>>,
}

impl Backend for Fake {
    fn search(
        &self,
        source: Source,
        query: &str,
        page: u32,
        music: bool,
        sort: Sort,
    ) -> Result<Vec<Track>, Error> {
        self.searches.fetch_add(1, Ordering::Relaxed);
        self.music.store(music, Ordering::Relaxed);
        *self.sort.lock().unwrap() = sort;
        match query {
            "断网" => return Err(Error("连不上".into())),
            "空" => return Ok(Vec::new()),
            _ => {}
        }
        let track = |i| Track {
            id: format!("{query}-{page}-{i}"),
            source,
            title: format!("{query} {i}"),
            artist: "测试".into(),
            duration: if source.is_live() { 0 } else { 1 },
            part: 0,
            online: None,
            collection: None,
            url: String::new(),
            cover_url: format!("{query}-{i}.jpg"),
        };
        Ok((0..6).map(track).collect())
    }

    fn album(&self, track: &Track) -> Result<Option<Album>, Error> {
        self.albums.fetch_add(1, Ordering::Relaxed);
        if self.slow.load(Ordering::Relaxed) {
            thread::sleep(Duration::from_millis(500));
        }
        if self.offline.load(Ordering::Relaxed) {
            return Err(Error("连不上".into()));
        }
        let (query, _) = track.id.split_once('-').unwrap();
        if !query.contains('组') {
            return Ok(None);
        }
        let mut videos = self.search(track.source, query, 1, true, Sort::Newest)?;
        for i in 0..self.newer.load(Ordering::Relaxed) {
            let id = format!("{query}-新-{i}");
            videos.insert(
                0,
                Track {
                    id,
                    ..videos[0].clone()
                },
            );
        }
        let (cut, gone) = (&self.cut, &self.gone);
        let cut = cut.load(Ordering::Relaxed);
        videos.retain(|t| (0..cut).all(|i| t.id != format!("{query}-1-{i}")));
        let gone = gone.load(Ordering::Relaxed);
        videos.retain(|t| gone == 0 || t.id != format!("{query}-1-{gone}"));
        let at = videos.iter().position(|t| t.same(track));
        let Some(at) = at else { return Ok(None) };
        let entry = Track {
            id: season(query),
            title: format!("合集{query}"),
            collection: Some(Collection {
                count: videos.len() as u32,
                at: at as u32,
                video: track.id.clone(),
                ..Collection::default()
            }),
            ..track.clone()
        };
        Ok(Some(Album { entry, videos }))
    }

    fn set_login(&self, cookie: Option<String>) {
        *self.login.lock().unwrap() = cookie;
    }

    fn login_start(&self) -> Result<Ticket, Error> {
        Ok(Ticket::new("https://qr".into(), "key".into()))
    }

    fn login_poll(&self, _: &Ticket) -> Result<Poll, Error> {
        Ok(match self.polls.fetch_add(1, Ordering::Relaxed) {
            0 => Poll::Scanned,
            _ => Poll::Done("SESSDATA=good".into()),
        })
    }

    fn account(&self, cookie: &str) -> Result<Option<String>, Error> {
        Ok((cookie == "SESSDATA=good").then(|| "小明".into()))
    }

    fn set_browser(&self, browser: Option<String>) {
        *self.browser.lock().unwrap() = browser;
    }

    fn browsers(&self) -> Vec<String> {
        vec!["Firefox".into(), "Chrome".into()]
    }

    fn browser_logged_in(&self, browser: &str) -> Result<bool, Error> {
        Ok(browser == "Firefox")
    }

    fn video(&self, track: &Track) -> Result<Movie, Error> {
        let tries = self.videos.fetch_add(1, Ordering::Relaxed);
        if track.title.contains('盲') {
            return Err(Error("没有画面".into()));
        }
        let name = match track.title.contains('短') {
            true => "short",
            // 第一次给的地址放不了
            false if track.title.contains('挫') && tries == 0 => "missing",
            false => "long",
        };
        Ok(Movie {
            url: format!(
                "{}/../videofm-player/tests/media/{name}.m4a",
                env!("CARGO_MANIFEST_DIR")
            ),
            chat: Some((1, 1)),
            ..Movie::default()
        })
    }

    fn comments(&self, _: &Movie) -> Comments {
        self.comments.fetch_add(1, Ordering::Relaxed);
        Comments::default()
    }

    fn live_rules(&self, _: &Track) -> Rules {
        Rules::default()
    }

    fn live_comments(&self, _: &Track, alive: &dyn Fn() -> bool, _: &mut dyn FnMut(Comment)) {
        self.chatting.fetch_add(1, Ordering::Relaxed);
        while alive() {
            std::thread::sleep(Duration::from_millis(10));
        }
        self.chatting.fetch_sub(1, Ordering::Relaxed);
    }

    fn download(&self, track: &Track, path: &Path, progress: Progress<'_>) -> Result<(), Error> {
        if track.title.contains('坏') {
            return Err(Error("下载失败".into()));
        }
        let steps = if track.title.contains('长') { 1000 } else { 5 };
        for i in 0..steps {
            if !progress(i as f32 / steps as f32) {
                return Err(Error("已取消".into()));
            }
            thread::sleep(Duration::from_millis(10));
        }
        std::fs::write(path, "视频").map_err(|e| Error(e.to_string()))
    }

    fn resolve(&self, track: &Track) -> Result<Stream, Error> {
        if track.is_live() {
            if self.offline.load(Ordering::Relaxed) {
                return Err(Error(OFFLINE.into()));
            }
            let media = concat!(env!("CARGO_MANIFEST_DIR"), "/../videofm-player/tests/media");
            return Ok(Stream {
                // 第二个地址不存在，重连时会失败
                urls: vec![format!("{media}/live.flv"), format!("{media}/none.flv")],
                headers: Vec::new(),
                quality: "测试音质".into(),
                views: None,
                published: None,
                description: String::new(),
                parts: Vec::new(),
                title: Some("新标题".into()),
                collection: None,
            });
        }
        let name = match track.title.starts_with('短') {
            true => "short",
            false => "long",
        };
        if track.title.starts_with('坏') {
            return Err(Error("视频不见了".into()));
        }
        Ok(Stream {
            urls: vec![format!(
                "{}/../videofm-player/tests/media/{name}.m4a",
                env!("CARGO_MANIFEST_DIR")
            )],
            headers: Vec::new(),
            quality: "测试音质".into(),
            views: Some(7),
            published: None,
            description: "简介".into(),
            parts: match track.title.contains('集') {
                true => vec!["上".into(), "中".into(), "下".into()],
                false => Vec::new(),
            },
            title: None,
            collection: (track.id.split_once('-'))
                .filter(|(query, _)| query.contains('组'))
                .map(|(query, _)| season(query))
                .or_else(|| {
                    // 混在别的结果里的，属于“长组”这个合集
                    let odd = track.id.ends_with(['1', '3', '5']);
                    (odd && track.id.contains('混')).then(|| season("长组"))
                }),
        })
    }
}

fn season(query: &str) -> String {
    format!("season/{}", query.bytes().map(u32::from).sum::<u32>())
}

struct Rig {
    handle: Handle,
    dir: PathBuf,
    engine: Option<thread::JoinHandle<()>>,
    backend: Arc<Fake>,
}

impl Rig {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("videofm-test-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        Self::open(dir)
    }

    fn open(dir: PathBuf) -> Self {
        let backend = Arc::new(Fake::default());
        let store = Store::new(&dir, &dir);
        let (engine, handle) = Engine::new(backend.clone(), store, Output::Null).unwrap();
        Self {
            handle,
            dir,
            engine: Some(thread::spawn(|| engine.run())),
            backend,
        }
    }

    fn ask(&self, request: Request) -> Status {
        match self.handle.request(request) {
            Response::Ok(status) => *status,
            other => panic!("{other:?}"),
        }
    }

    fn fm(&self, query: &str) {
        self.ask(Request::Fm {
            query: query.into(),
        });
    }

    fn until(&self, what: &str, ok: impl Fn(&Status) -> bool) -> Status {
        let end = Instant::now() + Duration::from_secs(6);
        loop {
            let status = self.ask(Request::Status);
            if ok(&status) {
                return status;
            }
            assert!(Instant::now() < end, "没有等到：{what}\n{status:#?}");
            thread::sleep(Duration::from_millis(15));
        }
    }

    fn playing(&self) -> Track {
        self.until("播放", |s| s.playback == Playback::Playing)
            .track
            .unwrap()
    }

    fn close(&mut self) {
        if let Some(engine) = self.engine.take() {
            self.handle.request(Request::Shutdown);
            engine.join().unwrap();
        }
    }
}

impl Drop for Rig {
    fn drop(&mut self) {
        if !thread::panicking() {
            self.close();
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }
}

#[test]
fn fm_plays_and_goes_on_by_itself() {
    let rig = Rig::new("auto");
    rig.fm("短");
    let first = rig.playing();
    rig.until("自动下一首", |s| {
        s.track.as_ref().is_some_and(|t| !t.same(&first))
    });
}

#[test]
fn next_and_previous() {
    let rig = Rig::new("skip");
    rig.fm("长");
    let first = rig.playing();
    rig.ask(Request::Next);
    let second = rig.playing();
    assert!(!first.same(&second));
    rig.ask(Request::Prev);
    assert!(rig.playing().same(&first));
}

#[test]
fn pausing_and_seeking() {
    let rig = Rig::new("pause");
    rig.fm("长");
    rig.playing();
    rig.ask(Request::Pause);
    let at = rig.ask(Request::Seek { seconds: 30.0 }).position;
    assert_eq!(at, 30.0);
    thread::sleep(Duration::from_millis(200));
    assert_eq!(rig.ask(Request::Status).position, 30.0);
    rig.ask(Request::Toggle);
    rig.until("继续走", |s| s.position > 30.1);
}

#[test]
fn pausing_while_loading_stays_paused() {
    let rig = Rig::new("early");
    rig.fm("长");
    rig.ask(Request::Pause);
    thread::sleep(Duration::from_millis(500));
    assert_eq!(rig.ask(Request::Status).playback, Playback::Paused);
    rig.ask(Request::Play);
    rig.playing();
}

#[test]
fn can_stop_after_each_track() {
    let rig = Rig::new("end");
    let mut settings = rig.ask(Request::Status).settings;
    settings.end_behavior = EndBehavior::Pause;
    rig.ask(Request::SetSettings { settings });
    rig.fm("短");
    let track = rig.playing();
    let status = rig.until("停住", |s| s.playback == Playback::Paused);
    assert!(status.track.unwrap().same(&track));
    rig.ask(Request::Play);
    assert!(rig.playing().same(&track));
}

#[test]
fn gives_up_after_repeated_failures() {
    let rig = Rig::new("bad");
    rig.fm("坏");
    let status = rig.until("停下", |s| s.playback == Playback::Stopped);
    assert_eq!(status.error.as_deref(), Some("视频不见了"));
}

#[test]
fn explains_an_empty_or_failed_search() {
    let rig = Rig::new("none");
    for (query, error) in [("空", "未找到相关内容"), ("断网", "连不上")] {
        rig.fm(query);
        let status = rig.until("停下", |s| s.playback == Playback::Stopped);
        assert_eq!(status.error.as_deref(), Some(error));
    }
}

#[test]
fn favorites_are_grouped_played_and_kept() {
    let mut rig = Rig::new("favs");
    for query in ["长甲", "长乙"] {
        rig.fm(query);
        rig.playing();
        rig.ask(Request::ToggleFavorite);
        rig.ask(Request::Next);
        rig.playing();
        rig.ask(Request::ToggleFavorite);
    }
    let all = rig.ask(Request::Status).favorites;
    let groups: Vec<_> = all.iter().map(|f| f.group.as_str()).collect();
    assert_eq!(groups, ["长乙", "长乙", "长甲", "长甲"]);

    rig.ask(Request::RenameGroup {
        from: "长甲".into(),
        to: "新名".into(),
    });
    rig.ask(Request::PlayFavorites {
        group: Some("新名".into()),
        track: None,
        video: None,
    });
    assert!(rig.playing().same(&all[2].track));
    rig.ask(Request::Next);
    assert!(rig.playing().same(&all[3].track));
    rig.ask(Request::Next);
    assert!(rig.playing().same(&all[2].track), "分组内循环");

    let mut settings = rig.ask(Request::Status).settings;
    settings.fav_mode = FavMode::Sequential;
    rig.ask(Request::SetSettings { settings });
    rig.ask(Request::Next);
    rig.playing();
    assert_eq!(
        rig.ask(Request::Next).playback,
        Playback::Paused,
        "顺序放完停住"
    );

    rig.ask(Request::RemoveFavorites {
        tracks: vec![TrackId::from(&all[0].track)],
    });
    rig.close();
    let again = Rig::open(rig.dir.clone());
    let status = again.ask(Request::Status);
    assert_eq!(status.favorites.len(), 3);
    assert_eq!(status.favorites[1].group, "新名");
    assert_eq!(status.settings.fav_mode, FavMode::Sequential);
}

#[test]
fn a_broken_file_is_set_aside() {
    let dir = std::env::temp_dir().join(format!("videofm-test-broken-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("favorites.json"), "{坏的").unwrap();
    let rig = Rig::open(dir.clone());
    assert!(rig.ask(Request::Status).favorites.is_empty());
    assert_eq!(
        std::fs::read_to_string(dir.join("favorites.broken.json")).unwrap(),
        "{坏的"
    );
}

#[test]
fn rejects_bad_requests() {
    let rig = Rig::new("reject");
    let mut settings = rig.ask(Request::Status).settings;
    (settings.bilibili, settings.youtube, settings.bili_live) = (false, false, false);
    for request in [
        Request::SetSettings { settings },
        Request::ToggleFavorite,
        Request::Timer { minutes: 361 },
        Request::PlayFavorites {
            group: None,
            track: None,
            video: None,
        },
        Request::RenameGroup {
            from: "无".into(),
            to: "有".into(),
        },
    ] {
        assert!(matches!(rig.handle.request(request), Response::Error(_)));
    }
}

#[test]
fn watchers_get_status_and_spectrum() {
    let rig = Rig::new("watch");
    let pushes = rig.handle.watch(true);
    rig.fm("长");
    let end = Instant::now() + Duration::from_secs(5);
    let mut heard = false;
    while !heard && Instant::now() < end {
        if let Ok(Push::Frame { levels, .. }) = pushes.recv_timeout(Duration::from_secs(2)) {
            heard = levels.iter().any(|l| *l > 0.3);
        }
    }
    assert!(heard);
}

#[test]
fn rapid_requests_end_on_the_last_one() {
    let rig = Rig::new("rapid");
    for i in 0..15 {
        rig.fm(&format!("长{i}"));
        rig.ask(Request::Next);
    }
    let track = rig.playing();
    assert!(track.title.starts_with("长14 "));
    assert_eq!(
        rig.ask(Request::Status).mode,
        Mode::Fm {
            query: "长14".into()
        }
    );
    assert!(rig.backend.searches.load(Ordering::Relaxed) >= 30);
}

#[test]
fn details_are_available() {
    let rig = Rig::new("details");
    rig.fm("长");
    let track = rig.playing();
    match rig.handle.request(Request::Describe { track }) {
        Response::Details(d) => assert_eq!(
            (d.quality.as_str(), d.description.as_str()),
            ("测试音质", "简介")
        ),
        other => panic!("{other:?}"),
    }
}

#[test]
fn disliked_tracks_never_come_back() {
    let mut rig = Rig::new("dislike");
    rig.fm("长");
    let hated = rig.playing();
    let bad = TrackId::from(&hated);
    rig.ask(Request::SetDisliked {
        track: hated.clone(),
        on: true,
    });
    let next = rig.until("换歌", |s| {
        s.playback == Playback::Playing && s.track.as_ref().is_some_and(|t| bad != t.into())
    });
    assert_eq!(next.disliked, std::slice::from_ref(&hated));
    // 重启后再搜同样的词，把两个网站的第一页都放一遍
    rig.close();
    let rig = Rig::open(rig.dir.clone());
    rig.fm("长");
    for _ in 0..11 {
        assert_ne!(TrackId::from(&rig.playing()), bad);
        rig.ask(Request::Next);
    }
    let status = rig.ask(Request::SetDisliked {
        track: hated,
        on: false,
    });
    assert!(status.disliked.is_empty());
}

#[test]
fn disliking_a_favorite_removes_it() {
    let rig = Rig::new("dislike-fav");
    rig.fm("长");
    let track = rig.playing();
    rig.ask(Request::ToggleFavorite);
    rig.ask(Request::PlayFavorites {
        group: None,
        track: None,
        video: None,
    });
    rig.playing();
    let status = rig.ask(Request::SetDisliked { track, on: true });
    assert!(status.favorites.is_empty());
    assert_eq!(status.playback, Playback::Paused, "没有别的收藏了");
}

#[test]
fn history_is_in_order_and_kept() {
    let mut rig = Rig::new("history");
    rig.fm("长");
    let first = rig.playing();
    rig.ask(Request::Next);
    let second = rig.playing();
    let ids = |s: &Status| s.played.iter().map(TrackId::from).collect::<Vec<_>>();
    let (a, b) = (TrackId::from(&first), TrackId::from(&second));
    rig.until("记录", |s| ids(s) == [a.clone(), b.clone()]);
    rig.close();
    let rig = Rig::open(rig.dir.clone());
    rig.ask(Request::PlayHistory { track: a.clone() });
    assert!(rig.playing().same(&first));
    rig.until("重新排序", |s| ids(s) == [b.clone(), a.clone()]);
    let status = rig.ask(Request::RemoveHistory { track: b.clone() });
    assert_eq!(ids(&status), std::slice::from_ref(&a));
    assert!(rig.ask(Request::ClearHistory).played.is_empty());
    assert!(matches!(
        rig.handle.request(Request::PlayHistory { track: a }),
        Response::Error(_)
    ));
}

#[test]
fn logs_in_by_scanning() {
    let mut rig = Rig::new("login");
    rig.ask(Request::Login {
        source: Source::Bilibili,
        browser: None,
    });
    let phase = |s: &Status| s.login.as_ref().map(|l| l.phase.clone());
    let status = rig.until("二维码", |s| phase(s) == Some(LoginPhase::Waiting));
    assert_eq!(status.login.unwrap().url, "https://qr");
    rig.until("扫码", |s| phase(s) == Some(LoginPhase::Scanned));
    let status = rig.until("登录", |s| phase(s) == Some(LoginPhase::Done));
    assert_eq!(status.account(Source::Bilibili), Some("小明"));
    assert!(!serde_json::to_string(&status).unwrap().contains("SESSDATA"));
    assert_eq!(rig.ask(Request::CancelLogin).login, None);
    rig.close();

    let file = rig.dir.join("bilibili.json");
    let mode = std::os::unix::fs::PermissionsExt::mode(&file.metadata().unwrap().permissions());
    assert_eq!(mode & 0o777, 0o600);
    let again = Rig::open(rig.dir.clone());
    assert!(again.ask(Request::Status).accounts.len() == 1);
    assert!(again.backend.login.lock().unwrap().is_some());
    let source = Source::Bilibili;
    assert!(again.ask(Request::Logout { source }).accounts.is_empty());
    assert!(again.backend.login.lock().unwrap().is_none());
    assert!(!file.exists());
}

#[test]
fn notices_an_expired_login() {
    let dir = std::env::temp_dir().join(format!("videofm-test-expired-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("bilibili.json"),
        r#"{"name":"小明","cookie":"SESSDATA=old"}"#,
    )
    .unwrap();
    let rig = Rig::open(dir);
    let status = rig.until("过期", |s| s.accounts.is_empty());
    assert!(status.error.unwrap().contains("过期"));
}

#[test]
fn uses_the_login_of_a_browser() {
    let mut rig = Rig::new("browser");
    let source = Source::Youtube;
    let login = |rig: &Rig, browser: &str| {
        rig.ask(Request::Login {
            source,
            browser: Some(browser.into()),
        });
    };
    let phase = |s: &Status| s.login.as_ref().map(|l| l.phase.clone());
    login(&rig, "Chrome");
    rig.until(
        "失败",
        |s| matches!(phase(s), Some(LoginPhase::Failed(e)) if e.contains("Chrome")),
    );
    assert!(rig.ask(Request::Status).accounts.is_empty());
    login(&rig, "Firefox");
    let status = rig.until("登录", |s| phase(s) == Some(LoginPhase::Done));
    assert_eq!(status.account(source), Some("Firefox"));
    rig.close();

    let again = Rig::open(rig.dir.clone());
    assert_eq!(again.ask(Request::Status).account(source), Some("Firefox"));
    assert!(again.backend.browser.lock().unwrap().is_some());
    assert!(again.ask(Request::Logout { source }).accounts.is_empty());
    assert!(again.backend.browser.lock().unwrap().is_none());
    let bare = Request::Login {
        source,
        browser: None,
    };
    assert!(matches!(again.handle.request(bare), Response::Error(_)));
}

fn results(rig: &Rig, query: &str) -> Vec<Track> {
    let request = Request::Search {
        query: query.into(),
        source: Source::Bilibili,
        page: 1,
        sort: None,
    };
    match rig.handle.request(request) {
        Response::Results(list) => list,
        other => panic!("{other:?}"),
    }
}

#[test]
fn results_play_in_order() {
    let rig = Rig::new("results");
    rig.fm("长");
    let before = rig.playing();
    let tracks = results(&rig, "长曲");
    assert_eq!(tracks.len(), 6);
    let status = rig.ask(Request::Status);
    assert!(status.track.unwrap().same(&before), "搜索不影响正在播放的");
    assert_eq!(status.searches[0], "长曲");

    rig.ask(Request::SetDisliked {
        track: tracks[3].clone(),
        on: true,
    });
    rig.ask(Request::PlayResults {
        query: "长曲".into(),
        tracks: tracks.clone(),
        index: 2,
    });
    let at = |i: usize| {
        let want = &tracks[i];
        rig.until("播放", |s| {
            s.playback == Playback::Playing && s.track.as_ref().is_some_and(|t| t.same(want))
        });
    };
    at(2);
    rig.ask(Request::Next);
    at(4);
    rig.ask(Request::Prev);
    at(2);
    rig.ask(Request::Next);
    rig.ask(Request::Next);
    at(5);
    let end = rig.ask(Request::Next);
    assert_eq!(end.playback, Playback::Paused, "放完就停");
    assert_eq!(results(&rig, "长曲").len(), 5, "不感兴趣的不再列出");
}

#[test]
fn plays_every_part() {
    let rig = Rig::new("parts");
    let tracks = results(&rig, "短集");
    rig.ask(Request::PlayResults {
        query: "短集".into(),
        tracks: tracks.clone(),
        index: 0,
    });
    rig.until("自动放到第三集", |s| {
        s.part
            .as_ref()
            .is_some_and(|p| (p.number, p.count, p.title.as_str()) == (3, 3, "下"))
    });
    rig.until("接着放下一个视频", |s| {
        s.track.as_ref().is_some_and(|t| t.same(&tracks[1]))
    });

    let tracks = results(&rig, "长集");
    rig.ask(Request::PlayResults {
        query: "长集".into(),
        tracks,
        index: 0,
    });
    let part = |n: u32| {
        rig.until("集数", |s| {
            s.playback == Playback::Playing && s.part.as_ref().is_some_and(|p| p.number == n)
        })
    };
    part(1);
    rig.ask(Request::Next);
    let track = TrackId::from(&part(2).track.unwrap());
    // 换去听别的，再从历史回来，接着上次那一集
    rig.fm("长");
    rig.playing();
    rig.ask(Request::PlayHistory { track });
    part(2);
    rig.ask(Request::Next);
    part(3);
    // 随机 FM 不会困在一个视频里
    rig.fm("长集");
    let first = part(1).track.unwrap();
    rig.ask(Request::Next);
    assert!(!part(1).track.unwrap().same(&first));
}

#[test]
fn can_search_outside_the_music_section() {
    let rig = Rig::new("music");
    results(&rig, "长");
    assert!(
        rig.backend.music.load(Ordering::Relaxed),
        "默认只搜音乐分区"
    );
    let mut settings = rig.ask(Request::Status).settings;
    settings.music_only = false;
    rig.ask(Request::SetSettings { settings });
    results(&rig, "长");
    assert!(!rig.backend.music.load(Ordering::Relaxed));
}

fn watch(rig: &Rig) -> Status {
    rig.ask(Request::OpenVideo {
        display: Vec::new(),
    })
}

#[test]
fn watching_hands_over_and_back() {
    let rig = Rig::new("video");
    if !rig.ask(Request::Status).has_mpv {
        return;
    }
    rig.fm("长");
    let track = rig.playing();
    rig.ask(Request::Seek { seconds: 20.0 });
    let status = watch(&rig);
    assert_eq!(status.playback, Playback::Paused, "看的时候不出两份声音");
    assert_eq!(status.video, Some(Video::Opening));
    let status = rig.until("出画面", |s| s.video == Some(Video::Playing));
    assert!(
        (19.9..23.0).contains(&status.position),
        "{}",
        status.position
    );
    rig.until("位置前进", |s| s.position > 20.5);
    assert_eq!(rig.backend.comments.load(Ordering::Relaxed), 1);
    rig.ask(Request::Seek { seconds: 40.0 });
    rig.until("跳转", |s| (40.0..43.0).contains(&s.position));
    let status = rig.ask(Request::CloseVideo);
    assert_eq!((status.playback, status.video), (Playback::Playing, None));
    assert!(
        (40.0..44.0).contains(&status.position),
        "{}",
        status.position
    );
    assert!(status.track.unwrap().same(&track));
    // 换歌时关掉视频
    watch(&rig);
    assert_eq!(rig.ask(Request::Next).video, None);
    rig.playing();
}

#[test]
fn watching_to_the_end_goes_on() {
    let rig = Rig::new("video-end");
    if !rig.ask(Request::Status).has_mpv {
        return;
    }
    rig.fm("短");
    let first = rig.playing();
    watch(&rig);
    rig.until("放完接着听下一首", |s| {
        s.video.is_none() && !s.track.as_ref().unwrap().same(&first)
    });

    rig.fm("长盲");
    rig.playing();
    watch(&rig);
    let status = rig.until("放不了就接着听", |s| s.video.is_none());
    assert_eq!(status.error.as_deref(), Some("没有画面"));
    assert_eq!(status.playback, Playback::Playing);

    let mut settings = status.settings;
    settings.watch = false;
    rig.ask(Request::SetSettings { settings });
    let open = Request::OpenVideo {
        display: Vec::new(),
    };
    assert!(matches!(rig.handle.request(open), Response::Error(_)));
}

#[test]
fn downloads() {
    let mut rig = Rig::new("download");
    let get = |rig: &Rig, query: &str, name: &str| {
        let track = results(rig, query).remove(0);
        let path = rig.dir.join("新目录").join(name);
        let request = Request::Download {
            track: track.clone(),
            path: path.clone(),
        };
        (rig.ask(request.clone()), request, track, path)
    };
    let (status, _, track, path) = get(&rig, "短", "a.mp4");
    assert!(status.downloading(&track).is_some());
    rig.until("完成", |s| s.downloads[0].state == DownloadState::Done);
    assert!(path.exists());

    get(&rig, "坏", "b.mp4");
    rig.until("失败", |s| {
        s.downloads[1].state == DownloadState::Failed("下载失败".into())
    });

    let (_, again, track, _) = get(&rig, "长", "c.mp4");
    assert!(matches!(rig.handle.request(again), Response::Error(_)));
    rig.ask(Request::CancelDownload { track });
    rig.until("取消后不留记录", |s| s.downloads.len() == 2);

    let (_, _, _, path) = get(&rig, "长", "d.mp4");
    let begin = Instant::now();
    rig.close();
    assert!(begin.elapsed() < Duration::from_secs(1));
    assert!(!path.exists());
}

#[test]
fn queue_plays_next_then_goes_back() {
    let rig = Rig::new("queue");
    let (list, extra) = (results(&rig, "长曲"), results(&rig, "长书"));
    rig.ask(Request::PlayResults {
        query: "长曲".into(),
        tracks: list.clone(),
        index: 0,
    });
    rig.playing();
    let tracks = vec![extra[0].clone(), extra[1].clone(), extra[0].clone()];
    assert_eq!(rig.ask(Request::Enqueue { tracks }).queue.len(), 2);
    rig.ask(Request::Next);
    assert!(rig.playing().same(&extra[0]));
    rig.ask(Request::Prev);
    assert!(rig.playing().same(&list[0]), "上一首回到插播之前");
    rig.ask(Request::Next);
    assert!(rig.playing().same(&extra[1]));
    let track = Some(TrackId::from(&extra[2]));
    let tracks = vec![extra[2].clone()];
    rig.ask(Request::Enqueue { tracks });
    assert!(rig.ask(Request::Dequeue { track }).queue.is_empty());
    let tracks = vec![extra[4].clone(), extra[5].clone()];
    rig.ask(Request::Enqueue { tracks });
    let track = Some(TrackId::from(&extra[5]));
    let status = rig.ask(Request::PlayQueued { track, video: None });
    assert_eq!(status.queue, [extra[4].clone()]);
    assert!(rig.playing().same(&extra[5]));
    rig.ask(Request::PlayQueued {
        track: None,
        video: None,
    });
    assert!(rig.playing().same(&extra[4]));
    rig.ask(Request::Next);
    assert!(rig.playing().same(&list[1]), "接着原来的顺序");

    let group = "书".to_owned();
    let track = extra[3].clone();
    let status = rig.ask(Request::AddFavorite { track, group });
    assert_eq!(status.favorites[0].group, "书");
}

#[test]
fn queue_can_shuffle() {
    let rig = Rig::new("queue-shuffle");
    let (list, extra) = (results(&rig, "长曲"), results(&rig, "长书"));
    rig.ask(Request::PlayResults {
        query: "长曲".into(),
        tracks: list.clone(),
        index: 0,
    });
    rig.playing();
    let mut settings = rig.ask(Request::Status).settings;
    settings.queue_shuffle = true;
    rig.ask(Request::SetSettings { settings });
    let wanted = extra[..6].to_vec();
    let mut firsts = Vec::new();
    for _ in 0..12 {
        rig.ask(Request::Dequeue { track: None });
        let tracks = wanted.clone();
        let status = rig.ask(Request::Enqueue { tracks });
        assert_eq!(status.queue, wanted, "显示的顺序不变");
        rig.ask(Request::Next);
        firsts.push(rig.playing().id);
    }
    assert!(firsts.iter().any(|id| *id != firsts[0]), "{firsts:?}");
    let mut left = rig.ask(Request::Status).queue;
    while !left.is_empty() {
        rig.ask(Request::Next);
        let now = rig.playing();
        assert!(left.iter().any(|t| t.same(&now)), "每个只放一次");
        left.retain(|t| !t.same(&now));
        assert_eq!(rig.ask(Request::Status).queue, left);
    }
    rig.ask(Request::Next);
    assert!(rig.playing().same(&list[1]), "放完接着原来的顺序");
}

#[test]
fn queue_starts_when_nothing_is_playing() {
    let rig = Rig::new("queue-idle");
    let tracks = results(&rig, "长曲")[..1].to_vec();
    rig.ask(Request::Enqueue {
        tracks: tracks.clone(),
    });
    assert!(rig.playing().same(&tracks[0]));
}

#[test]
fn sorting_by_views() {
    let rig = Rig::new("sort");
    results(&rig, "长");
    assert_eq!(*rig.backend.sort.lock().unwrap(), Sort::Recommended);
    let mut settings = rig.ask(Request::Status).settings;
    settings.sort = Sort::Views;
    rig.ask(Request::SetSettings { settings });
    results(&rig, "长");
    assert_eq!(*rig.backend.sort.lock().unwrap(), Sort::Views);
}

#[test]
fn watching_retries_once() {
    let rig = Rig::new("video-retry");
    if !rig.ask(Request::Status).has_mpv {
        return;
    }
    rig.fm("长挫");
    rig.playing();
    watch(&rig);
    let status = rig.until("重试后出画面", |s| s.video == Some(Video::Playing));
    assert_eq!(status.error, None);
    let mut settings = status.settings;
    settings.volume = 30;
    rig.ask(Request::SetSettings { settings });
    thread::sleep(Duration::from_millis(300));
    assert_eq!(rig.ask(Request::Status).settings.volume, 30);
}

#[test]
fn restores_progress_and_queue() {
    let mut rig = Rig::new("session");
    rig.ask(Request::PlayResults {
        query: "长集".into(),
        tracks: results(&rig, "长集"),
        index: 1,
    });
    let track = rig.playing();
    rig.ask(Request::Enqueue {
        tracks: results(&rig, "长排队"),
    });
    rig.ask(Request::Seek { seconds: 30.0 });
    rig.close();

    let dir = rig.dir.clone();
    let rig = Rig::open(dir);
    let status = rig.ask(Request::Status);
    assert_eq!(status.playback, Playback::Paused);
    assert!(status.track.unwrap().same(&track));
    assert!(
        (30.0..32.0).contains(&status.position),
        "{}",
        status.position
    );
    assert_eq!(status.part.unwrap().count, 3);
    assert_eq!(status.queue.len(), 6);
    // 还没出声就暂停，也不能丢掉进度
    rig.ask(Request::Play);
    rig.ask(Request::Pause);
    rig.ask(Request::Play);
    let status = rig.until("接着放", |s| s.playback == Playback::Playing);
    assert!(
        (30.0..33.0).contains(&status.position),
        "{}",
        status.position
    );
    rig.ask(Request::Next);
    assert_eq!(rig.playing().part, 1);
}

#[test]
fn saves_soon_after_a_change() {
    let rig = Rig::new("crash");
    rig.ask(Request::Enqueue {
        tracks: results(&rig, "长"),
    });
    rig.playing();
    thread::sleep(Duration::from_millis(2300));
    let saved = std::fs::read_to_string(rig.dir.join("session.json")).unwrap();
    assert!(saved.contains("queue"));
}

#[test]
fn quitting_tells_the_windows() {
    let mut rig = Rig::new("quit");
    let (window, tray) = (rig.handle.watch(false), rig.handle.observe());
    rig.fm("长");
    let title = rig.playing().title;
    rig.ask(Request::Pause);
    let paused = |now: Now| now.track.as_ref().is_some_and(|t| t.title == title) && !now.playing();
    while !paused(tray.recv_timeout(Duration::from_secs(2)).unwrap()) {}
    rig.ask(Request::Quit);
    rig.engine.take().unwrap().join().unwrap();
    assert!(window.iter().any(|push| push == Push::Quit));
}

/// 一直收到符合条件的为止。
fn told(changes: &Receiver<Now>, what: &str, ok: impl Fn(&Now) -> bool) -> Now {
    loop {
        match changes.recv_timeout(Duration::from_secs(6)) {
            Ok(now) if ok(&now) => return now,
            Ok(_) => {}
            Err(e) => panic!("没有等到：{what}（{e}）"),
        }
    }
}

#[test]
fn observers_hear_only_about_changes() {
    let rig = Rig::new("observe");
    let (one, two) = (rig.handle.observe(), rig.handle.observe());
    assert_eq!(one.recv().unwrap().playback, Playback::Stopped);
    rig.fm("长");
    let track = rig.playing();
    let now = told(&one, "播放", |n| n.playback == Playback::Playing);
    assert!(now.track.unwrap().same(&track) && now.jumps > 0);
    told(&two, "每一方都收到", |n| {
        n.playback == Playback::Playing
    });
    // 有窗口看着也一样，位置自然前进不通知
    let _window = rig.handle.watch(true);
    thread::sleep(Duration::from_millis(1300));
    while let Ok(next) = one.try_recv() {
        assert_eq!(next.jumps, now.jumps);
    }
    let from = rig.handle.position();
    assert!(from > 1.0);
    thread::sleep(Duration::from_millis(300));
    assert!(rig.handle.position() > from && one.try_recv().is_err());

    rig.ask(Request::Seek { seconds: 30.0 });
    told(&one, "跳转", |n| n.jumps == now.jumps + 1);
    told(&one, "重新出声", |n| n.jumps == now.jumps + 2);
    assert!((30.0..31.0).contains(&rig.handle.position()));
}

#[test]
fn seeking_while_loading_is_kept() {
    let rig = Rig::new("seek-early");
    let mut tracks = results(&rig, "长");
    tracks.iter_mut().for_each(|t| t.duration = 60);
    for (index, wait) in [0, 1, 2, 4, 8, 16].into_iter().enumerate() {
        rig.ask(Request::PlayResults {
            query: "长".into(),
            tracks: tracks.clone(),
            index: index % tracks.len(),
        });
        thread::sleep(Duration::from_millis(wait));
        rig.ask(Request::Seek { seconds: 30.0 });
        let status = rig.until("播放", |s| s.playback == Playback::Playing);
        thread::sleep(Duration::from_millis(50));
        let at = rig.handle.position();
        assert!((29.9..33.0).contains(&at), "{wait} {at} {status:?}");
    }
}

#[test]
fn video_can_be_paused_without_closing() {
    let rig = Rig::new("video-pause");
    if !rig.ask(Request::Status).has_mpv {
        return;
    }
    rig.ask(Request::PauseVideo { on: true });
    rig.fm("长");
    rig.playing();
    let changes = rig.handle.observe();
    watch(&rig);
    rig.until("出画面", |s| s.video == Some(Video::Playing));
    told(&changes, "在放", |n| n.video == Some(true));
    rig.ask(Request::PauseVideo { on: true });
    let paused = told(&changes, "停住", |n| n.video == Some(false));
    rig.ask(Request::Seek { seconds: 40.0 });
    told(&changes, "跳到之后才通知", |n| {
        n.jumps > paused.jumps
    });
    assert!((39.0..41.0).contains(&rig.handle.position()));
    rig.ask(Request::PauseVideo { on: false });
    told(&changes, "继续", |n| n.video == Some(true));
    assert_eq!(rig.ask(Request::Status).video, Some(Video::Playing));

    // 窗口还没打开时就暂停，第一次没放出来要重试也一样
    for query in ["长", "长挫"] {
        rig.fm(query);
        rig.playing();
        watch(&rig);
        rig.ask(Request::PauseVideo { on: true });
        let at = rig
            .until("出画面", |s| s.video == Some(Video::Playing))
            .position;
        thread::sleep(Duration::from_millis(400));
        assert!(rig.handle.position() < at + 0.2, "{query}");
        let now = rig.handle.observe().recv().unwrap();
        assert_eq!(now.video, Some(false));
    }

    // 视频放不了，接着听的时候也还是暂停
    rig.fm("长盲");
    rig.playing();
    watch(&rig);
    rig.ask(Request::PauseVideo { on: true });
    rig.until("放不了", |s| s.video.is_none());
    thread::sleep(Duration::from_millis(200));
    assert_eq!(rig.ask(Request::Status).playback, Playback::Paused);
}

fn rooms(query: &str) -> Vec<Track> {
    Fake::default()
        .search(Source::BiliLive, query, 1, false, Sort::Recommended)
        .unwrap()
}

/// 暂停后继续累计收听时长；下播后停在原处，播放列表里有内容就接着放。
#[test]
fn live_pauses_resumes_and_ends() {
    let rig = Rig::new("live");
    let play = || {
        rig.ask(Request::PlayResults {
            query: "房".into(),
            tracks: rooms("房"),
            index: 1,
        })
    };
    play();
    assert_eq!(rig.playing().title, "新标题");
    let status = rig.until("听了一会", |s| s.position > 0.3);
    assert_eq!(status.duration, 0.0);
    let seek = rig.handle.request(Request::Seek { seconds: 1.0 });
    assert!(matches!(seek, Response::Error(e) if e.contains("直播")));

    let heard = rig.ask(Request::Pause).position;
    assert!(heard > 0.3);
    rig.ask(Request::Play);
    rig.until("接着累计", |s| {
        s.playback == Playback::Playing && s.position > heard + 0.1
    });

    rig.backend.offline.store(true, Ordering::Relaxed);
    let status = rig.until("下播", |s| s.playback == Playback::Paused);
    assert_eq!(status.error.as_deref(), Some("直播已结束"));
    assert_eq!(status.track.unwrap().id, "房-1-1");

    // 换一个没开播的，不会自己跳到别的直播间
    rig.ask(Request::Next);
    let status = rig.until("未开播", |s| s.playback == Playback::Paused);
    assert_eq!(status.error.as_deref(), Some(OFFLINE));
    assert_eq!(status.track.unwrap().id, "房-1-2");

    let tracks = Fake::default().search(Source::Bilibili, "长", 1, false, Sort::Recommended);
    let tracks = tracks.unwrap()[..1].to_vec();
    rig.ask(Request::Enqueue { tracks });
    play();
    assert_eq!(rig.playing().id, "长-1-0");
}

/// 随机 FM 不混入直播，只开启直播时除外。
#[test]
fn fm_avoids_live() {
    let rig = Rig::new("live-fm");
    rig.fm("长");
    assert!(!rig.playing().source.is_live());
    assert_eq!(rig.backend.searches.load(Ordering::Relaxed), 2);
    let mut settings = rig.ask(Request::Status).settings;
    (settings.bilibili, settings.youtube) = (false, false);
    rig.ask(Request::SetSettings { settings });
    rig.fm("长");
    assert!(rig.playing().is_live());
}

/// 看直播时接收弹幕，关掉就停下。
#[test]
fn live_chat_runs_while_watching() {
    let rig = Rig::new("live-chat");
    rig.ask(Request::PlayResults {
        query: "房".into(),
        tracks: rooms("房"),
        index: 1,
    });
    rig.playing();
    let chatting = |wanted| {
        let end = Instant::now() + Duration::from_secs(3);
        while rig.backend.chatting.load(Ordering::Relaxed) != wanted {
            assert!(Instant::now() < end, "弹幕没有跟着开关：{wanted}");
            std::thread::sleep(Duration::from_millis(10));
        }
    };
    chatting(0);
    watch(&rig);
    chatting(1);
    rig.ask(Request::Play);
    chatting(0);
}

/// 从搜索结果放起，返回结果和一个六个视频的合集。
fn with_album(rig: &Rig, query: &str) -> (Vec<Track>, Vec<Track>) {
    let (list, album) = (results(rig, "长曲"), results(rig, query));
    rig.ask(Request::PlayResults {
        query: "长曲".into(),
        tracks: list.clone(),
        index: 0,
    });
    rig.playing();
    (list, album)
}

fn add(rig: &Rig, tracks: &[&Track]) -> Status {
    let tracks = tracks.iter().map(|t| (*t).clone()).collect();
    rig.ask(Request::Enqueue { tracks });
    rig.until("查完合集", |s| !s.gathering)
}

fn next(rig: &Rig) -> Track {
    rig.ask(Request::Next);
    rig.playing()
}

/// 关掉再打开，`between` 趁关着的时候改动文件。
fn reopen(mut rig: Rig, between: impl Fn(&Path)) -> Rig {
    rig.close();
    between(&rig.dir);
    let again = Rig::open(rig.dir.clone());
    // 目录还要用，不能删
    std::mem::forget(rig);
    again
}

/// 合集放到了第几个。
fn number(rig: &Rig) -> Option<u32> {
    rig.ask(Request::Status).collection.map(|c| c.number)
}

fn at(track: &Track) -> (u32, u32, &str) {
    let place = track.collection.as_ref().unwrap();
    (place.at, place.count, &place.video)
}

#[test]
fn collections_queue_as_one() {
    let rig = Rig::new("album");
    let (list, album) = with_album(&rig, "长组");
    let extra = results(&rig, "长书");
    let status = add(&rig, &[&extra[0], &album[2], &extra[1]]);
    assert_eq!(status.queue.len(), 3);
    let entry = status.queue[1].clone();
    assert_eq!(entry.title, "合集长组");
    assert_eq!(at(&entry), (2, 6, album[2].id.as_str()));
    assert!(status.queued(&album[2]) && !status.queued(&album[3]));

    let request = Request::Collection {
        track: (&entry).into(),
    };
    match rig.handle.request(request) {
        Response::Results(videos) => assert_eq!(videos, album, "顺序和网站上的一样"),
        other => panic!("{other:?}"),
    }

    assert!(next(&rig).same(&extra[0]));
    assert!(next(&rig).same(&album[2]), "从加入的那个开始");
    let status = rig.ask(Request::Status);
    assert_eq!(status.queue.len(), 2, "放着的时候还在播放列表里");
    let place = status.collection.unwrap();
    assert_eq!((place.number, place.count), (3, 6));
    assert_eq!(place.title, "合集长组");
    assert!(next(&rig).same(&album[3]));
    for before in [2, 1, 0] {
        rig.ask(Request::Prev);
        assert!(rig.playing().same(&album[before]), "可以往前翻到开头");
    }
    rig.ask(Request::Prev);
    assert!(rig.playing().same(&list[0]), "再往前回到插播之前");
    assert_eq!(number(&rig), None);
    assert!(next(&rig).same(&album[0]), "从离开的地方接着放");
    let play = |video: &Track| Request::PlayQueued {
        track: Some((&entry).into()),
        video: Some(video.id.clone()),
    };
    rig.ask(play(&album[4]));
    assert!(rig.playing().same(&album[4]));
    assert_eq!(number(&rig), Some(5));
    assert!(next(&rig).same(&album[5]));
    assert!(next(&rig).same(&extra[1]), "整个放完才轮到后面的");
    assert!(rig.ask(Request::Status).queue.is_empty());
    assert!(next(&rig).same(&list[1]));
}

#[test]
fn a_collection_is_only_added_once() {
    let rig = Rig::new("album-once");
    let (list, album) = with_album(&rig, "长组");
    let searched = rig.backend.albums.load(Ordering::Relaxed);
    let status = add(&rig, &[&album[4], &album[2], &album[3]]);
    assert_eq!(status.queue.len(), 1);
    assert_eq!(at(&status.queue[0]).0, 2, "加入的每一个都会放到");
    assert_eq!(
        rig.backend.albums.load(Ordering::Relaxed),
        searched + 1,
        "只查一次"
    );
    let status = add(&rig, &[&album[1], &album[5], &album[1]]);
    assert_eq!(status.queue.len(), 1);
    assert_eq!(at(&status.queue[0]).0, 1);

    let out = |i: usize| {
        let track = Some(TrackId::from(&album[i]));
        rig.ask(Request::Dequeue { track }).queue
    };
    assert_eq!(at(&out(1)[0]), (2, 6, album[2].id.as_str()), "只撤销这一次");
    assert_eq!(at(&out(4)[0]).0, 2);
    out(3);
    out(2);
    assert!(out(5).is_empty(), "全都撤销了");

    // 正在放的时候再加入，不打断
    add(&rig, &[&album[3]]);
    assert!(next(&rig).same(&album[3]));
    let status = add(&rig, &[&album[0], &album[5]]);
    assert_eq!(at(&status.queue[0]).0, 3);
    assert!(next(&rig).same(&album[4]));
    let track = Some(TrackId::from(&status.queue[0]));
    assert!(rig.ask(Request::Dequeue { track }).queue.is_empty());
    assert!(rig.playing().same(&album[4]), "移出后放完当前这个");
    assert_eq!(number(&rig), None);
    assert!(next(&rig).same(&list[1]), "后面的不再放");
}

fn open(rig: &Rig, tracks: &[Track], index: usize) {
    rig.ask(Request::PlayResults {
        query: "长组".into(),
        tracks: tracks.to_vec(),
        index,
    });
}

#[test]
fn opening_a_result_brings_its_collection() {
    let mut rig = Rig::new("album-open");
    let album = results(&rig, "长组");
    let extra = results(&rig, "长书");
    // 第 2 个的合集里还有第 4、5 个
    let list = [&extra[0], &album[3], &extra[1], &album[5], &album[0]].map(Track::clone);
    open(&rig, &list, 1);
    assert!(rig.playing().same(&album[3]));
    let status = rig.until("查完", |s| !s.gathering);
    assert_eq!(at(&status.queue[0]), (3, 6, album[3].id.as_str()));
    assert_eq!(number(&rig), Some(4));
    assert!(!status.queued(&album[3]), "还可以再特意加入");
    rig = reopen(rig, |_| {});
    rig.ask(Request::Play);
    assert!(rig.playing().same(&album[3]));
    assert!(next(&rig).same(&album[4]));
    assert!(next(&rig).same(&album[5]));
    rig.ask(Request::Prev);
    assert!(rig.playing().same(&album[4]));
    assert!(next(&rig).same(&album[5]));
    assert!(next(&rig).same(&extra[1]), "合集放完，接着放搜索结果");
    assert!(rig.ask(Request::Status).queue.is_empty());
    assert!(next(&rig).same(&album[0]), "在合集里放过的不再放");
    let status = rig.ask(Request::Status);
    assert!(status.queue.is_empty(), "自动轮到的只放这一个");

    open(&rig, &list, 1);
    rig.until("查完", |s| !s.gathering);
    rig.ask(Request::Prev);
    assert!(rig.playing().same(&album[2]));
    rig.ask(Request::Dequeue { track: None });
    assert!(next(&rig).same(&extra[1]), "移出后不再放合集");
}

#[test]
fn opening_something_else_leaves_the_collection() {
    let rig = Rig::new("album-leave");
    let (album, other) = (results(&rig, "长组"), results(&rig, "长组二"));
    let extra = results(&rig, "长书");
    let list = [&album[1], &other[2], &extra[0], &album[4]].map(Track::clone);
    let queue = |rig: &Rig| {
        let status = rig.until("查完", |s| !s.gathering);
        let all = status.queue.iter().map(|t| t.title.clone());
        all.collect::<Vec<_>>()
    };
    open(&rig, &list, 0);
    assert_eq!(queue(&rig), ["合集长组"]);
    open(&rig, &list, 1);
    assert_eq!(queue(&rig), ["合集长组二"], "换成后点开的");
    open(&rig, &list, 2);
    assert!(queue(&rig).is_empty());

    // 插播别的，放完回到合集
    open(&rig, &list, 0);
    queue(&rig);
    add(&rig, &[&extra[1]]);
    rig.ask(Request::PlayQueued {
        track: Some((&extra[1]).into()),
        video: None,
    });
    assert!(rig.playing().same(&extra[1]));
    assert!(next(&rig).same(&album[1]));

    // 特意加入过的留着，点开时换到那个视频
    add(&rig, &[&album[1]]);
    assert!(rig.ask(Request::Status).queued(&album[1]));
    let searched = rig.backend.albums.load(Ordering::Relaxed);
    open(&rig, &list, 3);
    assert!(rig.playing().same(&album[4]));
    assert_eq!(number(&rig), Some(5));
    assert_eq!(rig.backend.albums.load(Ordering::Relaxed), searched);
    open(&rig, &list, 2);
    assert_eq!(queue(&rig), ["合集长组"]);
    rig.playing();
    assert!(next(&rig).same(&album[4]), "先放播放列表里的");

    rig.ask(Request::Dequeue { track: None });
    open(&rig, &list, 0);
    queue(&rig);
    rig.fm("长");
    rig.playing();
    assert!(queue(&rig).is_empty());
}

#[test]
fn opening_results_quickly() {
    let rig = Rig::new("album-quick");
    rig.backend.slow.store(true, Ordering::Relaxed);
    let (album, other) = (results(&rig, "长组"), results(&rig, "长组二"));
    let extra = results(&rig, "长书");
    let list = [&album[1], &other[2], &extra[0], &album[4]].map(Track::clone);
    for index in [0, 1, 2, 1, 1, 0] {
        open(&rig, &list, index);
    }
    assert!(rig.playing().same(&album[1]), "不等合集查完");
    let status = rig.until("查完", |s| !s.gathering);
    assert_eq!(status.queue.len(), 1);
    assert_eq!(at(&status.queue[0]).0, 1);
    assert_eq!(number(&rig), Some(2));

    for leave in [
        Request::Next,
        Request::Fm {
            query: "长".into()
        },
    ] {
        open(&rig, &list, 1);
        rig.ask(leave);
        rig.playing();
        let status = rig.until("查完", |s| !s.gathering);
        assert!(status.queue.is_empty(), "切走之后不再冒出来");
    }

    // 点开之后马上又加入同一个
    open(&rig, &list, 0);
    let status = add(&rig, &[&list[0]]);
    assert_eq!(status.queue.len(), 1);
    assert!(status.queued(&list[0]));
    assert_eq!(number(&rig), Some(2));
    assert!(next(&rig).same(&album[2]));

    rig.backend.offline.store(true, Ordering::Relaxed);
    open(&rig, &list, 1);
    let status = rig.until("查完", |s| !s.gathering);
    assert!(status.error.unwrap().contains("只播放这一个"));
    assert!(rig.playing().same(&list[1]));
}

#[test]
fn a_collection_starts_when_nothing_is_playing() {
    let rig = Rig::new("album-idle");
    let album = results(&rig, "短组");
    add(&rig, &[&album[3]]);
    rig.until("放到第 4 个", |s| {
        s.collection.as_ref().is_some_and(|c| c.number == 4)
    });
    rig.until("自己放到最后一个", |s| {
        s.track.as_ref().is_some_and(|t| t.same(&album[5]))
    });
    rig.until("放完移出", |s| s.queue.is_empty());
}

#[test]
fn unknown_or_dead_videos_do_not_stop_a_collection() {
    let rig = Rig::new("album-dead");
    let (list, _) = with_album(&rig, "长组");
    rig.backend.offline.store(true, Ordering::Relaxed);
    let album = results(&rig, "长组");
    let status = add(&rig, &[&album[1]]);
    assert_eq!(status.queue, [album[1].clone()], "查不到就按单个视频");
    assert!(status.error.unwrap().contains("连不上"));
    rig.backend.offline.store(false, Ordering::Relaxed);
    rig.ask(Request::Dequeue { track: None });

    let dead = results(&rig, "坏组");
    add(&rig, &[&dead[2]]);
    assert!(next(&rig).same(&list[1]), "失效的都跳过");
    assert!(rig.ask(Request::Status).queue.is_empty());
}

#[test]
fn disliking_inside_and_around_a_collection() {
    let rig = Rig::new("album-dislike");
    let (list, album) = with_album(&rig, "长组");
    let entry = add(&rig, &[&album[1]]).queue[0].clone();
    let dislike = |track: &Track, on| {
        let track = track.clone();
        rig.ask(Request::SetDisliked { track, on })
    };
    dislike(&album[2], true);
    assert!(next(&rig).same(&album[1]));
    assert!(next(&rig).same(&album[3]), "跳过不感兴趣的");
    dislike(&album[3], true);
    assert!(rig.playing().same(&album[4]), "换合集里的下一个");
    rig.ask(Request::AddFavorite {
        track: album[0].clone(),
        group: "书".into(),
    });
    rig.ask(Request::AddFavorite {
        track: entry.clone(),
        group: "书".into(),
    });
    let status = dislike(&entry, true);
    assert!(status.queue.is_empty());
    assert_eq!(status.favorites.len(), 1, "单独收藏的留着");
    assert_eq!(status.disliked.len(), 3);
    assert_eq!(at(&status.disliked[2]), (0, 6, album[0].id.as_str()));
    assert!(rig.playing().same(&list[1]), "换下一首");
    assert!(results(&rig, "长组").is_empty(), "里面的视频都搜不到了");
    let status = add(&rig, &[&album[5]]);
    assert_eq!(status.queue, [album[5].clone()], "特意加的只放这一个");
    dislike(&entry, false);
    assert_eq!(results(&rig, "长组").len(), 4);

    // 剩下的都不感兴趣时没有可放的
    for track in [&album[0], &album[1], &album[4], &album[5]] {
        dislike(track, true);
    }
    add(&rig, &[&entry]);
    let track = Some(TrackId::from(&entry));
    let request = Request::PlayQueued { track, video: None };
    assert!(matches!(rig.handle.request(request), Response::Error(_)));
    assert!(rig.playing().same(&list[1]), "不影响正在放的");
}

#[test]
fn favorite_collections_play_through() {
    let rig = Rig::new("album-favorite");
    let (_, album) = with_album(&rig, "长组");
    let extra = results(&rig, "长书");
    let entry = add(&rig, &[&album[3]]).queue[0].clone();
    for track in [&extra[0], &entry, &extra[1]] {
        rig.ask(Request::AddFavorite {
            track: track.clone(),
            group: "书".into(),
        });
    }
    let favorites = rig.ask(Request::Status).favorites;
    let ids: Vec<_> = favorites.iter().map(|f| &f.track.id).collect();
    assert_eq!(ids, [&extra[1].id, &entry.id, &extra[0].id]);
    assert_eq!(at(&favorites[1].track).0, 0, "收藏的是整个合集");
    rig.ask(Request::Dequeue { track: None });

    let play = |track: &Track, video: Option<&Track>| Request::PlayFavorites {
        group: Some("书".into()),
        track: Some(track.into()),
        video: video.map(|t| t.id.clone()),
    };
    rig.ask(play(&extra[1], None));
    rig.playing();
    for video in &album {
        assert!(next(&rig).same(video));
    }
    assert_eq!(number(&rig), Some(6));
    assert!(next(&rig).same(&extra[0]));
    assert_eq!(number(&rig), None);
    rig.ask(Request::Prev);
    assert!(rig.playing().same(&album[5]), "往回是合集的最后一个");
    rig.ask(play(&entry, Some(&album[2])));
    assert!(rig.playing().same(&album[2]));

    // 插播只等当前这个视频，之后接着放合集
    add(&rig, &[&extra[5]]);
    assert!(next(&rig).same(&extra[5]));
    assert_eq!(number(&rig), None);
    rig.ask(Request::Prev);
    assert!(rig.playing().same(&album[2]));
    assert_eq!(number(&rig), Some(3));
    add(&rig, &[&extra[5]]);
    next(&rig);
    assert!(next(&rig).same(&album[3]));
    rig.ask(Request::Prev);
    assert!(rig.playing().same(&album[2]));

    let tracks = vec![(&entry).into()];
    rig.ask(Request::RemoveFavorites { tracks });
    assert_eq!(number(&rig), None);
    assert!(next(&rig).same(&extra[1]));
}

#[test]
fn restores_a_collection() {
    let rig = Rig::new("album-restore");
    let (_, album) = with_album(&rig, "长组集");
    let entry = add(&rig, &[&album[1]]).queue[0].clone();
    next(&rig);
    next(&rig);
    assert!(rig.playing().same(&album[1]), "分集的视频逐集放完");
    assert_eq!(rig.playing().part, 1);
    rig.ask(Request::AddFavorite {
        track: entry.clone(),
        group: "书".into(),
    });
    let rig = reopen(rig, |_| {});
    assert_eq!(number(&rig), Some(2));
    rig.ask(Request::Play);
    assert!(rig.playing().same(&album[1]));
    assert_eq!(rig.playing().part, 1);
    for _ in 0..2 {
        next(&rig);
    }
    assert!(rig.playing().same(&album[2]));
    assert_eq!(rig.backend.albums.load(Ordering::Relaxed), 0, "用存下来的");

    // 存下来的没了，照样能从原处接着放，查到后补齐
    let mut rig = reopen(rig, |dir| {
        std::fs::remove_dir_all(dir.join("collections")).unwrap();
    });
    let track = TrackId::from(&entry);
    rig.until("补齐", |_| {
        let track = track.clone();
        let videos = rig.handle.request(Request::Collection { track });
        matches!(videos, Response::Results(list) if list.len() == 6)
    });
    assert_eq!(number(&rig), Some(3));

    rig.ask(Request::Dequeue { track: None });
    let tracks = vec![track];
    rig.ask(Request::RemoveFavorites { tracks });
    rig.close();
    let left = std::fs::read_dir(rig.dir.join("collections")).unwrap();
    assert_eq!(left.count(), 0, "用不到的删掉");
}

#[test]
fn a_collection_grows() {
    let rig = Rig::new("album-grow");
    let (_, album) = with_album(&rig, "长组");
    add(&rig, &[&album[2]]);
    let rig = reopen(rig, |_| {});
    rig.backend.newer.store(2, Ordering::Relaxed);
    assert!(next(&rig).same(&album[2]));
    let status = rig.until("查到新的视频", |s| at(&s.queue[0]).1 == 8);
    assert_eq!(at(&status.queue[0]), (4, 8, album[2].id.as_str()));
    assert!(next(&rig).same(&album[3]), "位置跟着视频走");
    assert_eq!(number(&rig), Some(6));
}

/// 合集“长组”后来新增在开头的第 `i` 个视频。
#[test]
fn a_borrowed_cover_stays() {
    let rig = Rig::new("album-cover");
    let (_, album) = with_album(&rig, "长组");
    add(&rig, &[&album[3]]);
    let rig = reopen(rig, |_| {});
    rig.backend.newer.store(1, Ordering::Relaxed);
    rig.ask(Request::PlayQueued {
        track: Some(TrackId::from(&rig.ask(Request::Status).queue[0])),
        video: Some(album[4].id.clone()),
    });
    // 更新时查的是第一个视频
    let status = rig.until("更新", |s| at(&s.queue[0]).1 == 7);
    assert_eq!(status.queue[0].cover_url, album[3].cover_url);
}

fn newer(video: &Track, i: u32) -> Track {
    Track {
        id: format!("长组-新-{i}"),
        ..video.clone()
    }
}

/// 收藏整个合集，不留在播放列表里。
fn favorite_album(rig: &Rig, video: &Track) -> Track {
    let queue = add(rig, &[video]).queue;
    let entry = queue.iter().find(|t| t.collection.is_some()).unwrap();
    rig.ask(Request::AddFavorite {
        track: entry.clone(),
        group: "书".into(),
    });
    let status = rig.ask(Request::Dequeue { track: None });
    status.favorites[0].track.clone()
}

#[test]
fn adding_a_new_video_updates_the_collection() {
    let rig = Rig::new("album-newer");
    let (_, album) = with_album(&rig, "长组");
    add(&rig, &[&album[2]]);
    next(&rig);
    rig.backend.newer.store(2, Ordering::Relaxed);
    let status = add(&rig, &[&newer(&album[0], 0)]);
    assert_eq!(at(&status.queue[0]), (4, 8, album[2].id.as_str()));
    assert!(next(&rig).same(&album[3]), "位置跟着视频走");

    // 删掉了很多，又加了新的
    let rig = Rig::new("album-shrink");
    let (list, album) = with_album(&rig, "长组");
    add(&rig, &[&album[5]]);
    next(&rig);
    rig.backend.newer.store(1, Ordering::Relaxed);
    rig.backend.cut.store(4, Ordering::Relaxed);
    let status = add(&rig, &[&newer(&album[0], 0)]);
    assert_eq!(at(&status.queue[0]), (2, 3, album[5].id.as_str()));
    assert!(next(&rig).same(&list[1]));

    // 收藏里的合集放着时也一样
    let rig = Rig::new("album-newer-favorite");
    let (_, album) = with_album(&rig, "长组");
    let entry = favorite_album(&rig, &album[0]);
    rig.ask(Request::PlayFavorites {
        group: None,
        track: Some((&entry).into()),
        video: Some(album[2].id.clone()),
    });
    rig.playing();
    rig.backend.newer.store(2, Ordering::Relaxed);
    let status = add(&rig, &[&newer(&album[0], 0)]);
    assert_eq!(at(&status.favorites[0].track).1, 8);
    assert_eq!(status.collection.unwrap().number, 5);
    rig.ask(Request::Dequeue { track: None });
    assert!(next(&rig).same(&album[3]));
}

#[test]
fn the_playing_video_leaves_its_collection() {
    let rig = Rig::new("album-gone");
    let (_, album) = with_album(&rig, "长组");
    add(&rig, &[&album[2]]);
    let rig = reopen(rig, |_| {});
    rig.backend.gone.store(2, Ordering::Relaxed);
    assert!(next(&rig).same(&album[2]));
    rig.until("更新", |s| at(&s.queue[0]).1 == 5);
    assert_eq!(number(&rig), None);
    assert!(next(&rig).same(&album[3]), "不多跳一个");
    assert_eq!(number(&rig), Some(3));
}

#[test]
fn undoing_one_video_keeps_a_whole_collection() {
    let rig = Rig::new("album-whole");
    let (_, album) = with_album(&rig, "长组");
    let entry = favorite_album(&rig, &album[0]);
    assert_eq!(add(&rig, &[&entry]).queue.len(), 1);
    add(&rig, &[&album[3]]);
    let dequeue = |track: &Track| {
        let track = Some(track.into());
        rig.ask(Request::Dequeue { track }).queue
    };
    assert_eq!(dequeue(&album[3]).len(), 1, "整个加进来的还在");
    assert!(dequeue(&entry).is_empty());
}

#[test]
fn changes_while_looking_for_a_collection() {
    let rig = Rig::new("album-slow");
    rig.backend.slow.store(true, Ordering::Relaxed);
    let album = results(&rig, "长组");
    let start = || {
        let tracks = vec![album[2].clone()];
        rig.ask(Request::Enqueue { tracks });
        assert!(rig.playing().same(&album[2]));
    };
    start();
    let status = rig.ask(Request::Dequeue { track: None });
    assert!(status.gathering && status.queue.is_empty());
    let status = rig.until("查完", |s| !s.gathering);
    assert!(status.queue.is_empty(), "清空之后不再冒出来");

    let rig = Rig::new("album-slow-skip");
    rig.backend.slow.store(true, Ordering::Relaxed);
    let tracks = vec![album[2].clone()];
    rig.ask(Request::Enqueue { tracks });
    rig.playing();
    rig.ask(Request::Next);
    let status = rig.until("查完", |s| !s.gathering);
    assert_eq!(at(&status.queue[0]).0, 3, "切走了的从下一个接着放");
}

#[test]
fn going_back_into_a_collection() {
    let rig = Rig::new("album-back");
    let (album, extra) = (results(&rig, "长组"), results(&rig, "长书"));
    add(&rig, &[&album[2]]);
    rig.playing();
    next(&rig);
    add(&rig, &[&extra[0]]);
    rig.ask(Request::PlayQueued {
        track: Some((&extra[0]).into()),
        video: None,
    });
    assert!(rig.playing().same(&extra[0]));
    rig.ask(Request::Prev);
    assert!(rig.playing().same(&album[3]));
    assert_eq!(number(&rig), Some(4));
    assert!(next(&rig).same(&album[4]));

    let rig = Rig::new("album-back-fm");
    rig.fm("长");
    rig.playing();
    add(&rig, &[&album[3]]);
    for video in &album[3..] {
        assert!(next(&rig).same(video));
    }
    next(&rig);
    rig.ask(Request::Prev);
    assert!(rig.playing().same(&album[5]), "先回到最后放的那个");
}

#[test]
fn disliked_videos_added_on_purpose_play() {
    let rig = Rig::new("album-purpose");
    let (list, album) = with_album(&rig, "长组");
    let dislike = |track: &Track| {
        let track = track.clone();
        rig.ask(Request::SetDisliked { track, on: true })
    };
    dislike(&album[5]);
    add(&rig, &[&album[5]]);
    assert!(next(&rig).same(&album[5]));
    dislike(&album[5]);
    assert!(rig.playing().same(&list[1]), "加入之后再标记的不放");
}

#[test]
fn survives_an_older_version() {
    fn strip(value: &mut serde_json::Value) {
        if let Some(map) = value.as_object_mut() {
            for name in ["collection", "running", "shelf"] {
                map.remove(name);
            }
            map.values_mut().for_each(strip);
        }
        if let Some(list) = value.as_array_mut() {
            list.iter_mut().for_each(strip);
        }
    }
    let rig = Rig::new("album-older");
    let (_, album) = with_album(&rig, "长组");
    favorite_album(&rig, &album[1]);
    let track = add(&rig, &[&results(&rig, "坏组")[0]]).queue[0].clone();
    rig.ask(Request::SetDisliked { track, on: true });
    add(&rig, &[&album[1]]);
    let rig = reopen(rig, |dir| {
        for file in ["session", "favorites", "disliked"] {
            let file = dir.join(format!("{file}.json"));
            let bytes = std::fs::read(&file).unwrap();
            let mut value = serde_json::from_slice(&bytes).unwrap();
            strip(&mut value);
            std::fs::write(&file, value.to_string()).unwrap();
        }
    });
    let status = rig.ask(Request::Status);
    for track in [
        &status.queue[0],
        &status.favorites[0].track,
        &status.disliked[0],
    ] {
        assert_eq!(at(track).1, 6, "认出来是合集");
    }
    assert!(results(&rig, "坏组").is_empty());
    assert!(next(&rig).same(&album[0]));
}

#[test]
fn fm_avoids_disliked_collections() {
    let rig = Rig::new("album-fm");
    let (_, album) = with_album(&rig, "长组");
    let track = favorite_album(&rig, &album[1]);
    rig.ask(Request::SetDisliked { track, on: true });
    rig.fm("长混");
    let mut ids = vec![rig.playing().id];
    for _ in 0..8 {
        thread::sleep(Duration::from_millis(50));
        ids.push(next(&rig).id);
    }
    let new = |id: &String| id.ends_with(['1', '3', '5']);
    assert!(!ids.iter().any(new), "后来更新的也不放：{ids:?}");

    rig.fm("长组");
    rig.until("停下", |s| s.playback == Playback::Stopped);
    let searches = rig.backend.searches.load(Ordering::Relaxed);
    thread::sleep(Duration::from_millis(200));
    assert_eq!(rig.backend.searches.load(Ordering::Relaxed), searches);
}

#[test]
fn replays_the_last_video_of_a_collection() {
    let rig = Rig::new("album-pause");
    let mut settings = rig.ask(Request::Status).settings;
    settings.end_behavior = EndBehavior::Pause;
    rig.ask(Request::SetSettings { settings });
    let album = results(&rig, "短组");
    add(&rig, &[&album[5]]);
    rig.until("放完停住", |s| s.playback == Playback::Paused);
    rig.ask(Request::Play);
    assert!(rig.playing().same(&album[5]), "和单个视频一样从头放");
}

#[test]
fn previous_favorite_skips_unwanted_collections() {
    let rig = Rig::new("album-favorite-prev");
    let (_, album) = with_album(&rig, "长组");
    let extra = results(&rig, "长书");
    let entry = favorite_album(&rig, &album[1]);
    let tracks = vec![(&entry).into()];
    rig.ask(Request::RemoveFavorites { tracks });
    for track in [&extra[1], &entry, &extra[0]] {
        rig.ask(Request::AddFavorite {
            track: track.clone(),
            group: "书".into(),
        });
    }
    for track in &album {
        let track = track.clone();
        rig.ask(Request::SetDisliked { track, on: true });
    }
    rig.ask(Request::PlayFavorites {
        group: None,
        track: Some((&extra[1]).into()),
        video: None,
    });
    rig.playing();
    rig.ask(Request::Prev);
    assert!(rig.playing().same(&extra[0]));
}

/// 随便操作一通，显示的位置始终对得上，播放列表里也没有重复的。
#[test]
fn random_operations_keep_the_place() {
    for seed in 0..12 {
        let rig = Rig::new("album-random");
        let mut random = fastrand::Rng::with_seed(seed);
        let albums = ["长组", "长组集", "坏组"].map(|query| results(&rig, query));
        let extra = results(&rig, "长书");
        let mut log = Vec::new();
        for _ in 0..60 {
            if random.u8(..12) == 0 {
                // 合集的内容也在变
                rig.backend.newer.store(random.u32(..3), Ordering::Relaxed);
                rig.backend.gone.store(random.u32(..6), Ordering::Relaxed);
                rig.backend.cut.store(random.u32(..4), Ordering::Relaxed);
            }
            let video = match random.u8(..6) {
                0 => newer(&albums[0][0], random.u32(..2)),
                _ => albums[random.usize(..3)][random.usize(..6)].clone(),
            };
            let status = rig.ask(Request::Status);
            let queued = random.choice(&status.queue).unwrap_or(&video).clone();
            let request = match random.u8(..20) {
                18..=19 => {
                    let mut tracks = albums.concat();
                    random.shuffle(&mut tracks);
                    Request::PlayResults {
                        query: "长组".into(),
                        tracks,
                        index: random.usize(..18),
                    }
                }
                0..=2 => Request::Enqueue {
                    tracks: vec![video, extra[random.usize(..6)].clone()],
                },
                3..=5 => Request::Next,
                6..=7 => Request::Prev,
                8 => Request::PlayQueued {
                    track: Some((&queued).into()),
                    video: None,
                },
                9 => Request::PlayQueued {
                    track: Some((&queued).into()),
                    video: Some(video.id),
                },
                10 => Request::Dequeue {
                    track: Some((&queued).into()),
                },
                11 => Request::Dequeue {
                    track: Some((&video).into()),
                },
                12 => Request::SetDisliked {
                    track: video,
                    on: random.bool(),
                },
                13 => Request::AddFavorite {
                    track: queued,
                    group: "书".into(),
                },
                14 => Request::PlayFavorites {
                    group: None,
                    track: None,
                    video: None,
                },
                15 => Request::SetDisliked {
                    track: queued,
                    on: random.bool(),
                },
                16 => Request::SetSettings {
                    settings: Settings {
                        queue_shuffle: random.bool(),
                        ..status.settings
                    },
                },
                _ => match status.disliked.first().cloned() {
                    Some(track) => Request::SetDisliked { track, on: false },
                    None => Request::Toggle,
                },
            };
            log.push(format!("{request:?}"));
            // 有的本来就做不了，例如没有收藏
            let _ = rig.handle.request(request);
            if random.u8(..3) == 0 {
                thread::sleep(Duration::from_millis(random.u64(..15)));
            }
            let status = rig.ask(Request::Status);
            if let (Some(place), Some(track)) = (status.collection, status.track) {
                let request = Request::Collection { track: place.id };
                match rig.handle.request(request) {
                    // 两次询问之间合集更新了
                    Response::Results(videos) if videos.len() as u32 != place.count => {}
                    Response::Results(videos) => {
                        let shown = &videos[place.number as usize - 1];
                        assert!(shown.same(&track), "{seed}：位置对不上 {log:#?}");
                    }
                    other => panic!("{other:?}"),
                }
            }
            let ids: HashSet<&str> = status.queue.iter().map(|t| t.id.as_str()).collect();
            assert_eq!(ids.len(), status.queue.len(), "{seed}：有重复的 {log:#?}");
            let visiting = |t: &&Track| t.collection.as_ref().is_some_and(|c| c.visiting);
            let visiting = status.queue.iter().filter(visiting).count();
            assert!(visiting <= 1, "{seed}：点开过的没有移出 {log:#?}");
        }
    }
}
