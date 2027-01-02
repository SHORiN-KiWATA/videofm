//! 命令行。

use std::io::{self, Write};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use qrcode::QrCode;
use qrcode::render::unicode::Dense1x2;
use serde_json::{Map, Value, json};
use videofm_core::files;
use videofm_core::protocol::{
    DownloadState, LoginPhase, Mode, Playback, Request, Response, Status, TrackId, display,
};
use videofm_core::{EndBehavior, FavMode, Settings, Sort, Source, Track, format_date, format_time};
use videofm_ipc::Connection;

use crate::paths::Paths;
use crate::service;

const GUIDE: &str = include_str!("guide.md");
const HELP: &str = "\
听视频不啦（videofm）：Bilibili、YouTube 和 Bilibili 直播的音频播放器

用法：videofm <命令> [--json] [--no-wait] [--limit <条数>]

  gui              打开界面
  fm [关键词]      开始随机 FM
  search <关键词>  列出搜索结果；加 --play <编号> 从该结果开始播放，
                   加 --queue <编号,编号> 加入播放列表，加 --sort views 按播放量、newest 按最新排序，
                   加 --live 列出正在直播的直播间
  queue [play|remove|fav|dislike <编号>|clear]
                   查看播放列表，播放、移出、收藏其中一个或标记为不感兴趣，或清空；
                   视频属于合集时以整个合集加入，queue show <编号> 列出里面的视频，
                   queue play <编号> <第几个> 从其中一个开始播放
  status           查看播放状态
  play / pause / toggle / next / prev
  seek <位置>      90、1:30、+15、-15
  volume [音量]    0 到 100、+10、-10
  mute             静音或取消静音
  timer <分钟>     定时暂停，0 为取消
  info             查看当前视频的信息和简介
  video [close]    用 mpv 看当前视频；close 关闭视频，接着听
  download [文件]  下载当前视频，默认保存到下载目录
  fav              收藏或取消收藏当前歌曲
  favs [play|show|remove|rename]
  dislike          不感兴趣：换下一首，以后不再播放
  disliked [remove <编号>]
                   查看不感兴趣列表，或取消其中一个
  played [play <编号>|remove <编号>|clear]
                   查看播放历史、从历史播放或清空
  history [clear]  查看或清空搜索历史
  set [名称 值]    查看或修改设置
  login / logout   扫码登录或退出 Bilibili 账号
  login youtube [浏览器]
                   使用浏览器里的 YouTube 登录；logout youtube 退出
  quit             停止播放，退出后台并关闭窗口
  guide            查看供 AI Agent 使用的完整说明
";

const WAIT: Duration = Duration::from_secs(30);

pub enum Failure {
    Usage(String),
    Failed(String),
}

impl From<io::Error> for Failure {
    fn from(e: io::Error) -> Self {
        Failure::Failed(e.to_string())
    }
}

type Outcome<T = ()> = Result<T, Failure>;

fn qr(text: &str) -> Outcome<String> {
    let code = QrCode::new(text).map_err(|e| Failure::Failed(e.to_string()))?;
    let mut image = code.render::<Dense1x2>();
    // 多数终端是深色背景，反过来画才扫得出来
    let image = image
        .dark_color(Dense1x2::Light)
        .light_color(Dense1x2::Dark);
    Ok(image.build())
}

fn usage<T>(message: impl Into<String>) -> Outcome<T> {
    Err(Failure::Usage(message.into()))
}

struct Cli {
    paths: Paths,
    json: bool,
    wait: bool,
    /// 列表最多输出多少条。
    limit: usize,
}

const LIMIT: usize = 20;

