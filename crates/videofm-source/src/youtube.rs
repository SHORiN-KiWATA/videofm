use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::Mutex;

use serde_json::Value;
use videofm_core::{Sort, Source, Track};

use crate::download::{self, Progress};
use crate::{Error, Stream, Video};

const PAGE_SIZE: u32 = 40;

/// 直链常因缺少 YouTube 的验证令牌而返回 403，HLS 不需要，所以优先用它。
const FORMAT: &str = "bestaudio[protocol^=m3u8]/bestaudio[ext=m4a]";

/// 可以借用登录的浏览器，以及各自的数据目录（相对于用户目录）。
const BROWSERS: [(&str, &[&str]); 7] = [
    (
        "Firefox",
        &[
            ".mozilla/firefox",
            ".config/mozilla/firefox",
            ".var/app/org.mozilla.firefox",
        ],
    ),
    ("Chrome", &[".config/google-chrome"]),
    ("Chromium", &[".config/chromium"]),
    ("Edge", &[".config/microsoft-edge"]),
    ("Brave", &[".config/BraveSoftware/Brave-Browser"]),
    ("Vivaldi", &[".config/vivaldi"]),
    ("Opera", &[".config/opera"]),
];

/// 本机有数据的浏览器。只看目录在不在，不读内容。
pub fn browsers() -> Vec<String> {
    let Some(home) = std::env::home_dir() else {
        return Vec::new();
    };
    let found = |dirs: &[&str]| dirs.iter().any(|d| home.join(d).is_dir());
    (BROWSERS.iter().filter(|(_, dirs)| found(dirs)))
        .map(|(name, _)| (*name).to_owned())
        .collect()
}

#[derive(Default)]
pub struct Youtube {
    /// 使用哪个浏览器里的登录。登录信息由 yt-dlp 每次现取，我们不保存。
    browser: Mutex<Option<String>>,
}

impl Youtube {
    pub fn set_browser(&self, browser: Option<String>) {
        *self.browser.lock().unwrap_or_else(|e| e.into_inner()) = browser;
    }

    pub fn search(&self, query: &str, page: u32, sort: Sort) -> Result<Vec<Track>, Error> {
        let browser = self.browser();
        if browser.is_some()
            && let Ok(list) = search(query, page, sort, browser.as_deref())
        {
            return Ok(list);
        }
        search(query, page, sort, None)
    }

    /// 取音频不需要登录，只有限制观看的视频才用，尽量少动用账号。
    pub fn resolve(&self, track: &Track) -> Result<Stream, Error> {
        self.attempt(|browser| resolve(track, browser))
    }

    pub fn video(&self, track: &Track) -> Result<Video, Error> {
        self.attempt(|browser| video(track, browser))
    }

    pub fn download(
        &self,
        track: &Track,
        path: &Path,
        progress: Progress<'_>,
    ) -> Result<(), Error> {
        self.attempt(|browser| download(track, path, progress, browser))
    }

    /// 先不登录，不行再用账号试一次。
    fn attempt<T>(&self, run: impl Fn(Option<&str>) -> Result<T, Error>) -> Result<T, Error> {
        run(None).or_else(|e| match self.browser() {
            Some(browser) if e.0 != "已取消" => run(Some(&browser)).map_err(|_| e),
            _ => Err(e),
        })
    }

    fn browser(&self) -> Option<String> {
        let browser = self.browser.lock();
        browser.unwrap_or_else(|e| e.into_inner()).clone()
    }
}

/// 浏览器里有没有登录 YouTube。查看订阅列表，只有登录后才看得到。
pub fn logged_in(browser: &str) -> Result<bool, Error> {
    if !BROWSERS.iter().any(|(name, _)| *name == browser) {
        return Err(bad("不支持该浏览器"));
    }
    match run_logged(&["--flat-playlist", "-I", "1", ":ytsubs"], Some(browser)) {
        // 登录失效时 yt-dlp 仍算成功，只给一条警告
        Ok((_, log)) => Ok(!log.contains("no longer valid")),
        Err(e) if e.0.contains("secretstorage") => Err(bad(&format!(
            "读取 {browser} 的登录需要先安装 python-secretstorage"
        ))),
        Err(e) => {
            let missing = [
                "Login details",
                "authentication",
                "could not find",
                "sign in",
            ];
            match missing.iter().any(|m| e.0.contains(m)) {
                true => Ok(false),
                false => Err(e),
            }
        }
    }
}

