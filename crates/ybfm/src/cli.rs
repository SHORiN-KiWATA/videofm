//! 命令行。

use std::io::{self, Write};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use qrcode::QrCode;
use qrcode::render::unicode::Dense1x2;
use serde_json::json;
use ybfm_core::files;
use ybfm_core::protocol::{
    DownloadState, LoginPhase, Mode, Playback, Request, Response, Status, TrackId, display,
};
use ybfm_core::{EndBehavior, FavMode, Settings, Source, format_time};
use ybfm_ipc::Connection;

use crate::paths::Paths;
use crate::service;

const GUIDE: &str = include_str!("guide.md");
const HELP: &str = "\
ybfm：Bilibili 和 YouTube 音频播放器

用法：ybfm <命令> [--json] [--no-wait]

  gui              打开界面
  fm [关键词]      开始随机 FM
  search <关键词>  列出搜索结果；加 --play <编号> 从该结果开始播放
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
  favs [play|remove|rename]
  dislike          不感兴趣：换下一首，以后不再播放
  played [play <编号>|clear]
                   查看播放历史、从历史播放或清空
  history [clear]  查看或清空搜索历史
  set [名称 值]    查看或修改设置
  login / logout   扫码登录或退出 Bilibili 账号
  login youtube [浏览器]
                   使用浏览器里的 YouTube 登录；logout youtube 退出
  quit             停止播放并退出后台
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
}

