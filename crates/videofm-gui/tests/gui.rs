//! 用假的后台驱动界面，检查每个操作发出的请求。
//! 设置 `VIDEOFM_SHOTS=目录` 时顺便存下各页的截图。

use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use std::{env, fs, io, process, thread};

use cpui::Key;
use cpui_test::{Harness, Role, Setup};
use videofm_core::protocol::{
    Account, Details, Download, DownloadState, Login, LoginPhase, Mode, Place, Playback, Push,
    Request, Response, Status, TrackId, Video,
};
use videofm_core::{Appearance, Collection, Favorite, Settings, Sort, Source, Track};
use videofm_gui::{Gui, HEIGHT, WIDTH};
use videofm_ipc::Connection;

const GOLD: &str = "@define-color window_bg_color #221f17; @define-color window_fg_color #e9e2d4;
    @define-color popover_bg_color #221f17;
    @define-color accent_bg_color #dec56e; @define-color accent_fg_color #3b2f00;";

struct Fake {
    status: Status,
    requests: Vec<Request>,
    sorts: Vec<Option<Sort>>,
}

struct Test {
    ui: Harness<Gui>,
    fake: Arc<Mutex<Fake>>,
    dir: PathBuf,
}

fn track(source: Source, id: &str, title: &str, artist: &str, duration: u32) -> Track {
    Track {
        id: id.into(),
        source,
        title: title.into(),
        artist: artist.into(),
        duration,
        part: 0,
        online: None,
        collection: None,
        url: format!("https://example.com/{id}"),
        cover_url: "http://127.0.0.1:9/none".into(),
    }
}

fn status() -> Status {
    let songs = [
        (
            "日语",
            track(
                Source::Bilibili,
                "b2",
                "红莲华 (THE FIRST TAKE)",
                "LiSA",
                245,
            ),
        ),
        (
            "日语",
            track(Source::Bilibili, "b4", "Lemon", "米津玄师", 256),
        ),
        (
            "lofi",
            track(
                Source::Youtube,
                "y1",
                "Lofi Hip Hop · Late Night Rain",
                "Chilled Studio",
                218,
            ),
        ),
    ];
    let favorites: Vec<Favorite> = songs
        .map(|(g, track)| Favorite {
            group: g.into(),
            track,
        })
        .into();
    let favorites_order: Vec<Track> = favorites.iter().rev().map(|f| f.track.clone()).collect();
    Status {
        playback: Playback::Playing,
        mode: Mode::Fm {
            query: "日语".into(),
        },
        track: Some(favorites[0].track.clone()),
        part: None,
        collection: None,
        gathering: false,
        video: None,
        has_mpv: true,
        downloads: Vec::new(),
        position: 54.0,
        duration: 245.0,
        favorite: true,
        favorites,
        searches: vec!["日文 原版 起风了".into(), "周杰伦".into(), "lofi".into()],
        played: favorites_order.clone(),
        disliked: vec![favorites_order[1].clone()],
        queue: Vec::new(),
        accounts: Vec::new(),
        browsers: vec!["Firefox".into(), "Chrome".into(), "Chromium".into()],
        login: None,
        settings: Settings {
            onboarded: true,
            ..Settings::default()
        },
        timer: None,
        error: None,
    }
}

fn found(source: Source, page: u32, i: u32) -> Track {
    let title = match i % 2 {
        0 => format!("黑桐谷歌【影之刃零】全收集一周目最高难度 游戏视频攻略解说 {page}-{i}"),
        _ => format!("影之刃零 {page}-{i}"),
    };
    let id = format!("{page}-{i}");
    let track = track(source, &id, &title, "黑桐谷歌", 651 + i * 300);
    match source.is_live() {
        true => Track {
            online: Some(12_345 + i * 1000),
            duration: 0,
            ..track
        },
        false => track,
    }
}

/// 一个 120 个视频的合集，和加入播放列表时停在第 50 个的样子。
fn videos() -> Vec<Track> {
    let video = |i: u32| {
        let title = match i % 3 {
            0 => format!(
                "【三体 第二季】第 {} 集 黑暗森林：面壁者的最后一次公开露面，全员精读版",
                i + 1
            ),
            _ => format!("第 {} 集 面壁者", i + 1),
        };
        track(
            Source::Bilibili,
            &format!("v{i}"),
            &title,
            "读书人",
            1200 + i * 7,
        )
    };
    (0..120).map(video).collect()
}

fn collection() -> Track {
    Track {
        collection: Some(Collection {
            count: 120,
            at: 49,
            video: "v49".into(),
            part: 0,
            added: vec!["v49".into()],
            ..Collection::default()
        }),
        ..track(
            Source::Bilibili,
            "season/7",
            "三体有声书全集",
            "读书人",
            193_000,
        )
    }
}

