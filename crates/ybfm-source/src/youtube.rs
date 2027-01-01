use std::process::{Command, Stdio};

use serde_json::Value;
use ybfm_core::{Source, Track};

use crate::{Error, Hit, Stream};

const PAGE_SIZE: u32 = 40;

/// 直链常因缺少 YouTube 的验证令牌而返回 403，HLS 不需要，所以优先用它。
const FORMAT: &str = "bestaudio[protocol^=m3u8]/best[protocol^=m3u8][height<=480]/bestaudio/best";

pub fn search(query: &str, page: u32) -> Result<Vec<Hit>, Error> {
    let end = page.max(1) * PAGE_SIZE;
    let data = run(&[
        "--flat-playlist",
        "--playlist-start",
        &(end - PAGE_SIZE + 1).to_string(),
        "--",
        &format!("ytsearch{end}:{query}"),
    ])?;
    Ok(data["entries"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|item| {
            Some(Hit {
                track: parse_track(item)?,
                plays: item["view_count"].as_u64().unwrap_or(0),
                about: item["description"].as_str().unwrap_or_default().to_owned(),
                talk: false,
            })
        })
        .collect())
}

pub fn resolve(track: &Track) -> Result<Stream, Error> {
    let data = run(&["--no-playlist", "-f", FORMAT, "--", &track.url])?;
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
        url: url.to_owned(),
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
    })
}

fn bad(message: &str) -> Error {
    Error(format!("YouTube：{message}"))
}

fn run(args: &[&str]) -> Result<Value, Error> {
    let output = Command::new("yt-dlp")
        .args([
            "--ignore-config",
            "--no-warnings",
            "--socket-timeout",
            "10",
            "-J",
        ])
        .args(args)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| match e.kind() {
            std::io::ErrorKind::NotFound => bad("未找到 yt-dlp，请先安装"),
            _ => bad(&e.to_string()),
        })?;
    if !output.status.success() {
        let log = String::from_utf8_lossy(&output.stderr);
        let line = log
            .lines()
            .rfind(|l| !l.trim().is_empty())
            .unwrap_or("yt-dlp 运行失败");
        return Err(bad(line.trim_start_matches("ERROR: ")));
    }
    serde_json::from_slice(&output.stdout).map_err(|e| bad(&e.to_string()))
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