pub fn run(args: Vec<String>) -> Outcome {
    let (mut json, mut wait, mut literal, mut limit) = (false, true, false, LIMIT);
    let mut words = Vec::new();
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            _ if literal => words.push(arg),
            "--" => literal = true,
            "--json" => json = true,
            "--no-wait" => wait = false,
            "--limit" => match args.next().and_then(|n| n.parse().ok()) {
                Some(count) => limit = count,
                None => return usage("--limit 后应为条数"),
            },
            _ => words.push(arg),
        }
    }
    let words: Vec<&str> = words.iter().map(String::as_str).collect();
    let Some((&command, rest)) = words.split_first() else {
        return print(HELP);
    };
    let cli = Cli {
        paths: Paths::new()?,
        json,
        wait,
        limit,
    };
    match (command, rest) {
        ("help" | "-h" | "--help", _) => print(HELP),
        ("guide" | "--guide", _) => print(GUIDE),
        ("-V" | "--version", _) => print(concat!("videofm ", env!("CARGO_PKG_VERSION"), "\n")),
        ("daemon", []) => Ok(service::run(&cli.paths)?),
        ("gui", []) => gui(cli.paths),
        ("fm", words) => {
            if let Some(option) = words.iter().find(|w| w.starts_with("--") && !literal) {
                return usage(format!("未知选项：{option}"));
            }
            cli.play(Request::Fm {
                query: words.join(" "),
            })
        }
        ("search", words) => cli.search(words),
        ("status", []) => cli.status(),
        ("play", []) => cli.play(Request::Play),
        ("next", []) => cli.play(Request::Next),
        ("prev", []) => cli.play(Request::Prev),
        ("pause", []) => cli.act(Request::Pause, playback),
        ("toggle", []) => cli.act(Request::Toggle, playback),
        ("seek", [to]) => cli.seek(to),
        ("volume", []) => cli.current(&["volume", "muted"]),
        ("volume", [to]) => cli.volume(to),
        ("mute", []) => cli.change(&["volume", "muted"], |s| s.muted = !s.muted),
        ("timer", [minutes]) => match minutes.parse() {
            Ok(minutes) => cli.act(Request::Timer { minutes }, |s| match s.timer {
                Some((left, _)) => (
                    format!("{} 后暂停", format_time(left)),
                    json!({ "timer": left }),
                ),
                None => ("已取消定时".into(), json!({ "timer": null })),
            }),
            Err(_) => usage("请输入定时的分钟数"),
        },
        ("info", []) => cli.info(),
        ("video", []) => cli.act(Request::OpenVideo { display: display() }, |_| {
            done("正在打开视频")
        }),
        ("video", ["close"]) => cli.act(Request::CloseVideo, playback),
        ("download", []) => cli.download(None),
        ("download", [path]) => cli.download(Some(path)),
        ("fav", []) => cli.act(Request::ToggleFavorite, |s| {
            let text = if s.favorite {
                "已收藏"
            } else {
                "已取消收藏"
            };
            (text.into(), json!({ "favorite": s.favorite }))
        }),
        ("favs", rest) => cli.favorites(rest),
        ("dislike", []) => cli.dislike(),
        ("disliked", rest) => cli.disliked(rest),
        ("queue", rest) => cli.queue(rest),
        ("played", []) => cli.played(),
        ("played", ["clear"]) => cli.act(Request::ClearHistory, |_| done("已清空")),
        ("played", ["remove", number]) => cli.remove_history(number),
        ("played", ["play", number]) => cli.play_history(number),
        ("login", [] | ["bilibili"]) => cli.login(Source::Bilibili, None),
        ("login", ["youtube"]) => cli.login(Source::Youtube, None),
        ("login", ["youtube", browser]) => cli.login(Source::Youtube, Some(browser)),
        ("logout", []) => cli.logout(Source::Bilibili),
        ("logout", [source]) => match *source {
            "bilibili" => cli.logout(Source::Bilibili),
            "youtube" => cli.logout(Source::Youtube),
            _ => usage("音源应为 bilibili 或 youtube"),
        },
        ("history", []) => cli.history(),
        ("history", ["clear"]) => {
            cli.act(Request::ForgetSearches { query: None }, |_| done("已清空"))
        }
        ("set", rest) => cli.set(rest),
        ("quit", []) => cli.quit(),
        _ => usage(format!("未知命令：{}", words.join(" "))),
    }
}

fn gui(paths: Paths) -> Outcome {
    let (covers, config) = (paths.covers(), paths.user_config.clone());
    let connect = move || service::connect(&paths);
    videofm_gui::run(Arc::new(connect), covers, config).map_err(Failure::Failed)
}

/// 输出到已经关闭的管道（例如 `| head`）时不报错。
fn print(text: &str) -> Outcome {
    match io::stdout().write_all(text.as_bytes()) {
        Err(e) if e.kind() != io::ErrorKind::BrokenPipe => Err(e.into()),
        _ => Ok(()),
    }
}

impl Cli {
    fn ask(&self, connection: &mut Connection, request: &Request) -> Outcome<Status> {
        match connection.request(request)? {
            Response::Ok(status) => Ok(*status),
            Response::Error(e) => Err(Failure::Failed(e)),
            Response::Details(_) | Response::Results(_) => {
                Err(Failure::Failed("后台返回了无效数据".into()))
            }
        }
    }

    /// 执行后只说明结果，`tell` 给出文字和 JSON 两种写法。
    fn act(&self, request: Request, tell: impl FnOnce(&Status) -> (String, Value)) -> Outcome {
        let status = self.ask(&mut service::connect(&self.paths)?, &request)?;
        self.tell(tell(&status))
    }

    fn tell(&self, (text, value): (String, Value)) -> Outcome {
        match self.json {
            true => self.print_json(&value),
            false => print(&format!("{text}\n")),
        }
    }