fn serve(mut connection: Connection, fake: &Mutex<Fake>) -> io::Result<()> {
    while let Some(request) = connection.receive::<Request>()? {
        match request {
            Request::Watch { spectrum: false } => loop {
                let status = fake.lock().unwrap().status.clone();
                connection.send(&Push::Status(Box::new(status)))?;
                thread::sleep(Duration::from_millis(20));
            },
            Request::Watch { spectrum: true } => loop {
                let levels = (0..16).map(|i| 0.75 - 0.03 * (i * i % 17) as f32).collect();
                connection.send(&Push::Frame {
                    position: 54.0,
                    levels,
                })?;
                thread::sleep(Duration::from_millis(30));
            },
            Request::Search {
                query,
                source,
                page,
                sort,
            } => {
                let list = match (query.as_str(), page) {
                    ("断网", _) => Response::Error("网络连接失败".into()),
                    ("没有", _) | (_, 3..) => Response::Results(Vec::new()),
                    _ => Response::Results((0..20).map(|i| found(source, page, i)).collect()),
                };
                fake.lock().unwrap().sorts.push(sort);
                connection.send(&list)?;
            }
            Request::Collection { .. } => connection.send(&Response::Results(videos()))?,
            Request::Describe { .. } => {
                let details = Details {
                    quality: "AAC · 319 kbps".into(),
                    views: Some(1_234_567),
                    published: Some(1_767_225_600),
                    description: "一镜到底的钢琴特别版。\n第二行简介".into(),
                };
                connection.send(&Response::Details(details))?;
            }
            request => {
                let mut fake = fake.lock().unwrap();
                if let Request::SetSettings { settings } = &request {
                    fake.status.settings = settings.clone();
                }
                fake.requests.push(request);
                connection.send(&Response::Ok(Box::new(fake.status.clone())))?;
            }
        }
    }
    Ok(())
}

impl Test {
    fn new(name: &str, status: Status) -> Self {
        let dir = env::temp_dir().join(format!("videofm-gui-{}-{name}", process::id()));
        fs::create_dir_all(&dir).unwrap();
        if let Ok(from) = env::var("VIDEOFM_COVERS") {
            for file in fs::read_dir(from).unwrap().flatten() {
                fs::copy(file.path(), dir.join(file.file_name())).unwrap();
            }
        }
        fs::create_dir_all(dir.join("gtk-4.0")).unwrap();
        fs::write(dir.join("gtk-4.0/gtk.css"), GOLD).unwrap();
        let fake = Arc::new(Mutex::new(Fake {
            status,
            requests: Vec::new(),
            sorts: Vec::new(),
        }));
        let server = fake.clone();
        let connect = Arc::new(move || {
            let (client, peer) = UnixStream::pair()?;
            let fake = server.clone();
            thread::spawn(move || {
                let _ = Connection::new(peer).and_then(|c| serve(c, &fake));
            });
            Connection::new(client)
        });
        let setup = Setup::new().size(WIDTH, HEIGHT).scale(2.0);
        let ui = Harness::with(setup, Gui::new(connect, dir.clone(), dir.clone()));
        let mut test = Self { ui, fake, dir };
        test.run(600);
        test
    }

    /// 让真实时间和界面时间一起走。
    fn run(&mut self, ms: u64) {
        let end = Instant::now() + Duration::from_millis(ms);
        while Instant::now() < end {
            self.ui.advance(Duration::from_millis(16));
            thread::sleep(Duration::from_millis(8));
        }
    }

    fn click(&mut self, name: &str) {
        self.ui.click(Role::Button, name);
        self.run(300);
    }

    fn favorites(&mut self) {
        self.click("播放列表");
        self.ui.click(Role::RadioButton, "收藏列表");
        self.run(300);
    }

    fn in_favorites(&self) -> bool {
        self.ui.find(Role::RadioButton, "收藏列表").is_some()
    }

    fn has(&self, name: &str) -> bool {
        self.ui.find(Role::Label, name).is_some()
    }

    fn requests(&self) -> Vec<String> {
        let requests = std::mem::take(&mut self.fake.lock().unwrap().requests);
        requests
            .iter()
            .map(|r| serde_json::to_string(r).unwrap())
            .collect()
    }

    fn login(&mut self, source: Source, phase: Option<LoginPhase>, account: Option<&str>) {
        {
            let status = &mut self.fake.lock().unwrap().status;
            status.accounts.retain(|a| a.source != source);
            status.accounts.extend(account.map(|name| Account {
                source,
                name: name.into(),
            }));
            status.login = phase.map(|phase| Login {
                source,
                url: "https://account.bilibili.com/h5/account-h5/auth/scan-web?navhide=1&callback=close&qrcode_key=ed42864bb601c9dc6a0c429595dad522&from=".into(),
                phase,
            });
        }
        self.run(300);
    }

    #[track_caller]
    fn sent(&self, parts: &[&str]) {
        let requests = self.requests();
        assert_eq!(requests.len(), 1, "{requests:?}");
        for part in parts {
            assert!(requests[0].contains(part), "{requests:?} 里没有 {part}");
        }
    }

    fn shot(&self, name: &str) {
        let Ok(dir) = env::var("VIDEOFM_SHOTS") else {
            return;
        };
        let image = self.ui.snapshot();
        let mut out = format!("P6 {} {} 255\n", image.width, image.height).into_bytes();
        out.extend(
            image
                .pixels
                .iter()
                .flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8]),
        );
        fs::write(format!("{dir}/{name}.ppm"), out).unwrap();
    }
}