fn search(query: &str, page: u32, sort: Sort, browser: Option<&str>) -> Result<Vec<Track>, Error> {
    let end = page.max(1) * PAGE_SIZE;
    let target = match sort {
        Sort::Recommended => format!("ytsearch{end}:{query}"),
        Sort::Views => results_page(query, "CAMSAhAB"),
        Sort::Newest => return newest(query, page, browser),
    };
    let range = format!("{}:{end}", end - PAGE_SIZE + 1);
    let data = run(&["--flat-playlist", "-I", &range, "--", &target], browser)?;
    let entries = data["entries"].as_array().into_iter().flatten();
    Ok(entries.filter_map(parse_track).collect())
}

/// 只看一周内、一个月内和一年内上传的视频。
const RECENT: [&str; 3] = ["CAISBAgDEAE=", "CAISBAgEEAE=", "CAISBAgFEAE="];
/// 近期的太少时，接着看更早的。
const ENOUGH: usize = 10;

/// 网站已经不支持按时间排序，只能按上传时间筛选，再自己排。每一页的时间范围更大。
fn newest(query: &str, page: u32, browser: Option<&str>) -> Result<Vec<Track>, Error> {
    let mut tracks: Vec<Track> = Vec::new();
    for filter in RECENT.iter().skip(page.max(1) as usize - 1) {
        let target = results_page(query, filter);
        let range = format!("1:{PAGE_SIZE}");
        let dates = "youtubetab:approximate_date";
        let args = ["--flat-playlist", "--extractor-args", dates, "-I", &range];
        let data = run(&[&args[..], &["--", &target]].concat(), browser)?;
        let mut entries = data["entries"].as_array().cloned().unwrap_or_default();
        entries.sort_by_key(|e| std::cmp::Reverse(e["timestamp"].as_i64().unwrap_or(0)));
        for track in entries.iter().filter_map(parse_track) {
            if !tracks.iter().any(|t| t.same(&track)) {
                tracks.push(track);
            }
        }
        if tracks.len() >= ENOUGH {
            break;
        }
    }
    Ok(tracks)
}

/// 网站的搜索页，`filter` 是排序方式加上“只看视频”。
fn results_page(query: &str, filter: &str) -> String {
    let (query, filter) = (encode(query), encode(filter));
    format!("https://www.youtube.com/results?search_query={query}&sp={filter}")
}

/// 网址参数里的写法。
fn encode(text: &str) -> String {
    let mut out = String::new();
    for byte in text.bytes() {
        match byte {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' => out.push(char::from(byte)),
            _ => out += &format!("%{byte:02X}"),
        }
    }
    out
}

fn resolve(track: &Track, browser: Option<&str>) -> Result<Stream, Error> {
    let data = run(&["--no-playlist", "-f", FORMAT, "--", &track.url], browser)?;
    let url = data["url"]
        .as_str()
        .ok_or_else(|| bad("未能获取音频地址"))?;
    let codec = data["acodec"]
        .as_str()
        .unwrap_or("")
        .split('.')
        .next()
        .unwrap_or("");
    let codec = match codec {
        "opus" => "Opus",
        "mp4a" => "AAC",
        // HLS 的音频流不标编码，实际都是 AAC
        _ if data["protocol"]
            .as_str()
            .is_some_and(|p| p.starts_with("m3u8")) =>
        {
            "AAC"
        }
        _ => "音频",
    };
    Ok(Stream {
        urls: vec![url.to_owned()],
        headers: data["http_headers"]
            .as_object()
            .into_iter()
            .flatten()
            .filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_owned())))
            .collect(),
        quality: match data["abr"].as_f64() {
            Some(abr) => format!("{codec} {abr:.0} kbps"),
            None => codec.to_owned(),
        },
        description: data["description"]
            .as_str()
            .unwrap_or_default()
            .trim()
            .to_owned(),
        views: data["view_count"].as_u64(),
        published: data["timestamp"].as_i64(),
        parts: Vec::new(),
        title: None,
        collection: None,
    })
}

/// HLS 的优先，直链常常返回 403。
const VIDEO: &str = "bv*[protocol^=m3u8][height<=1080][vcodec^=avc]+ba[protocol^=m3u8]/\
                     bv*[protocol^=m3u8][height<=1080]+ba[protocol^=m3u8]/\
                     b[height<=1080]/bv*[height<=1080]+ba";