    /// 执行之后等到出声，这样能马上告诉对方放的是什么。
    fn play(&self, request: Request) -> Outcome {
        let mut connection = service::connect(&self.paths)?;
        let mut status = self.ask(&mut connection, &request)?;
        let opening = self.wait && matches!(request, Request::PlayResults { .. });
        let end = Instant::now() + WAIT;
        while self.wait && status.playback == Playback::Loading {
            if Instant::now() > end {
                return Err(Failure::Failed("30 秒内未能开始播放，后台仍在尝试".into()));
            }
            thread::sleep(Duration::from_millis(50));
            status = self.ask(&mut connection, &Request::Status)?;
        }
        while opening && status.gathering && Instant::now() < end {
            thread::sleep(Duration::from_millis(50));
            status = self.ask(&mut connection, &Request::Status)?;
        }
        if status.playback == Playback::Stopped {
            return Err(Failure::Failed(
                status.error.unwrap_or_else(|| "没有可以播放的歌曲".into()),
            ));
        }
        // 例如直播间没有开播，会停在原处
        if let (Playback::Paused, Some(error)) = (status.playback, &status.error) {
            return Err(Failure::Failed(error.clone()));
        }
        let (state, mut value) = playback(&status);
        let Some(track) = &status.track else {
            return self.tell((state, value));
        };
        value["title"] = json!(track.title);
        value["artist"] = json!(track.artist);
        let mut text = format!("{state}：{} · {}", track.title, track.artist);
        if let Some(place) = &status.collection {
            let (number, count) = (place.number, place.count);
            text += &format!("\n合集：{}，第 {number}/{count} 个", place.title);
        }
        self.tell((text, value))
    }

    fn show(&self, status: &Status) -> Outcome {
        if self.json {
            self.print_json(&summary(status))
        } else {
            print(&describe(status))
        }
    }

    fn print_json(&self, value: &impl serde::Serialize) -> Outcome {
        let text = serde_json::to_string(value).map_err(io::Error::from)?;
        print(&format!("{text}\n"))
    }

    /// 只是查看时不启动后台。
    fn status(&self) -> Outcome {
        match Connection::open(&self.paths.socket()) {
            Ok(mut connection) => {
                let status = self.ask(&mut connection, &Request::Status)?;
                self.show(&status)
            }
            Err(_) if self.json => print("{\"playback\":\"stopped\"}\n"),
            Err(_) => print("当前没有播放\n"),
        }
    }

    fn quit(&self) -> Outcome {
        service::quit(&self.paths)?;
        if self.json {
            print("{}\n")
        } else {
            print("已退出\n")
        }
    }

    fn seek(&self, to: &str) -> Outcome {
        let (sign, text) = split_sign(to);
        let Some(seconds) = parse_time(text) else {
            return usage("位置格式应为 90、1:30、+15 或 -15");
        };
        let mut connection = service::connect(&self.paths)?;
        let now = match sign {
            0 => 0.0,
            _ => self.ask(&mut connection, &Request::Status)?.position,
        };
        let seconds = if sign < 0 {
            now - seconds
        } else {
            now + seconds
        };
        let status = self.ask(&mut connection, &Request::Seek { seconds })?;
        let at = status.position as u32;
        self.tell((
            format!("已跳到 {}", format_time(at)),
            json!({ "position": at }),
        ))
    }

    fn dislike(&self) -> Outcome {
        let mut connection = service::connect(&self.paths)?;
        let Some(track) = self.ask(&mut connection, &Request::Status)?.track else {
            return Err(Failure::Failed("当前没有播放歌曲".into()));
        };
        self.play(Request::SetDisliked { track, on: true })
    }

