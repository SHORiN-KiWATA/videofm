//! 用假的音源和真实的播放器测试引擎，声音输出到空设备。

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use videofm_core::protocol::{
    DownloadState, LoginPhase, Mode, Playback, Push, Request, Response, Status, TrackId, Video,
};
use videofm_core::{EndBehavior, FavMode, Sort, Source, Track};
use videofm_daemon::{Backend, Engine, Handle, Now, Store};
use videofm_player::Output;
use videofm_source::{
    Comment, Comments, Error, OFFLINE, Poll, Progress, Rules, Stream, Ticket, Video as Movie,
};

/// 关键词就是剧本：`短` 每首半秒，`坏` 全部放不了，`空` 搜不到，`断网` 搜索出错。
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
            url: String::new(),
            cover_url: String::new(),
        };
        Ok((0..6).map(track).collect())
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
        })
    }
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
    let status = rig.ask(Request::PlayQueued { track });
    assert_eq!(status.queue, [extra[4].clone()]);
    assert!(rig.playing().same(&extra[5]));
    rig.ask(Request::PlayQueued { track: None });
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
    let paused = |now: Now| now.title.as_ref() == Some(&title) && !now.playing;
    while !paused(tray.recv_timeout(Duration::from_secs(2)).unwrap()) {}
    rig.ask(Request::Quit);
    rig.engine.take().unwrap().join().unwrap();
    assert!(window.iter().any(|push| push == Push::Quit));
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