fn video(track: &Track, browser: Option<&str>) -> Result<Video, Error> {
    let data = run(&["--no-playlist", "-f", VIDEO, "--", &track.url], browser)?;
    let (picture, sound) = match data["requested_formats"].as_array().map(Vec::as_slice) {
        Some([picture, sound, ..]) => (picture, Some(sound)),
        _ => (&data, None),
    };
    let url = |f: &Value| f["url"].as_str().map(str::to_owned);
    let side = |name| picture[name].as_u64().unwrap_or(0) as u32;
    Ok(Video {
        url: url(picture).ok_or_else(|| bad("未能获取视频地址"))?,
        audio: sound.and_then(url),
        headers: (picture["http_headers"].as_object().into_iter().flatten())
            .filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_owned())))
            .collect(),
        size: (side("width"), side("height")),
        duration: data["duration"].as_f64().unwrap_or(0.0),
        chat: None,
        relay: None,
        live: false,
    })
}

fn download(
    track: &Track,
    path: &Path,
    progress: Progress<'_>,
    browser: Option<&str>,
) -> Result<(), Error> {
    let part = download::partial(path);
    let mut command = Command::new("yt-dlp");
    command.args(["--ignore-config", "--socket-timeout", "10", "--no-playlist"]);
    command.args(["-q", "--progress", "--newline", "--force-overwrites"]);
    command.args(["--progress-template", "download:%(progress._percent_str)s"]);
    command.args(["--merge-output-format", "mp4", "-f", VIDEO]);
    if let Some(browser) = browser {
        command.args(["--cookies-from-browser", &browser.to_lowercase()]);
    }
    // 路径里的百分号会被当成模板
    let output = part.to_string_lossy().replace('%', "%%");
    command.args(["-o", &output, "--", &track.url]);
    // 先下载画面，再下载声音，各自从 0 到 100
    let (mut last, mut sound) = (0.0, false);
    download::run(command, "yt-dlp", &part, path, |line| {
        let done = line.trim().strip_suffix('%')?.trim().parse::<f32>().ok()? / 100.0;
        sound |= done + 0.5 < last;
        last = done;
        let total = if sound { 0.9 + done * 0.1 } else { done * 0.9 };
        Some(progress(total.clamp(0.0, 0.99)))
    })
}

fn bad(message: &str) -> Error {
    Error(format!("YouTube：{message}"))
}

fn run(args: &[&str], browser: Option<&str>) -> Result<Value, Error> {
    run_logged(args, browser).map(|(data, _)| data)
}

/// 返回数据，以及 yt-dlp 的警告。
fn run_logged(args: &[&str], browser: Option<&str>) -> Result<(Value, String), Error> {
    let browser = browser.map(str::to_lowercase);
    let login = (browser.iter()).flat_map(|b| ["--cookies-from-browser", b]);
    let output = Command::new("yt-dlp")
        .args(["--ignore-config", "--socket-timeout", "10", "-J"])
        .args(login)
        .args(args)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| match e.kind() {
            std::io::ErrorKind::NotFound => bad("未找到 yt-dlp，请先安装"),
            _ => bad(&e.to_string()),
        })?;
    let log = String::from_utf8_lossy(&output.stderr).into_owned();
    if !output.status.success() {
        if log.contains("secretstorage not available") {
            return Err(bad("secretstorage"));
        }
        let line = log
            .lines()
            .rfind(|l| !l.trim().is_empty())
            .unwrap_or("yt-dlp 运行失败");
        return Err(bad(line.trim_start_matches("ERROR: ")));
    }
    let data = serde_json::from_slice(&output.stdout).map_err(|e| bad(&e.to_string()))?;
    Ok((data, log))
}

fn parse_track(item: &Value) -> Option<Track> {
    let id = item["id"].as_str()?;
    Some(Track {
        id: id.to_owned(),
        source: Source::Youtube,
        title: item["title"].as_str()?.to_owned(),
        artist: item["channel"]
            .as_str()
            .or(item["uploader"].as_str())
            .unwrap_or_default()
            .to_owned(),
        // 直播、频道和播放列表没有时长，跳过
        part: 0,
        online: None,
        collection: None,
        duration: item["duration"].as_f64().filter(|d| *d >= 1.0)? as u32,
        url: format!("https://www.youtube.com/watch?v={id}"),
        cover_url: item["thumbnails"]
            .as_array()
            .and_then(|t| t.last())
            .and_then(|t| t["url"].as_str())
            .unwrap_or_default()
            .to_owned(),
    })
}