    /// 列出歌曲，只给挑选时用得上的几项。
    fn list<'a>(&self, tracks: impl ExactSizeIterator<Item = &'a Track>, none: &str) -> Outcome {
        let total = tracks.len();
        let shown = tracks.take(self.limit).enumerate();
        if self.json {
            let list: Vec<Value> = shown.map(|(i, t)| brief(i + 1, t)).collect();
            return self.print_json(&list);
        }
        if total == 0 {
            return print(&format!("{none}\n"));
        }
        let mut text: String = shown.map(|(i, t)| line(i + 1, t, "")).collect();
        if total > self.limit {
            text += &format!("共 {total} 条，加 --limit {total} 查看全部\n");
        }
        print(&text)
    }

    fn disliked(&self, args: &[&str]) -> Outcome {
        let mut connection = service::connect(&self.paths)?;
        let list = self.ask(&mut connection, &Request::Status)?.disliked;
        match args {
            [] => self.list(list.iter().rev(), "暂无不感兴趣的视频"),
            ["remove", number] => {
                let track = pick(list.iter().rev(), number)?.clone();
                self.ask(&mut connection, &Request::SetDisliked { track, on: false })?;
                self.tell(done("已取消不感兴趣"))
            }
            _ => usage("disliked 的参数无效"),
        }
    }

    fn queue(&self, args: &[&str]) -> Outcome {
        let mut connection = service::connect(&self.paths)?;
        let list = self.ask(&mut connection, &Request::Status)?.queue;
        match args {
            [] => self.list(list.iter(), "播放列表为空"),
            ["clear"] => self.act(Request::Dequeue { track: None }, |_| done("已清空")),
            ["show", number] => {
                let videos = self.videos(&mut connection, pick(list.iter(), number)?)?;
                self.list(videos.iter(), "")
            }
            ["play", number] => self.play(Request::PlayQueued {
                track: Some(pick(list.iter(), number)?.into()),
                video: None,
            }),
            ["play", number, video] => {
                let entry = pick(list.iter(), number)?;
                let videos = self.videos(&mut connection, entry)?;
                self.play(Request::PlayQueued {
                    track: Some(entry.into()),
                    video: Some(pick(videos.iter(), video)?.id.clone()),
                })
            }
            ["fav", number] => {
                let track = pick(list.iter(), number)?.clone();
                let group = "默认收藏".into();
                self.act(Request::AddFavorite { track, group }, |_| done("已收藏"))
            }
            ["dislike", number] => {
                let track = pick(list.iter(), number)?.clone();
                let request = Request::SetDisliked { track, on: true };
                self.act(request, |_| done("已标记为不感兴趣"))
            }
            ["remove", number] => {
                let track = Some(pick(list.iter(), number)?.into());
                self.act(Request::Dequeue { track }, |_| done("已移出播放列表"))
            }
            _ => usage("queue 的参数无效"),
        }
    }

    /// 一个合集里的全部视频。
    fn videos(&self, connection: &mut Connection, entry: &Track) -> Outcome<Vec<Track>> {
        if entry.collection.is_none() {
            return usage(format!("“{}”不是合集", entry.title));
        }
        let track = entry.into();
        match connection.request(&Request::Collection { track })? {
            Response::Results(videos) => Ok(videos),
            Response::Error(e) => Err(Failure::Failed(e)),
            _ => Err(Failure::Failed("后台返回了无效数据".into())),
        }
    }

    /// 列出各音源的第一页，或者播放、排队其中几个。
    fn search(&self, words: &[&str]) -> Outcome {
        let (mut play, mut queue, mut sort, mut rest) = (None, None, None, Vec::new());
        let mut live = false;
        let mut words = words.iter();
        while let Some(&word) = words.next() {
            match word {
                "--play" => play = words.next().copied().or(Some("")),
                "--queue" => queue = words.next().copied().or(Some("")),
                "--sort" => sort = Some(read_sort(words.next().copied().unwrap_or_default())?),
                "--live" => live = true,
                _ => rest.push(word),
            }
        }
        let words = rest;
        if words.is_empty() {
            return usage("请输入关键词");
        }
        let query = words.join(" ");
        let mut connection = service::connect(&self.paths)?;
        let before = self.ask(&mut connection, &Request::Status)?;
        let settings = before.settings;
        let mut lists = Vec::new();
        let mut sources = settings.sources();
        // 直播单独列出，不和视频混在一起
        if live || sources == [Source::BiliLive] {
            sources = vec![Source::BiliLive];
        } else {
            sources.retain(|s| !s.is_live());
        }
        for source in sources {
            let request = Request::Search {
                query: query.clone(),
                source,
                page: 1,
                sort,
            };
            match connection.request(&request)? {
                Response::Results(list) => lists.push(list.into_iter()),
                Response::Error(e) => eprintln!("{e}"),
                _ => return Err(Failure::Failed("后台返回了无效数据".into())),
            }
        }
        // 两个音源交替排列，前几条就能看到两边最靠前的结果
        let mut tracks = Vec::new();
        loop {
            let before = tracks.len();
            tracks.extend(lists.iter_mut().filter_map(Iterator::next));
            if tracks.len() == before {
                break;
            }
        }
        if let Some(numbers) = queue {
            let chosen = numbers
                .split(',')
                .map(|n| pick(tracks.iter(), n.trim()).cloned());
            let tracks = chosen.collect::<Outcome<Vec<_>>>()?;
            let request = Request::Enqueue {
                tracks: tracks.clone(),
            };
            let mut status = self.ask(&mut connection, &request)?;
            let end = Instant::now() + WAIT;
            while self.wait && status.gathering && Instant::now() < end {
                thread::sleep(Duration::from_millis(50));
                status = self.ask(&mut connection, &Request::Status)?;
            }
            if let Some(error) = status.error.filter(|e| Some(e) != before.error.as_ref()) {
                eprintln!("{error}");
            }
            let count = status.queue.len();
            let mut text = format!("已加入播放列表，共 {count} 项待播放");
            for entry in status.queue.iter().filter(|t| t.collection.is_some()) {
                if tracks.iter().any(|t| entry.stands_for(t.source, &t.id)) {
                    text += &format!("\n整个合集一起加入：{}", entry.title);
                }
            }
            return self.tell((text, json!({ "queued": count })));
        }
        if let Some(number) = play {
            pick(tracks.iter(), number)?;
            let index = number.parse::<usize>().unwrap_or(1) - 1;
            return self.play(Request::PlayResults {
                query,
                tracks,
                index,
            });
        }
        if tracks.is_empty() {
            return Err(Failure::Failed("未找到相关内容".into()));
        }
        self.list(tracks.iter(), "")
    }

    fn download(&self, path: Option<&str>) -> Outcome {
        let mut connection = service::connect(&self.paths)?;
        let status = self.ask(&mut connection, &Request::Status)?;
        let Some(track) = status.track else {
            return Err(Failure::Failed("当前没有播放内容".into()));
        };
        let path = match path {
            Some(path) => std::path::absolute(path)?,
            None => {
                let part = status.part.as_ref().map(|p| p.title.as_str());
                let folder = files::downloads(&self.paths.user_config);
                files::unused(&folder, &files::stem(&track, part), "mp4")
            }
        };
        let request = Request::Download {
            track,
            path: path.clone(),
        };
        let mut status = self.ask(&mut connection, &request)?;
        let mut shown = 0;
        loop {
            if !self.wait {
                break;
            }
            let job = status.downloads.iter().rfind(|d| d.path == path);
            match job.map(|d| &d.state) {
                Some(DownloadState::Running(done)) => {
                    let percent = (done * 100.0) as u32;
                    if percent >= shown + 10 {
                        shown = percent;
                        eprintln!("已下载 {percent}%");
                    }
                }
                Some(DownloadState::Done) => break,
                Some(DownloadState::Failed(e)) => return Err(Failure::Failed(e.clone())),
                None => return Err(Failure::Failed("下载已取消".into())),
            }
            thread::sleep(Duration::from_millis(200));
            status = self.ask(&mut connection, &Request::Status)?;
        }
        let text = if self.wait {
            "已保存到"
        } else {
            "正在下载到"
        };
        match self.json {
            true => self.print_json(&json!({ "path": path })),
            false => print(&format!("{text} {}\n", path.display())),
        }
    }

    fn played(&self) -> Outcome {
        let mut connection = service::connect(&self.paths)?;
        let status = self.ask(&mut connection, &Request::Status)?;
        self.list(status.played.iter().rev(), "暂无播放历史")
    }

    fn play_history(&self, number: &str) -> Outcome {
        let played = (self.ask(&mut service::connect(&self.paths)?, &Request::Status)?).played;
        let track = pick(played.iter().rev(), number)?;
        self.play(Request::PlayHistory {
            track: track.into(),
        })
    }

    fn remove_history(&self, number: &str) -> Outcome {
        let played = (self.ask(&mut service::connect(&self.paths)?, &Request::Status)?).played;
        let track = pick(played.iter().rev(), number)?;
        let request = Request::RemoveHistory {
            track: track.into(),
        };
        self.act(request, |_| (format!("已删除：{}", track.title), json!({})))
    }

    fn logout(&self, source: Source) -> Outcome {
        self.ask(
            &mut service::connect(&self.paths)?,
            &Request::Logout { source },
        )?;
        print(if self.json {
            "{}\n"
        } else {
            "已退出登录\n"
        })
    }

    /// Bilibili 在终端里显示二维码，等到登录成功。YouTube 没有指定浏览器时列出可选的。
    fn login(&self, source: Source, browser: Option<&str>) -> Outcome {
        let mut connection = service::connect(&self.paths)?;
        let mut browser = browser.map(str::to_owned);
        if source == Source::Youtube {
            let list = self.ask(&mut connection, &Request::Status)?.browsers;
            let wanted = browser.unwrap_or_default();
            browser = list
                .iter()
                .find(|b| b.eq_ignore_ascii_case(&wanted))
                .cloned();
            if browser.is_none() {
                return usage(format!(
                    "请先在浏览器中登录 YouTube，再指定该浏览器，例如 videofm login youtube firefox\n可选：{}",
                    list.join("、")
                ));
            }
        }
        let mut status = self.ask(&mut connection, &Request::Login { source, browser })?;
        let mut shown = LoginPhase::Preparing;
        let result = loop {
            let Some(login) = status.login.take() else {
                break Err("登录已取消".to_owned());
            };
            if login.phase != shown {
                match &login.phase {
                    LoginPhase::Waiting if shown == LoginPhase::Preparing => {
                        eprintln!("{}\n请使用 Bilibili 手机客户端扫码", qr(&login.url)?);
                    }
                    LoginPhase::Scanned => eprintln!("扫码成功，请在手机上确认登录"),
                    LoginPhase::Expired => {
                        break Err("二维码已过期，请重新执行 videofm login".into());
                    }
                    LoginPhase::Failed(reason) => break Err(reason.clone()),
                    LoginPhase::Done => {
                        break Ok(status.account(source).unwrap_or_default().to_owned());
                    }
                    _ => {}
                }
                shown = login.phase;
            }
            thread::sleep(Duration::from_millis(300));
            status = self.ask(&mut connection, &Request::Status)?;
        };
        self.ask(&mut connection, &Request::CancelLogin)?;
        match result {
            Ok(name) if self.json => self.print_json(&json!({ "account": name })),
            Ok(name) => print(&format!("已登录：{name}\n")),
            Err(e) => Err(Failure::Failed(e)),
        }
    }

    fn history(&self) -> Outcome {
        let mut connection = service::connect(&self.paths)?;
        let searches = self.ask(&mut connection, &Request::Status)?.searches;
        if self.json {
            self.print_json(&searches)
        } else if searches.is_empty() {
            print("暂无搜索历史\n")
        } else {
            print(&format!("{}\n", searches.join("\n")))
        }
    }

    /// 修改设置，只输出 `names` 这几项。
    fn change(&self, names: &[&str], change: impl FnOnce(&mut Settings)) -> Outcome {
        let mut connection = service::connect(&self.paths)?;
        let mut settings = self.ask(&mut connection, &Request::Status)?.settings;
        change(&mut settings);
        let status = self.ask(&mut connection, &Request::SetSettings { settings })?;
        self.show_settings(&status.settings, names)
    }

    fn current(&self, names: &[&str]) -> Outcome {
        let settings = self
            .ask(&mut service::connect(&self.paths)?, &Request::Status)?
            .settings;
        self.show_settings(&settings, names)
    }

    fn volume(&self, to: &str) -> Outcome {
        let (sign, text) = split_sign(to);
        let Ok(amount) = text.parse::<i32>() else {
            return usage("音量格式应为 0 到 100，或 +10、-10");
        };
        if !(0..=100).contains(&amount) {
            return usage("音量应在 0 到 100 之间");
        }
        self.change(&["volume"], |s| {
            let now = i32::from(s.volume);
            let volume = if sign == 0 {
                amount
            } else {
                now + sign * amount
            };
            s.volume = volume.clamp(0, 100) as u8;
            s.muted = false;
        })
    }

    fn set(&self, args: &[&str]) -> Outcome {
        match args {
            [] => self.current(&[]),
            ["source", names] => {
                let sources = read_sources(names)?;
                self.change(&["source"], |s| {
                    for source in Source::ALL {
                        s.set_source(source, sources.contains(&source));
                    }
                })
            }
            ["end", "loop"] => self.change(&["end"], |s| s.end_behavior = EndBehavior::Loop),
            ["end", "pause"] => self.change(&["end"], |s| s.end_behavior = EndBehavior::Pause),
            ["watch", "on"] => self.change(&["watch"], |s| s.watch = true),
            ["watch", "off"] => self.change(&["watch"], |s| s.watch = false),
            ["danmaku", "on"] => self.change(&["danmaku"], |s| s.danmaku.on = true),
            ["danmaku", "off"] => self.change(&["danmaku"], |s| s.danmaku.on = false),
            ["music", "on"] => self.change(&["music"], |s| s.music_only = true),
            ["music", "off"] => self.change(&["music"], |s| s.music_only = false),
            ["sort", sort] => {
                let sort = read_sort(sort)?;
                self.change(&["sort"], |s| s.sort = sort)
            }
            ["results", "on"] => self.change(&["results"], |s| s.show_results = true),
            ["results", "off"] => self.change(&["results"], |s| s.show_results = false),
            ["favs", "loop"] => self.change(&["favs"], |s| s.fav_mode = FavMode::Loop),
            ["favs", "sequential"] => self.change(&["favs"], |s| s.fav_mode = FavMode::Sequential),
            ["queue", "sequential"] => self.change(&["queue"], |s| s.queue_shuffle = false),
            ["queue", "shuffle"] => self.change(&["queue"], |s| s.queue_shuffle = true),
            _ => usage(
                "设置名称或值无效，可用名称为 source、end、favs、queue、results、sort、music、watch 和 danmaku",
            ),
        }
    }

    /// 名称和值与 `set` 命令的写法一致。`names` 为空时输出全部。
    fn show_settings(&self, s: &Settings, names: &[&str]) -> Outcome {
        let on = |on| json!(if on { "on" } else { "off" });
        let chosen = SOURCES.iter().filter(|(_, source)| s.has_source(*source));
        let source = chosen.map(|(name, _)| *name).collect::<Vec<_>>().join(",");
        let all = [
            ("volume", json!(s.volume)),
            ("muted", json!(s.muted)),
            ("source", json!(source)),
            ("end", json!(s.end_behavior)),
            ("favs", json!(s.fav_mode)),
            (
                "queue",
                json!(if s.queue_shuffle {
                    "shuffle"
                } else {
                    "sequential"
                }),
            ),
            ("results", on(s.show_results)),
            ("sort", json!(s.sort)),
            ("music", on(s.music_only)),
            ("watch", on(s.watch)),
            ("danmaku", on(s.danmaku.on)),
        ];
        let chosen = all.into_iter();
        let chosen = chosen.filter(|(name, _)| names.is_empty() || names.contains(name));
        if self.json {
            let map: Map<String, Value> = chosen.map(|(k, v)| (k.to_owned(), v)).collect();
            return self.print_json(&map);
        }
        let lines = chosen.map(|(k, v)| match v.as_str() {
            Some(text) => format!("{k} {text}\n"),
            None => format!("{k} {v}\n"),
        });
        print(&lines.collect::<String>())
    }

    fn info(&self) -> Outcome {
        let mut connection = service::connect(&self.paths)?;
        let status = self.ask(&mut connection, &Request::Status)?;
        let Some(track) = status.track else {
            return Err(Failure::Failed("当前没有播放歌曲".into()));
        };
        let request = Request::Describe {
            track: track.clone(),
        };
        let details = match connection.request(&request)? {
            Response::Details(details) => details,
            Response::Error(e) => return Err(Failure::Failed(e)),
            _ => return Err(Failure::Failed("后台返回了无效数据".into())),
        };
        let published = details.published.and_then(format_date);
        if self.json {
            return self.print_json(&json!({
                "title": track.title,
                "artist": track.artist,
                "source": track.source,
                "duration": track.duration,
                "views": details.views,
                "published": published,
                "quality": details.quality,
                "url": track.url,
                "description": details.description,
            }));
        }
        let live = track.is_live();
        let views = details.views.map(|n| match live {
            true => format!(" · 人气 {n}"),
            false => format!(" · {n} 次播放"),
        });
        let views = views.unwrap_or_default();
        let published = published.map(|date| match live {
            true => format!(" · {date} 开播"),
            false => format!(" · {date} 发布"),
        });
        let published = published.unwrap_or_default();
        print(&format!(
            "{}\n{} · {} · {} · {}{}{}\n{}\n\n{}\n",
            track.title,
            track.artist,
            track.source.label(),
            track.length(),
            details.quality,
            views,
            published,
            track.url,
            if details.description.is_empty() {
                "暂无视频简介"
            } else {
                &details.description
            },
        ))
    }

    fn favorites(&self, args: &[&str]) -> Outcome {
        let mut connection = service::connect(&self.paths)?;
        let list = self.ask(&mut connection, &Request::Status)?.favorites;
        let pick = |text: &str| -> Outcome<TrackId> {
            let index = text.parse::<usize>().ok().and_then(|n| n.checked_sub(1));
            match index.and_then(|i| list.get(i)) {
                Some(favorite) => Ok(TrackId::from(&favorite.track)),
                None => Err(Failure::Failed(format!("未找到编号为 {text} 的收藏"))),
            }
        };
        match args {
            [] if self.json => {
                let list = list.iter().take(self.limit).enumerate().map(|(i, f)| {
                    let mut value = brief(i + 1, &f.track);
                    value["group"] = json!(f.group);
                    value
                });
                self.print_json(&list.collect::<Vec<_>>())
            }
            [] if list.is_empty() => print("暂无收藏\n"),
            [] => {
                let shown = list.iter().take(self.limit).enumerate();
                let mut text: String = shown
                    .map(|(i, f)| line(i + 1, &f.track, &format!("[{}] ", f.group)))
                    .collect();
                if list.len() > self.limit {
                    text += &format!("共 {0} 条，加 --limit {0} 查看全部\n", list.len());
                }
                print(&text)
            }
            ["show", number] => {
                let id = pick(number)?;
                let entry = list.iter().find(|f| TrackId::from(&f.track) == id);
                let entry = entry.expect("刚从列表里取出来的");
                let videos = self.videos(&mut connection, &entry.track)?;
                self.list(videos.iter(), "")
            }
            ["play"] => self.play(Request::PlayFavorites {
                group: None,
                track: None,
                video: None,
            }),
            ["play", "-g", group] => self.play(Request::PlayFavorites {
                group: Some((*group).into()),
                track: None,
                video: None,
            }),
            ["play", number] => self.play(Request::PlayFavorites {
                group: None,
                track: Some(pick(number)?),
                video: None,
            }),
            ["remove", numbers @ ..] if !numbers.is_empty() => {
                let tracks = numbers
                    .iter()
                    .map(|n| pick(n))
                    .collect::<Outcome<Vec<_>>>()?;
                let count = tracks.len();
                self.ask(&mut connection, &Request::RemoveFavorites { tracks })?;
                if self.json {
                    print("{}\n")
                } else {
                    print(&format!("已取消收藏 {count} 首\n"))
                }
            }
            ["rename", from, to] => {
                let (from, to) = ((*from).to_owned(), (*to).to_owned());
                self.ask(&mut connection, &Request::RenameGroup { from, to })?;
                if self.json {
                    print("{}\n")
                } else {
                    print("已重命名\n")
                }
            }
            _ => usage("favs 的参数无效"),
        }
    }
}

