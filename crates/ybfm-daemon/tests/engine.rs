//! 用假的音源和真实的 mpv 测试引擎，声音输出到空设备。

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use ybfm_core::protocol::{Mode, Playback, Push, Request, Response, Status, TrackId};
use ybfm_core::{EndBehavior, FavMode, Source, Track};
use ybfm_daemon::{Backend, Engine, Handle, Store};
use ybfm_source::{Error, Hit, Stream};

/// 生成一段 440 Hz 的 WAV，返回路径。
fn tone(millis: u32) -> String {
    const RATE: u32 = 8000;
    let path = std::env::temp_dir().join(format!("ybfm-tone-{millis}-{}.wav", std::process::id()));
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _guard = LOCK.lock();
    if !path.exists() {
        let count = RATE * millis / 1000;
        let mut wav = Vec::new();
        wav.extend(b"RIFF");
        wav.extend((36 + count * 2).to_le_bytes());
        wav.extend(b"WAVEfmt ");
        wav.extend(16u32.to_le_bytes());
        wav.extend([1, 0, 1, 0]);
        wav.extend(RATE.to_le_bytes());
        wav.extend((RATE * 2).to_le_bytes());
        wav.extend([2, 0, 16, 0]);
        wav.extend(b"data");
        wav.extend((count * 2).to_le_bytes());
        for i in 0..count {
            let angle = i as f32 / RATE as f32 * 440.0 * std::f32::consts::TAU;
            wav.extend(((angle.sin() * 12000.0) as i16).to_le_bytes());
        }
        std::fs::write(&path, wav).unwrap();
    }
    path.to_str().unwrap().to_owned()
}

/// 关键词就是剧本：`短` 每首半秒，`坏` 全部放不了，`空` 搜不到，`断网` 搜索出错。
#[derive(Default)]
struct Fake {
    searches: AtomicU32,
}

impl Backend for Fake {
    fn search(&self, source: Source, query: &str, page: u32) -> Result<Vec<Hit>, Error> {
        self.searches.fetch_add(1, Ordering::Relaxed);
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
            duration: 1,
            url: String::new(),
            cover_url: String::new(),
        };
        Ok((0..6)
            .map(|i| Hit {
                track: track(i),
                plays: 0,
                about: String::new(),
                talk: false,
            })
            .collect())
    }

    fn resolve(&self, track: &Track) -> Result<Stream, Error> {
        let millis = if track.title.starts_with('短') {
            500
        } else {
            60_000
        };
        if track.title.starts_with('坏') {
            return Err(Error("视频不见了".into()));
        }
        Ok(Stream {
            url: tone(millis),
            headers: Vec::new(),
            quality: "测试音质".into(),
            description: "简介".into(),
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
        let dir = std::env::temp_dir().join(format!("ybfm-test-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        Self::open(dir)
    }

    fn open(dir: PathBuf) -> Self {
        let backend = Arc::new(Fake::default());
        let store = Store::new(&dir, &dir);
        let (engine, handle) =
            Engine::new(backend.clone(), store, vec!["--ao=null".into()]).unwrap();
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
    for (query, error) in [("空", "未找到相关音乐"), ("断网", "连不上")] {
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
    let dir = std::env::temp_dir().join(format!("ybfm-test-broken-{}", std::process::id()));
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
    (settings.bilibili, settings.youtube) = (false, false);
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
    let track = TrackId::from(&rig.playing());
    match rig.handle.request(Request::Describe { track }) {
        Response::Details(d) => assert_eq!(
            (d.quality.as_str(), d.description.as_str()),
            ("测试音质", "简介")
        ),
        other => panic!("{other:?}"),
    }
}