pub fn run(args: Vec<String>) -> Outcome {
    let (mut json, mut wait, mut literal) = (false, true, false);
    let mut words = Vec::new();
    for arg in args {
        match arg.as_str() {
            _ if literal => words.push(arg),
            "--" => literal = true,
            "--json" => json = true,
            "--no-wait" => wait = false,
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
    };
    match (command, rest) {
        ("help" | "-h" | "--help", _) => print(HELP),
        ("guide" | "--guide", _) => print(GUIDE),
        ("-V" | "--version", _) => print(concat!("ybfm ", env!("CARGO_PKG_VERSION"), "\n")),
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
        ("pause", []) => cli.act(Request::Pause),
        ("toggle", []) => cli.act(Request::Toggle),
        ("seek", [to]) => cli.seek(to),
        ("volume", []) => cli.show_volume(),
        ("volume", [to]) => cli.volume(to),
        ("mute", []) => cli.change(|s| s.muted = !s.muted),
        ("timer", [minutes]) => match minutes.parse() {
            Ok(minutes) => cli.act(Request::Timer { minutes }),
            Err(_) => usage("请输入定时的分钟数"),
        },
        ("info", []) => cli.info(),
        ("video", []) => cli.act(Request::OpenVideo { display: display() }),
        ("video", ["close"]) => cli.act(Request::CloseVideo),
        ("download", []) => cli.download(None),
        ("download", [path]) => cli.download(Some(path)),
        ("fav", []) => cli.act(Request::ToggleFavorite),
        ("favs", rest) => cli.favorites(rest),
        ("dislike", []) => cli.dislike(),
        ("played", []) => cli.played(),
        ("played", ["clear"]) => cli.act(Request::ClearHistory),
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
        ("history", ["clear"]) => cli.act(Request::ForgetSearches { query: None }),
        ("set", rest) => cli.set(rest),
        ("quit", []) => cli.quit(),
        _ => usage(format!("未知命令：{}", words.join(" "))),
    }
}

fn gui(paths: Paths) -> Outcome {
    let (covers, config) = (paths.covers(), paths.user_config.clone());
    let connect = move || service::connect(&paths);
    ybfm_gui::run(Arc::new(connect), covers, config).map_err(Failure::Failed)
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

    fn act(&self, request: Request) -> Outcome {
        let status = self.ask(&mut service::connect(&self.paths)?, &request)?;
        self.show(&status)
    }

    /// 执行之后等到出声，这样能马上告诉对方放的是什么。
    fn play(&self, request: Request) -> Outcome {
        let mut connection = service::connect(&self.paths)?;
        let mut status = self.ask(&mut connection, &request)?;
        let end = Instant::now() + WAIT;
        while self.wait && status.playback == Playback::Loading {
            if Instant::now() > end {
                return Err(Failure::Failed("30 秒内未能开始播放，后台仍在尝试".into()));
            }
            thread::sleep(Duration::from_millis(50));
            status = self.ask(&mut connection, &Request::Status)?;
        }
        if status.playback == Playback::Stopped {
            return Err(Failure::Failed(
                status.error.unwrap_or_else(|| "没有可以播放的歌曲".into()),
            ));
        }
        self.show(&status)
    }

    fn show(&self, status: &Status) -> Outcome {
        if self.json {
            self.print_json(status)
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
        if let Ok(mut connection) = Connection::open(&self.paths.socket()) {
            self.ask(&mut connection, &Request::Shutdown)?;
        }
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
        self.show(&status)
    }

    fn dislike(&self) -> Outcome {
        let mut connection = service::connect(&self.paths)?;
        let Some(track) = self.ask(&mut connection, &Request::Status)?.track else {
            return Err(Failure::Failed("当前没有播放歌曲".into()));
        };
        let track = TrackId::from(&track);
        self.play(Request::SetDisliked { track, on: true })
    }

    /// 列出各音源的第一页，或从其中一个开始播放。
    fn search(&self, words: &[&str]) -> Outcome {
        let (words, number) = match words {
            [words @ .., "--play", number] | ["--play", number, words @ ..] => {
                (words, Some(*number))
            }
            words => (words, None),
        };
        if words.is_empty() {
            return usage("请输入关键词");
        }
        let query = words.join(" ");
        let mut connection = service::connect(&self.paths)?;
        let settings = self.ask(&mut connection, &Request::Status)?.settings;
        let mut tracks = Vec::new();
        for (source, on) in [
            (Source::Bilibili, settings.bilibili),
            (Source::Youtube, settings.youtube),
        ] {
            if !on {
                continue;
            }
            let request = Request::Search {
                query: query.clone(),
                source,
                page: 1,
            };
            match connection.request(&request)? {
                Response::Results(list) => tracks.extend(list),
                Response::Error(e) => eprintln!("{e}"),
                _ => return Err(Failure::Failed("后台返回了无效数据".into())),
            }
        }
        if let Some(number) = number {
            let index = number.parse::<usize>().ok().and_then(|n| n.checked_sub(1));
            let Some(index) = index.filter(|i| *i < tracks.len()) else {
                return usage("编号无效");
            };
            return self.play(Request::PlayResults {
                query,
                tracks,
                index,
            });
        }
        if self.json {
            return self.print_json(&tracks);
        }
        if tracks.is_empty() {
            return Err(Failure::Failed("未找到相关内容".into()));
        }
        let mut text = String::new();
        for (i, t) in tracks.iter().enumerate() {
            let (time, source) = (format_time(t.duration), t.source.label());
            text += &format!("{:>3}  {}  {}  {source} {time}\n", i + 1, t.title, t.artist);
        }
        print(&text)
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
            true => self.print_json(&path),
            false => print(&format!("{text} {}\n", path.display())),
        }
    }

    fn played(&self) -> Outcome {
        let mut connection = service::connect(&self.paths)?;
        let status = self.ask(&mut connection, &Request::Status)?;
        if self.json {
            let newest_first: Vec<_> = status.played.iter().rev().collect();
            return self.print_json(&newest_first);
        }
        if status.played.is_empty() {
            return print("暂无播放历史\n");
        }
        let mut text = String::new();
        for (i, track) in status.played.iter().rev().enumerate() {
            let mark = match status.disliked.contains(&track.into()) {
                true => "（不感兴趣）",
                false => "",
            };
            let (title, artist) = (&track.title, &track.artist);
            text += &format!("{:>3}  {title}  {artist}{mark}\n", i + 1);
        }
        print(&text)
    }

    fn play_history(&self, number: &str) -> Outcome {
        let played = (self.ask(&mut service::connect(&self.paths)?, &Request::Status)?).played;
        let index = number.parse::<usize>().ok().and_then(|n| n.checked_sub(1));
        let Some(track) = index.and_then(|i| played.iter().rev().nth(i)) else {
            return usage("编号无效，请执行 ybfm played 查看");
        };
        self.play(Request::PlayHistory {
            track: track.into(),
        })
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
                    "请先在浏览器中登录 YouTube，再指定该浏览器，例如 ybfm login youtube firefox\n可选：{}",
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
                    LoginPhase::Expired => break Err("二维码已过期，请重新执行 ybfm login".into()),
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
            Ok(name) if self.json => self.print_json(&name),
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

    fn change(&self, change: impl FnOnce(&mut Settings)) -> Outcome {
        let mut connection = service::connect(&self.paths)?;
        let mut settings = self.ask(&mut connection, &Request::Status)?.settings;
        change(&mut settings);
        let status = self.ask(&mut connection, &Request::SetSettings { settings })?;
        self.show_settings(&status.settings)
    }

    fn show_volume(&self) -> Outcome {
        let settings = self
            .ask(&mut service::connect(&self.paths)?, &Request::Status)?
            .settings;
        self.show_settings(&settings)
    }

    fn volume(&self, to: &str) -> Outcome {
        let (sign, text) = split_sign(to);
        let Ok(amount) = text.parse::<i32>() else {
            return usage("音量格式应为 0 到 100，或 +10、-10");
        };
        if !(0..=100).contains(&amount) {
            return usage("音量应在 0 到 100 之间");
        }
        self.change(|s| {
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
            [] => self.show_volume(),
            ["source", source @ ("bilibili" | "youtube" | "both")] => self.change(|s| {
                s.bilibili = *source != "youtube";
                s.youtube = *source != "bilibili";
            }),
            ["end", "loop"] => self.change(|s| s.end_behavior = EndBehavior::Loop),
            ["end", "pause"] => self.change(|s| s.end_behavior = EndBehavior::Pause),
            ["watch", "on"] => self.change(|s| s.watch = true),
            ["watch", "off"] => self.change(|s| s.watch = false),
            ["danmaku", "on"] => self.change(|s| s.danmaku.on = true),
            ["danmaku", "off"] => self.change(|s| s.danmaku.on = false),
            ["music", "on"] => self.change(|s| s.music_only = true),
            ["music", "off"] => self.change(|s| s.music_only = false),
            ["results", "on"] => self.change(|s| s.show_results = true),
            ["results", "off"] => self.change(|s| s.show_results = false),
            ["favs", "loop"] => self.change(|s| s.fav_mode = FavMode::Loop),
            ["favs", "sequential"] => self.change(|s| s.fav_mode = FavMode::Sequential),
            _ => usage(
                "设置名称或值无效，可用名称为 source、end、favs、results、music、watch 和 danmaku",
            ),
        }
    }

    fn show_settings(&self, s: &Settings) -> Outcome {
        if self.json {
            return self.print_json(s);
        }
        let source = match (s.bilibili, s.youtube) {
            (true, true) => "both",
            (true, false) => "bilibili",
            _ => "youtube",
        };
        let end = if s.end_behavior == EndBehavior::Loop {
            "loop"
        } else {
            "pause"
        };
        let favs = if s.fav_mode == FavMode::Loop {
            "loop"
        } else {
            "sequential"
        };
        let on = |on| if on { "on" } else { "off" };
        let (watch, danmaku) = (on(s.watch), on(s.danmaku.on));
        let music = if s.music_only { "on" } else { "off" };
        let results = if s.show_results { "on" } else { "off" };
        let muted = if s.muted { "（静音）" } else { "" };
        print(&format!(
            "volume {}{muted}\nsource {source}\nend {end}\nfavs {favs}\nresults {results}\nmusic {music}\nwatch {watch}\ndanmaku {danmaku}\n",
            s.volume
        ))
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
        if self.json {
            return self.print_json(&json!({ "track": track, "details": details }));
        }
        print(&format!(
            "{}\n{} · {} · {} · {}\n{}\n\n{}\n",
            track.title,
            track.artist,
            track.source.label(),
            format_time(track.duration),
            details.quality,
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
            [] if self.json => self.print_json(&list),
            [] if list.is_empty() => print("暂无收藏\n"),
            [] => {
                let lines: String = list
                    .iter()
                    .enumerate()
                    .map(|(i, f)| {
                        let t = &f.track;
                        format!(
                            "{}\t[{}] {} · {} · {} · {}\n",
                            i + 1,
                            f.group,
                            t.title,
                            t.artist,
                            t.source.label(),
                            format_time(t.duration)
                        )
                    })
                    .collect();
                print(&lines)
            }
            ["play"] => self.play(Request::PlayFavorites {
                group: None,
                track: None,
            }),
            ["play", "-g", group] => self.play(Request::PlayFavorites {
                group: Some((*group).into()),
                track: None,
            }),
            ["play", number] => self.play(Request::PlayFavorites {
                group: None,
                track: Some(pick(number)?),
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

fn describe(status: &Status) -> String {
    let state = match status.playback {
        Playback::Stopped => "已停止",
        Playback::Loading => "正在加载",
        Playback::Playing => "正在播放",
        Playback::Paused => "已暂停",
    };
    let mode = match &status.mode {
        Mode::Fm { query } => format!("随机 FM：{query}"),
        Mode::Results { query } => format!("搜索结果：{query}"),
        Mode::Favorites { group: Some(group) } => format!("收藏：{group}"),
        Mode::Favorites { group: None } => "全部收藏".into(),
    };
    let mut text = match &status.track {
        Some(track) => format!(
            "{state}：{}\n{} · {} · {} / {}{}\n{mode}\n",
            track.title,
            track.artist,
            track.source.label(),
            format_time(status.position as u32),
            format_time(status.duration as u32),
            if status.favorite { " · 已收藏" } else { "" },
        ),
        None => format!("{state}\n{mode}\n"),
    };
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