fn done(text: &str) -> (String, Value) {
    (text.into(), json!({}))
}

fn read_sort(text: &str) -> Outcome<Sort> {
    match text {
        "recommended" => Ok(Sort::Recommended),
        "views" => Ok(Sort::Views),
        "newest" => Ok(Sort::Newest),
        _ => usage("排序方式应为 recommended、views 或 newest"),
    }
}

/// 列表里编号为 `number` 的一个，从 1 开始。
fn pick<'a>(mut list: impl Iterator<Item = &'a Track>, number: &str) -> Outcome<&'a Track> {
    let index = number.parse::<usize>().ok().and_then(|n| n.checked_sub(1));
    match index.and_then(|i| list.nth(i)) {
        Some(track) => Ok(track),
        None => usage(format!("编号无效：{number}")),
    }
}

const SOURCES: [(&str, Source); 3] = [
    ("bilibili", Source::Bilibili),
    ("youtube", Source::Youtube),
    ("live", Source::BiliLive),
];

/// 逗号分隔的音源，`both` 为两个视频音源。
fn read_sources(text: &str) -> Outcome<Vec<Source>> {
    if text == "both" {
        return Ok(vec![Source::Bilibili, Source::Youtube]);
    }
    let find = |name: &str| SOURCES.iter().find(|(n, _)| *n == name.trim());
    let sources: Option<Vec<_>> = (text.split(','))
        .map(|name| find(name).map(|(_, source)| *source))
        .collect();
    match sources {
        Some(sources) => Ok(sources),
        None => usage("音源可选 bilibili、youtube 和 live，多个用逗号分隔"),
    }
}