impl Drop for Test {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

#[test]
fn main_buttons() {
    let mut t = Test::new("main", status());
    t.shot("main");
    t.click("暂停");
    t.sent(&["toggle"]);
    t.click("下一首");
    t.sent(&["next"]);
    t.click("上一首");
    t.sent(&["prev"]);
    t.click("取消收藏");
    t.sent(&["toggle_favorite"]);
    t.run(3000);

    let bar = t.ui.get(Role::Slider, "播放进度").rect();
    t.ui.click_at((bar.x + bar.w / 2.0, bar.y + bar.h / 2.0));
    t.run(300);
    t.sent(&["seek", "122."]);

    t.ui.hover(Role::Button, "静音");
    t.run(300);
    t.shot("volume");
    let bar = t.ui.get(Role::Slider, "音量").rect();
    t.ui.click_at((bar.x + bar.w / 2.0, bar.y + bar.h * 0.75));
    t.run(300);
    t.sent(&["\"volume\":25", "\"muted\":false"]);
    let mute = t.ui.get(Role::Button, "静音").center();
    t.ui.scroll_at(mute, 0.0, -20.0);
    t.run(300);
    t.sent(&["\"volume\":30"]);
    t.click("静音");
    t.sent(&["\"muted\":true"]);
}

#[test]
fn looks() {
    let mut vinyl = status();
    vinyl.settings.show_cover = false;
    vinyl.timer = Some((1799, 1800));
    Test::new("vinyl", vinyl.clone()).shot("vinyl");
    vinyl.settings.appearance = Appearance::Light;
    Test::new("vinyl-light", vinyl).shot("vinyl-light");
    let mut light = status();
    light.settings.appearance = Appearance::Light;
    let mut t = Test::new("light", light);
    t.shot("main-light");
    t.favorites();
    t.shot("favorites-light");
    let mut empty = status();
    (empty.track, empty.favorite, empty.playback) = (None, false, Playback::Stopped);
    empty.favorites.clear();
    let mut t = Test::new("empty", empty);
    t.shot("empty");
    t.favorites();
    assert!(t.has("暂无收藏"));
}

#[test]
fn listing_results() {
    let mut t = Test::new("results", status());
    t.click("搜索");
    t.ui.type_text("影之刃零");
    t.ui.key(Key::Enter);
    t.run(400);
    assert_eq!(t.requests().len(), 0, "只列出，不播放");
    t.shot("results");
    assert!(t.has("影之刃零 1-1"));
    let row = t.ui.get(Role::Label, "影之刃零 1-1").rect();
    t.ui.move_to((row.x + 10.0, row.y + 5.0));
    t.run(200);
    t.shot("results-hover");
    t.click("视频信息");
    assert!(t.has("影之刃零 1-1"));
    t.click("关闭");
    // 滚到底部会接着取下一页
    for _ in 0..40 {
        t.ui.scroll_at((row.x, row.y + 100.0), 0.0, 400.0);
        t.run(40);
    }
    assert!(t.has("影之刃零 2-19"));
    let last = t.ui.get(Role::Label, "影之刃零 2-19").rect();
    t.ui.click_at((last.x + 10.0, last.y + 5.0));
    t.run(300);
    let sent = t.requests();
    assert_eq!(sent.len(), 1);
    let parts = ["play_results", "影之刃零", "\"index\":39"];
    assert!(parts.iter().all(|p| sent[0].contains(p)), "{sent:?}");
    // 再打开时结果还在
    t.click("搜索");
    t.ui.click(Role::RadioButton, "YouTube");
    t.run(300);
    t.shot("results-youtube");
    t.click("按推荐");
    assert!(t.ui.find(Role::Button, "按播放量").is_some());
    let last = *t.fake.lock().unwrap().sorts.last().unwrap();
    assert_eq!(last, Some(Sort::Views));
    t.click("按播放量");
    t.click("按最新");
    assert!(t.ui.find(Role::Button, "按推荐").is_some());
}

#[test]
fn queueing_results() {
    let mut t = Test::new("queueing", status());
    t.click("搜索");
    t.ui.type_text("影之刃零");
    t.ui.key(Key::Enter);
    t.run(400);
    let row = t.ui.get(Role::Label, "影之刃零 1-1").rect();
    let first = (row.x + 10.0, row.y + 5.0);
    t.ui.move_to(first);
    t.run(200);
    t.ui.click(Role::Button, "加入播放列表");
    t.run(110);
    t.shot("flying");
    t.run(300);
    t.sent(&["enqueue", "1-1"]);
    t.click("收藏");
    t.sent(&["add_favorite", "1-1", "\"group\":\"影之刃零\""]);
    t.ui.click(Role::Button, "不感兴趣");
    t.run(150);
    t.shot("leaving");
    t.run(600);
    t.sent(&["set_disliked", "1-1", "\"on\":true"]);
    t.click("多选");
    t.ui.click_at((first.0, first.1 + 136.0));
    t.run(100);
    t.ui.click_at(first);
    t.run(200);
    assert!(t.has("已选 2 个"));
    t.shot("results-picking");
    t.click("加入播放列表");
    let sent = t.requests().join("");
    let (a, b) = (sent.find("1-4").unwrap(), sent.find("1-2").unwrap());
    assert!(a < b, "按点选的先后：{sent}");
    t.click("多选");
    t.ui.click_at(first);
    t.run(100);
    t.ui.click_at((first.0, first.1 + 136.0));
    t.run(100);
    t.click("收藏");
    let sent = t.requests().join("");
    assert_eq!(sent.matches("add_favorite").count(), 2, "{sent}");
    assert!(t.has("已选 2 个"), "收藏后还留在多选");
    t.ui.click(Role::Button, "不感兴趣");
    t.run(200);
    t.shot("leaving-many");
    t.run(600);
    let sent = t.requests().join("");
    assert_eq!(sent.matches("set_disliked").count(), 2, "{sent}");
    t.click("播放列表");
    assert!(t.has("播放列表为空"));
    t.click("关闭");
    assert!(t.has("影之刃零 1-3"), "关掉播放列表回到搜索结果");
    t.click("多选");
    t.ui.key(Key::Escape);
    t.run(200);
    assert!(t.has("搜索"), "先退出多选，不关面板");

    let mut with = status();
    with.queue = with.played.clone();
    let mut t = Test::new("queue", with);
    t.click("播放列表");
    t.click("顺序播放");
    t.sent(&["set_settings", "\"queue_shuffle\":true"]);
    assert!(t.ui.find(Role::Button, "随机播放").is_some());
    t.shot("queue");
    let song = t.ui.get(Role::Label, "Lemon").rect();
    t.ui.move_to((song.x + 20.0, song.y + 10.0));
    t.run(200);
    t.shot("queue-hover");
    t.click("取消收藏");
    t.sent(&["remove_favorites", "b4"]);
    t.fake.lock().unwrap().status.favorites.clear();
    t.run(200);
    t.click("收藏");
    t.sent(&["add_favorite", "b4", "默认收藏"]);
    t.ui.click(Role::Button, "不感兴趣");
    t.fake.lock().unwrap().status.queue.remove(1);
    t.run(150);
    t.shot("queue-leaving");
    assert!(t.has("Lemon"), "滑完才消失");
    t.run(700);
    assert!(!t.has("Lemon"));
    t.sent(&["set_disliked", "b4", "\"on\":true"]);
    let before = { status() }.played;
    t.fake.lock().unwrap().status.queue = before;
    t.run(200);
    t.ui.move_to((song.x + 21.0, song.y + 10.0));
    t.run(200);
    t.click("移出播放列表");
    t.run(400);
    t.sent(&["dequeue", "b4"]);
    t.click("多选");
    t.ui.click_at((song.x + 20.0, song.y + 10.0));
    t.run(200);
    assert!(t.has("已选 1 个"));
    t.shot("queue-select");
    t.click("移出所选视频");
    t.sent(&["dequeue", "b4"]);
    t.click("清空播放列表");
    t.sent(&["dequeue", "null"]);
    t.click("播放全部");
    t.sent(&["play_queued", "null"]);
    t.click("播放列表");
    t.ui.click_at((song.x + 20.0, song.y + 10.0));
    t.run(300);
    t.sent(&["play_queued", "b4"]);
    open_menu(&mut t, "不感兴趣列表");
    t.shot("disliked");
    t.click("取消不感兴趣");
    t.sent(&["set_disliked", "b4", "\"on\":false"]);
}

#[test]
fn collections() {
    let mut with = status();
    with.queue = with.played.clone();
    let mut t = Test::new("collections", with);
    t.click("播放列表");
    t.fake.lock().unwrap().status.queue[1] = collection();
    t.run(300);
    let notice = "已加入合集“三体有声书全集”，共 120 个视频";
    assert!(t.ui.find(Role::Status, notice).is_some());
    t.shot("collection-added");
    t.run(3000);
    let mut long = collection();
    (long.id, long.title) = ("season/8".into(), "一个名字特别长的合集".repeat(5));
    t.fake.lock().unwrap().status.queue.push(long);
    t.run(300);
    t.shot("collection-added-long");
    t.fake.lock().unwrap().status.queue.pop();
    t.run(3000);
    t.shot("collection-queue");
    let row = t.ui.get(Role::Label, "三体有声书全集").rect();
    let row = (row.x + 20.0, row.y + 10.0);
    t.ui.move_to(row);
    t.run(200);
    t.shot("collection-hover");
    for (button, parts) in [
        ("收藏", ["add_favorite", "season/7"]),
        ("播放合集", ["play_queued", "season/7"]),
    ] {
        t.click(button);
        t.sent(&parts);
    }

    t.click("播放列表");
    t.ui.click_at(row);
    t.run(400);
    assert!(
        t.has("从这里开始") && t.has("第 50 集 面壁者"),
        "直接看到要放的"
    );
    assert!(!t.has("第 2 集 面壁者"));
    t.shot("collection");
    let video = t.ui.get(Role::Label, "第 51 集 面壁者").rect();
    let video = (video.x + 20.0, video.y + 8.0);
    t.ui.move_to(video);
    t.run(200);
    t.shot("collection-video");
    t.click("视频信息");
    t.click("关闭");
    assert!(t.has("从这里开始"), "返回时还在原处");
    t.ui.move_to((video.0 + 1.0, video.1));
    t.run(200);
    t.click("收藏这个视频");
    t.sent(&["add_favorite", "v50"]);
    t.click("跳过这个视频，不再播放");
    t.sent(&["set_disliked", "v50", "\"on\":true"]);
    t.ui.click_at(video);
    t.run(300);
    t.sent(&["play_queued", "season/7", "\"video\":\"v50\""]);

    t.fake.lock().unwrap().status.collection = Some(Place {
        id: TrackId::from(&collection()),
        number: 60,
        count: 120,
        title: "三体有声书全集".into(),
    });
    t.run(200);
    t.shot("collection-player");
    assert!(t.has("LiSA · 合集 60/120"));
    t.click("播放列表");
    t.ui.click_at(row);
    t.run(400);
    assert!(t.has("第 60 集 面壁者") && !t.has("从这里开始"));
    t.click("播放");
    t.sent(&["play_queued", "season/7"]);
    t.click("播放列表");
    t.ui.click_at(row);
    t.run(400);
    t.click("移出播放列表");
    t.sent(&["dequeue", "season/7"]);
    t.fake.lock().unwrap().status.queue.remove(1);
    t.run(300);
    assert!(t.has("红莲华 (THE FIRST TAKE)"), "移出后回到播放列表");

    let mut with = status();
    with.settings.appearance = Appearance::Light;
    let mut entry = collection();
    entry.collection.as_mut().unwrap().at = 0;
    entry.collection.as_mut().unwrap().added.clear();
    with.disliked.push(entry.clone());
    with.favorites[1].track = entry;
    let mut t = Test::new("collection-favorite", with);
    t.favorites();
    t.shot("collection-favorites");
    let row = t.ui.get(Role::Label, "三体有声书全集").rect();
    t.ui.click_at((row.x + 20.0, row.y + 10.0));
    t.run(400);
    assert!(t.has("第 2 集 面壁者") && !t.has("从这里开始"));
    t.shot("collection-light");
    let video = t.ui.get(Role::Label, "第 3 集 面壁者").rect();
    t.ui.click_at((video.x + 20.0, video.y + 8.0));
    t.run(300);
    let group = "\"group\":\"日语\"";
    t.sent(&["play_favorites", "season/7", "\"video\":\"v2\"", group]);
    open_menu(&mut t, "不感兴趣列表");
    t.shot("collection-disliked");
}

#[test]
fn panels_drag_from_the_very_top() {
    let mut t = Test::new("drag", status());
    t.ui.resize(900.0, 700.0);
    t.run(200);
    t.click("搜索");
    for at in [(30.0, 8.0), (450.0, 8.0), (450.0, 34.0), (860.0, 40.0)] {
        t.ui.press_at(at);
        let moved = t.ui.move_to((at.0 + 20.0, at.1 + 10.0)).drag_window;
        let output = t.ui.release_at((at.0 + 20.0, at.1 + 10.0));
        assert!(moved || output.drag_window, "{at:?}");
    }
}

#[test]
fn tooltips_wait_and_covers_fade() {
    let mut t = Test::new("hover", status());
    let title = t.ui.get(Role::Label, "红莲华 (THE FIRST TAKE)").rect();
    t.ui.move_to((title.x + 30.0, title.y + 10.0));
    t.run(250);
    t.shot("tooltip-early");
    t.ui.move_to((200.0, 130.0));
    t.ui.advance(Duration::from_millis(16));
    t.ui.advance(Duration::from_millis(60));
    t.shot("cover-fading");
    t.run(300);
    t.shot("cover-hover");
}

#[test]
fn results_can_be_empty_or_fail() {
    for (query, text) in [("没有", "未找到相关内容"), ("断网", "网络连接失败")] {
        let mut t = Test::new("no-results", status());
        t.click("搜索");
        t.ui.type_text(query);
        t.ui.key(Key::Enter);
        t.run(400);
        assert!(t.has(text));
        assert_eq!(t.ui.find(Role::Button, "重试").is_some(), query == "断网");
    }
}

#[test]
fn searching() {
    let mut direct = status();
    direct.settings.show_results = false;
    let mut t = Test::new("search", direct);
    t.click("搜索");
    t.shot("search");
    t.ui.type_text("周杰伦");
    t.ui.key(Key::Enter);
    t.run(300);
    t.sent(&["fm", "周杰伦"]);
    assert!(!t.has("搜索历史"));
    t.click("搜索");
    t.click("lofi");
    t.sent(&["fm", "lofi"]);
    t.click("搜索");
    let remove =
        t.ui.all(Role::Button)
            .into_iter()
            .find(|b| b.name() == Some("删除记录"));
    let remove = remove.unwrap().rect();
    t.ui.click_at((remove.x + 10.0, remove.y + 10.0));
    t.run(300);
    t.sent(&["forget_searches", "起风了"]);
    t.click("清空");
    t.sent(&["forget_searches", "null"]);
}

#[test]
fn favorites() {
    let mut t = Test::new("favorites", status());
    t.favorites();
    t.shot("favorites");
    let song = t.ui.get(Role::Label, "Lemon").rect();
    let middle = (song.x + 20.0, song.y + 10.0);
    t.ui.move_to(middle);
    t.run(200);
    t.shot("favorites-hover");
    t.click("加入播放列表");
    t.sent(&["enqueue", "b4"]);
    t.click("取消收藏");
    t.run(400);
    t.sent(&["remove_favorites", "b4"]);
    assert!(t.in_favorites(), "移出时不该开始播放");

    t.ui.click_at(middle);
    t.run(300);
    t.sent(&["play_favorites", "\"group\":\"日语\"", "b4"]);

    t.favorites();
    t.click("播放全部");
    t.sent(&["play_favorites", "\"group\":null"]);

    t.favorites();
    let rename =
        t.ui.all(Role::Button)
            .into_iter()
            .find(|b| b.name() == Some("重命名分组"));
    let rename = rename.unwrap().rect();
    t.ui.click_at((rename.x + 10.0, rename.y + 10.0));
    t.run(300);
    t.ui.key(Key::SelectAll);
    t.ui.type_text("动漫");
    t.ui.key(Key::Enter);
    t.run(300);
    t.sent(&["rename_group", "日语", "动漫"]);

    t.click("多选");
    t.ui.click_at(middle);
    t.run(200);
    assert!(t.has("已选 1 个"));
    assert!(t.ui.find(Role::Button, "播放全部").is_none());
    t.shot("favorites-select");
    t.click("取消收藏所选视频");
    t.sent(&["remove_favorites", "b4"]);

    t.click("多选");
    t.ui.key(Key::Escape);
    t.run(200);
    assert!(t.in_favorites(), "先退出多选，不关面板");
    t.ui.key(Key::Escape);
    t.run(300);
    assert!(!t.in_favorites());
}

#[test]
fn details() {
    let mut t = Test::new("info", status());
    t.click("视频信息");
    t.shot("info");
    assert!(t.has("AAC · 319 kbps") && t.has("123.4万"));
    t.ui.scroll_at((200.0, 300.0), 0.0, 2000.0);
    t.run(500);
    t.shot("info-end");
    t.click("复制链接");
    t.run(200);
    t.shot("notice");
    t.click("关闭");
    assert!(!t.has("AAC · 319 kbps"));
}

fn open_menu(t: &mut Test, item: &str) {
    t.click("更多");
    if item == "设置" {
        t.shot("menu");
    }
    t.ui.click(Role::MenuItem, item);
    t.run(400);
}

#[test]
fn settings() {
    let mut t = Test::new("settings", status());
    open_menu(&mut t, "设置");
    t.shot("settings");
    t.ui.click(Role::Switch, "仅搜索音乐分区");
    t.run(300);
    t.sent(&["\"music_only\":false"]);
    t.ui.click(Role::Switch, "YouTube");
    t.run(300);
    t.sent(&["\"youtube\":false", "\"bilibili\":true"]);
    t.ui.click(Role::Switch, "Bili 直播");
    t.run(300);
    t.sent(&["\"bili_live\":false"]);
    t.ui.click(Role::Switch, "Bilibili");
    t.run(300);
    assert_eq!(t.requests().len(), 0, "不能关掉最后一个音源");
    t.ui.scroll_at((200.0, 300.0), 0.0, 2000.0);
    t.run(200);
    t.ui.click(Role::RadioButton, "浅色");
    t.run(300);
    t.sent(&["\"appearance\":\"light\""]);
    t.click("关闭");
    open_menu(&mut t, "关于");
    t.shot("about");
}

#[test]
fn logging_in_from_settings() {
    let mut t = Test::new("login", status());
    open_menu(&mut t, "设置");
    t.click("登录 Bilibili");
    t.sent(&["\"login\""]);
    t.login(Source::Bilibili, Some(LoginPhase::Expired), None);
    t.shot("login-expired");
    t.click("刷新二维码");
    t.sent(&["\"login\""]);
    t.click("关闭");
    t.sent(&["cancel_login"]);

    t.login(Source::Bilibili, None, Some("小明"));
    t.shot("settings-account");
    t.ui.hover(Role::Button, "已登录 Bilibili");
    t.run(200);
    t.shot("settings-switch");
    // 上一次登录成功的状态还在时，不能一打开就关掉
    t.login(Source::Bilibili, Some(LoginPhase::Done), Some("小明"));
    t.click("切换登录 Bilibili");
    t.sent(&["\"login\""]);
    assert!(t.has("登录 Bilibili"));
    t.click("退出登录");
    let sent = t.requests().join(" ");
    assert!(
        sent.contains("logout") && sent.contains("cancel_login"),
        "{sent}"
    );
}

#[test]
fn history() {
    let mut t = Test::new("history", status());
    t.click("不感兴趣");
    t.sent(&["set_disliked", "b2", "\"on\":true"]);
    t.click("播放历史");
    t.shot("history");
    let top = |t: &Test, name| t.ui.get(Role::Label, name).rect().y;
    let first = top(&t, "Lofi Hip Hop · Late Night Rain");
    assert!(
        first > top(&t, "红莲华 (THE FIRST TAKE)"),
        "最近播放的在上面"
    );
    let song = t.ui.get(Role::Label, "Lemon").rect();
    t.ui.move_to((song.x + 20.0, song.y + 10.0));
    t.run(200);
    t.shot("history-hover");
    t.click("取消不感兴趣");
    t.sent(&["set_disliked", "b4", "\"on\":false"]);
    assert!(t.has("播放历史"));
    t.ui.click_at((song.x + 20.0, song.y + 10.0));
    t.run(300);
    t.sent(&["play_history", "b4"]);
    t.click("播放历史");
    t.ui.move_to((song.x + 20.0, song.y + 12.0));
    t.run(200);
    t.click("从播放历史中删除");
    t.sent(&["remove_history"]);
    t.run(600);
    t.click("清空");
    t.sent(&["clear_history"]);
}

#[test]
fn timer() {
    let mut t = Test::new("timer", status());
    open_menu(&mut t, "定时暂停");
    t.shot("timer");
    t.ui.type_text("999");
    t.ui.key(Key::Enter);
    t.run(200);
    assert_eq!(t.requests().len(), 0);
    t.click("30 分钟");
    t.sent(&["timer", "30"]);
    t.fake.lock().unwrap().status.timer = Some((1200, 1800));
    t.run(300);
    t.shot("timer-running");
    t.click("取消定时");
    t.sent(&["timer", "\"minutes\":0"]);
}

#[test]
fn first_use() {
    let mut first = status();
    first.settings.onboarded = false;
    let mut t = Test::new("first", first);
    t.shot("onboarding");
    t.ui.key(Key::Escape);
    t.run(200);
    assert!(t.has("选择音源"), "还没选完不能跳过");
    t.click("下一步");
    t.shot("onboarding-login");
    assert!(t.ui.find(Role::Button, "跳过").is_some());
    t.click("登录 Bilibili");
    t.sent(&["\"login\""]);
    t.login(Source::Bilibili, Some(LoginPhase::Waiting), None);
    t.shot("login");
    t.login(Source::Bilibili, Some(LoginPhase::Scanned), None);
    t.shot("login-scanned");
    t.login(Source::Bilibili, Some(LoginPhase::Done), Some("小明"));
    t.sent(&["cancel_login"]);
    t.login(Source::Bilibili, None, Some("小明"));
    assert!(t.ui.find(Role::Button, "跳过").is_none());
    t.click("登录 YouTube");
    assert_eq!(t.requests().len(), 0, "先选浏览器");
    t.shot("login-youtube");
    t.click("使用 Firefox");
    t.sent(&["\"login\"", "youtube", "Firefox"]);
    t.login(Source::Youtube, Some(LoginPhase::Preparing), None);
    let failed = LoginPhase::Failed("未在 Firefox 中找到 YouTube 登录".into());
    t.login(Source::Youtube, Some(failed), None);
    t.shot("login-youtube-failed");
    t.click("使用 Chrome");
    t.sent(&["Chrome"]);
    t.login(Source::Youtube, Some(LoginPhase::Preparing), None);
    t.login(Source::Youtube, Some(LoginPhase::Done), Some("Chrome"));
    t.sent(&["cancel_login"]);
    t.login(Source::Youtube, None, Some("Chrome"));
    t.shot("onboarding-done");
    t.click("下一步");
    t.sent(&["\"onboarded\":true"]);
    assert!(t.has("搜索历史"));
}

#[test]
fn resizes() {
    let mut t = Test::new("resize", status());
    for (w, h) in [
        (340.0, 460.0),
        (400.0, 760.0),
        (900.0, 620.0),
        (1100.0, 1000.0),
    ] {
        t.ui.resize(w, h);
        t.run(500);
        for name in ["取消收藏", "更多", "播放列表", "静音", "暂停"] {
            let r = t.ui.get(Role::Button, name).rect();
            let inside = r.x >= 16.0 && r.x + r.w <= w - 16.0 && r.y + r.h <= h - 8.0;
            assert!(inside, "{w}×{h} 时「{name}」在 {r:?}");
        }
        t.shot(&format!("size-{w}x{h}"));
    }
    t.ui.resize(340.0, 460.0);
    open_menu(&mut t, "设置");
    t.shot("settings-small");
}

#[test]
fn follows_gtk_colors() {
    let mut t = Test::new("gtk", status());
    let corner = |t: &Test| t.ui.snapshot().pixels[40 * 800 + 400];
    let before = corner(&t);
    let css = "@define-color window_bg_color #f4eefc; @define-color window_fg_color #201a28;
        @define-color accent_bg_color #7a3fc0; @define-color accent_fg_color #ffffff;";
    fs::write(t.dir.join("gtk-4.0/gtk.css"), css).unwrap();
    t.run(900);
    assert_ne!(corner(&t), before);
    t.shot("gtk-purple");
}

#[test]
fn watching_and_saving() {
    let mut direct = status();
    direct.settings.save_directly = true;
    let mut t = Test::new("watch", direct);
    let song = "红莲华 (THE FIRST TAKE)";
    t.ui.hover(Role::Button, &format!("看视频 {song}"));
    t.run(300);
    t.shot("cover-hover");
    t.click(&format!("看视频 {song}"));
    t.sent(&["open_video"]);
    t.fake.lock().unwrap().status.video = Some(Video::Playing);
    t.run(300);
    t.ui.move_to((200.0, 500.0));
    t.run(300);
    t.shot("watching");
    t.click(&format!("关闭视频，继续听 {song}"));
    t.sent(&["close_video"]);
    t.fake.lock().unwrap().status.video = None;
    t.run(300);

    t.ui.secondary_click(Role::Button, &format!("看视频 {song}"));
    t.run(300);
    t.shot("cover-menu");
    t.ui.click(Role::MenuItem, "下载视频");
    t.run(300);
    t.sent(&["download", "b2", ".mp4"]);
    let download = |state| Download {
        track: (&track(Source::Bilibili, "b2", "", "", 1)).into(),
        part: 0,
        path: "/tmp/下载/a.mp4".into(),
        state,
    };
    t.fake.lock().unwrap().status.downloads = vec![download(DownloadState::Running(0.42))];
    t.run(300);
    t.click("更多");
    t.shot("more-menu");
    t.ui.click(Role::MenuItem, "取消下载");
    t.run(300);
    t.sent(&["cancel_download"]);
    t.fake.lock().unwrap().status.downloads = vec![download(DownloadState::Done)];
    t.run(300);
    t.shot("downloaded");

    // 没有 mpv，或者关掉之后，只剩保存的两项
    t.fake.lock().unwrap().status.has_mpv = false;
    t.run(300);
    assert!(t.ui.find(Role::Button, &format!("看视频 {song}")).is_none());
    t.click("更多");
    assert!(t.ui.find(Role::MenuItem, "看视频").is_none());
    assert!(t.ui.find(Role::MenuItem, "保存封面").is_some());
}

#[test]
fn watching_from_lists() {
    let mut t = Test::new("watch-list", status());
    t.click("播放历史");
    t.click("看视频 Lemon");
    let sent = t.requests();
    assert!(
        sent[0].contains("play_history") && sent[1].contains("open_video"),
        "{sent:?}"
    );
    t.click("搜索");
    t.ui.type_text("影之刃零");
    t.ui.key(Key::Enter);
    t.run(400);
    t.ui.hover(Role::Button, "看视频 影之刃零 1-1");
    t.run(200);
    t.shot("results-watch");
    t.click("看视频 影之刃零 1-1");
    let sent = t.requests();
    assert!(
        sent[0].contains("play_results") && sent[1].contains("open_video"),
        "{sent:?}"
    );
    // 改关键词但还没回车时，不显示上次的结果
    t.click("搜索");
    assert!(t.has("影之刃零 1-1"));
    t.ui.type_text("x");
    t.run(300);
    assert!(!t.has("影之刃零 1-1") && t.has("搜索历史"));
}

#[test]
fn danmaku_settings() {
    let mut t = Test::new("danmaku", status());
    open_menu(&mut t, "设置");
    t.ui.scroll_at((200.0, 300.0), 0.0, 420.0);
    t.run(300);
    t.shot("danmaku");
    t.ui.click(Role::RadioButton, "50%");
    t.run(300);
    t.sent(&["\"area\":50", "\"opacity\":60"]);
    t.ui.click(Role::RadioButton, "快");
    t.run(300);
    t.sent(&["\"speed\":\"high\""]);
    t.ui.click(Role::Switch, "屏蔽顶部弹幕");
    t.run(300);
    t.sent(&["\"hide_top\":false"]);
    t.ui.click(Role::Switch, "视频观看功能");
    t.run(300);
    t.sent(&["\"watch\":false"]);
    assert!(t.ui.find(Role::Switch, "显示弹幕").is_none());
}

#[test]
fn going_back_keeps_the_scroll_position() {
    let mut t = Test::new("back", status());
    t.click("搜索");
    t.ui.type_text("影之刃零");
    t.ui.key(Key::Enter);
    t.run(400);
    t.ui.scroll_at((200.0, 400.0), 0.0, 700.0);
    t.run(400);
    t.ui.hover(Role::Label, "影之刃零 1-13");
    t.run(200);
    let places = |t: &Test| -> Vec<_> {
        let names = (1..=2).flat_map(|page| (0..20).map(move |i| format!("影之刃零 {page}-{i}")));
        names
            .filter_map(|n| Some((t.ui.find(Role::Label, &n)?.rect().y.round(), n)))
            .collect()
    };
    let before = places(&t);
    assert!(!before.iter().any(|(_, n)| n == "影之刃零 1-1"), "没有滚动");
    t.click("视频信息");
    t.click("关闭");
    assert_eq!(places(&t), before);
    // 重新打开时从头开始
    t.click("关闭");
    t.click("搜索");
    assert!(t.has("影之刃零 1-1"));

    t.click("关闭");
    open_menu(&mut t, "设置");
    let top = |t: &Test| {
        t.ui.find(Role::Button, "登录 Bilibili")
            .map(|b| b.rect().y.round())
    };
    t.ui.scroll_at((200.0, 300.0), 0.0, 30.0);
    t.run(400);
    let before = top(&t);
    assert!(before.is_some());
    t.click("登录 Bilibili");
    t.click("关闭");
    assert_eq!(top(&t), before);
}

/// 直播：列表里显示人气，主界面没有进度条，也不能下载。
#[test]
fn listens_to_live_rooms() {
    let mut t = Test::new("live", status());
    t.click("搜索");
    t.ui.type_text("影之刃零");
    t.ui.key(Key::Enter);
    t.run(400);
    t.ui.click(Role::RadioButton, "Bili 直播");
    t.run(400);
    assert!(t.has("黑桐谷歌 · 人气 1.3万"));
    t.shot("live-results");
    t.ui.resize(340.0, 460.0);
    t.run(300);
    t.shot("live-results-small");
    t.ui.resize(WIDTH, HEIGHT);
    t.run(300);
    t.click("按推荐");
    assert!(t.ui.find(Role::Button, "按人气").is_some());
    let row = t.ui.get(Role::Label, "影之刃零 1-1").rect();
    t.ui.move_to((row.x + 10.0, row.y + 5.0));
    t.run(300);
    t.click("视频信息");
    assert!(t.has("开播时间") && t.has("主播") && !t.has("时长"));
    t.shot("live-info");
    t.click("关闭");
    t.ui.key(Key::Escape);
    t.run(400);

    assert!(t.ui.find(Role::Slider, "播放进度").is_some());
    {
        let status = &mut t.fake.lock().unwrap().status;
        status.track = Some(found(Source::BiliLive, 1, 1));
        (status.position, status.duration) = (54.0, 0.0);
    }
    t.run(400);
    t.shot("live-player");
    assert!(t.has("直播中"), "没有显示直播中");
    assert!(t.has("已听 00:54"), "没有显示时长");
    assert!(t.ui.find(Role::Slider, "播放进度").is_none());
    t.shot("live-player");
    {
        let status = &mut t.fake.lock().unwrap().status;
        status.playback = Playback::Paused;
        status.error = Some(videofm_core::protocol::OFFLINE.into());
        status.position = 0.0;
    }
    t.run(400);
    t.shot("live-offline");
    assert!(t.has("Bili 直播 · 未开播"));
    assert!(!t.has("直播间未开播"), "不弹通知");
    {
        let status = &mut t.fake.lock().unwrap().status;
        status.playback = Playback::Playing;
        status.error = None;
    }
    t.run(400);
    assert!(t.has("Bili 直播") && !t.has("未开播"));
    t.ui.secondary_click(Role::Button, "看直播 影之刃零 1-1");
    t.run(300);
    assert!(t.ui.find(Role::MenuItem, "下载视频").is_none());
    assert!(t.ui.find(Role::MenuItem, "看直播").is_some());
}