fn brief(number: usize, t: &Track) -> Value {
    let mut value = json!({
        "n": number,
        "title": t.title,
        "artist": t.artist,
        "source": t.source,
    });
    if let Some(place) = &t.collection {
        value["collection"] = json!({ "count": place.count, "next": place.at + 1 });
    }
    match (t.is_live(), t.online) {
        (false, _) => value["duration"] = json!(t.duration),
        (true, Some(online)) => value["online"] = json!(online),
        (true, None) => {}
    }
    value
}

fn line(number: usize, t: &Track, prefix: &str) -> String {
    let source = t.source.label();
    let time = match (t.is_live(), t.online) {
        (true, Some(n)) => format!("人气 {n}"),
        // 收藏和历史里不知道现在有没有开播
        (true, None) => String::new(),
        (false, _) => t.length(),
    };
    let time = match &t.collection {
        Some(place) => format!("{time}  合集，{}", place.label()),
        None => time,
    };
    format!(
        "{number}  {prefix}{}  {}  {source} {time}\n",
        t.title, t.artist
    )
}

fn playback(status: &Status) -> (String, Value) {
    let text = match status.playback {
        Playback::Stopped => "已停止",
        Playback::Loading => "正在加载",
        Playback::Playing => "正在播放",
        Playback::Paused => "已暂停",
    };
    (text.into(), json!({ "playback": status.playback }))
}

/// 播放状态里用得上的几项，没有的不写。
fn summary(s: &Status) -> Value {
    let mut map = Map::new();
    let mut put = |name: &str, value: Value| map.insert(name.to_owned(), value);
    put("playback", json!(s.playback));
    if let Some(track) = &s.track {
        put("title", json!(track.title));
        put("artist", json!(track.artist));
        put("source", json!(track.source));
        put("url", json!(track.url));
        put("position", json!(s.position as u32));
        if !track.is_live() {
            put("duration", json!(s.duration as u32));
        }
        put("favorite", json!(s.favorite));
    }
    if let Some(part) = &s.part {
        put("part", json!(format!("{}/{}", part.number, part.count)));
    }
    if let Some(place) = &s.collection {
        put(
            "collection",
            json!({ "title": place.title, "at": format!("{}/{}", place.number, place.count) }),
        );
    }
    put("mode", json!(s.mode));
    put("volume", json!(s.settings.volume));
    if s.settings.muted {
        put("muted", json!(true));
    }
    if !s.queue.is_empty() {
        put("queued", json!(s.queue.len()));
    }
    if let Some(video) = s.video {
        put("video", json!(video));
    }
    if let Some((left, _)) = s.timer {
        put("timer", json!(left));
    }
    if let Some(error) = &s.error {
        put("error", json!(error));
    }
    Value::Object(map)
}

fn describe(status: &Status) -> String {
    let (state, _) = playback(status);
    let mode = match &status.mode {
        Mode::Fm { query } => format!("随机 FM：{query}"),
        Mode::Results { query } => format!("搜索结果：{query}"),
        Mode::Favorites { group: Some(group) } => format!("收藏：{group}"),
        Mode::Favorites { group: None } => "全部收藏".into(),
    };
    let mut text = match &status.track {
        Some(track) => format!(
            "{state}：{}\n{} · {} · {}{}\n{mode}\n",
            track.title,
            track.artist,
            track.source.label(),
            match track.is_live() {
                true => format!("已听 {}", format_time(status.position as u32)),
                false => format!(
                    "{} / {}",
                    format_time(status.position as u32),
                    format_time(status.duration as u32)
                ),
            },
            if status.favorite { " · 已收藏" } else { "" },
        ),
        None => format!("{state}\n{mode}\n"),
    };
    if let Some(place) = &status.collection {
        let (number, count) = (place.number, place.count);
        text += &format!("合集：{}，第 {number}/{count} 个\n", place.title);
    }
    if !status.queue.is_empty() {
        text += &format!("播放列表还有 {} 项\n", status.queue.len());
    }
    if let Some((left, _)) = status.timer {
        text += &format!("{} 后暂停\n", format_time(left));
    }
    if let Some(error) = &status.error {
        text += &format!("最近一次错误：{error}\n");
    }
    text
}

/// 开头的加减号：加为 1，减为 -1，没有为 0。
fn split_sign(text: &str) -> (i32, &str) {
    match text.split_at_checked(1) {
        Some(("+", rest)) => (1, rest),
        Some(("-", rest)) => (-1, rest),
        _ => (0, text),
    }
}

fn parse_time(text: &str) -> Option<f64> {
    let seconds = text.split(':').try_fold(0u32, |total, part| {
        total.checked_mul(60)?.checked_add(part.parse().ok()?)
    })?;
    Some(f64::from(seconds))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_times() {
        assert_eq!(parse_time("90"), Some(90.0));
        assert_eq!(parse_time("1:30"), Some(90.0));
        assert_eq!(parse_time(""), None);
        assert_eq!(parse_time("99999999:0"), None);
        assert_eq!(split_sign("-15"), (-1, "15"));
        assert_eq!(split_sign("音"), (0, "音"));
    }
}
