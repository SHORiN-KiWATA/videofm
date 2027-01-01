use serde_json::Value;
use std::collections::HashSet;
use std::process::Command;
use std::sync::{Mutex, OnceLock};
use std::time::Instant;
use ybcm_core::model::{SearchSource, Source, Track};

pub const USER_AGENT: &str = "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";

const RADIO_SEEDS: &[&str] = &[
    "J-POP 热门歌曲",
    "动漫燃曲 OP ED",
    "lofi hip hop beats",
    "city pop japan",
    "华语经典流行歌曲",
    "VOCALOID 殿堂曲",
    "游戏原声音乐 OST",
    "治愈系钢琴纯音乐",
    "日系摇滚乐队",
    "电子音乐 synthwave",
];

static BUVID3_CACHE: OnceLock<Mutex<Option<String>>> = OnceLock::new();

#[derive(Debug, Clone)]
pub struct ResolvedStream {
    pub stream_url: String,
    pub headers: Vec<String>,
    pub quality_label: Option<String>,
    pub resolved_at: Instant,
}

pub fn search(query: &str, source: SearchSource, limit: usize) -> Result<Vec<Track>, String> {
    let query = query.trim();
    if query.is_empty() {
        return Err("search query cannot be empty".to_string());
    }
    let limit = limit.clamp(1, 30);

    match source {
        SearchSource::Youtube => search_youtube(query, limit),
        SearchSource::Bilibili => search_bilibili(query, limit),
        SearchSource::All => {
            let yt_limit = limit.div_ceil(2).max(2);
            let bili_limit = limit.div_ceil(2).max(2);
            let (yt_res, bili_res) = std::thread::scope(|s| {
                let yt_handle = s.spawn(|| search_youtube(query, yt_limit));
                let bili_handle = s.spawn(|| search_bilibili(query, bili_limit));
                (
                    yt_handle
                        .join()
                        .unwrap_or_else(|_| Err("youtube search thread panicked".to_string())),
                    bili_handle
                        .join()
                        .unwrap_or_else(|_| Err("bilibili search thread panicked".to_string())),
                )
            });

            let yt_tracks = yt_res.unwrap_or_default();
            let bili_tracks = bili_res.unwrap_or_default();
            if yt_tracks.is_empty() && bili_tracks.is_empty() {
                return Err(format!(
                    "no results found for '{query}' on youtube or bilibili"
                ));
            }

            let mut merged = Vec::with_capacity(limit);
            let max_len = yt_tracks.len().max(bili_tracks.len());
            for i in 0..max_len {
                if let Some(t) = yt_tracks.get(i) {
                    merged.push(t.clone());
                    if merged.len() >= limit {
                        break;
                    }
                }
                if let Some(t) = bili_tracks.get(i) {
                    merged.push(t.clone());
                    if merged.len() >= limit {
                        break;
                    }
                }
            }
            Ok(merged)
        }
    }
}

pub fn search_youtube(query: &str, limit: usize) -> Result<Vec<Track>, String> {
    let target = format!("ytsearch{limit}:{query}");
    let output = Command::new("yt-dlp")
        .args([
            "--flat-playlist",
            "--dump-json",
            "--no-warnings",
            "--skip-download",
            &target,
        ])
        .output()
        .map_err(|e| format!("failed to run yt-dlp: {e}"))?;

    if !output.status.success() && output.stdout.is_empty() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!("yt-dlp search failed: {}", stderr.trim()));
    }

    let stdout = String::from_utf8_lossy(&output.stdout);
    let mut tracks = Vec::new();
    for line in stdout.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        if let Ok(v) = serde_json::from_str::<Value>(line) {
            let id = v
                .get("id")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            let title = v
                .get("title")
                .and_then(Value::as_str)
                .unwrap_or("Unknown Title")
                .to_string();
            let artist = v
                .get("uploader")
                .or_else(|| v.get("channel"))
                .and_then(Value::as_str)
                .unwrap_or("YouTube")
                .to_string();
            let duration_sec = v.get("duration").and_then(Value::as_f64).map(|d| d as u64);
            let url = v
                .get("webpage_url")
                .or_else(|| v.get("url"))
                .and_then(Value::as_str)
                .map(|u| {
                    if u.starts_with("http") {
                        u.to_string()
                    } else {
                        format!("https://www.youtube.com/watch?v={u}")
                    }
                })
                .unwrap_or_else(|| format!("https://www.youtube.com/watch?v={id}"));

            let cover_url = if !id.is_empty() {
                Some(format!("https://i.ytimg.com/vi/{id}/hqdefault.jpg"))
            } else {
                v.get("thumbnail")
                    .and_then(Value::as_str)
                    .map(normalize_https_url)
            };

            if !id.is_empty() {
                tracks.push(Track {
                    id,
                    source: Source::Youtube,
                    title,
                    artist,
                    duration_sec,
                    url,
                    cover_url,
                    audio_quality: Some("Opus/Best".to_string()),
                });
            }
        }
    }
    Ok(tracks)
}

fn get_buvid3() -> Option<String> {
    let lock = BUVID3_CACHE.get_or_init(|| Mutex::new(None));
    if let Ok(guard) = lock.lock()
        && let Some(ref cached) = *guard
    {
        return Some(cached.clone());
    }

    let output = Command::new("curl")
        .args([
            "-sS",
            "-m",
            "8",
            "-H",
            &format!("User-Agent: {USER_AGENT}"),
            "https://api.bilibili.com/x/frontend/finger/spi",
        ])
        .output()
        .ok()?;

    let v: Value = serde_json::from_slice(&output.stdout).ok()?;
    let b3 = v.pointer("/data/b_3")?.as_str()?.to_string();
    if let Ok(mut guard) = lock.lock() {
        *guard = Some(b3.clone());
    }
    Some(b3)
}

pub fn search_bilibili(query: &str, limit: usize) -> Result<Vec<Track>, String> {
    let encoded = url_encode(query);
    let url = format!(
        "https://api.bilibili.com/x/web-interface/search/type?search_type=video&keyword={encoded}&page=1&page_size={limit}"
    );

    let mut cmd = Command::new("curl");
    cmd.args([
        "-sS",
        "-m",
        "10",
        "-H",
        &format!("User-Agent: {USER_AGENT}"),
        "-H",
        "Referer: https://search.bilibili.com/",
    ]);
    if let Some(buvid3) = get_buvid3() {
        cmd.args(["-H", &format!("Cookie: buvid3={buvid3}")]);
    }
    cmd.arg(&url);

    let output = cmd
        .output()
        .map_err(|e| format!("failed to run curl for bilibili search: {e}"))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!("bilibili search request failed: {}", stderr.trim()));
    }

    let v: Value = serde_json::from_slice(&output.stdout)
        .map_err(|e| format!("invalid bilibili search response: {e}"))?;

    let code = v.get("code").and_then(Value::as_i64).unwrap_or(-1);
    if code != 0 {
        let msg = v
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("unknown error");
        return Err(format!("bilibili API error ({code}): {msg}"));
    }

    let Some(items) = v.pointer("/data/result").and_then(Value::as_array) else {
        return Ok(Vec::new());
    };

    let mut tracks = Vec::new();
    for item in items.iter().take(limit) {
        let bvid = item
            .get("bvid")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        if bvid.is_empty() {
            continue;
        }
        let raw_title = item
            .get("title")
            .and_then(Value::as_str)
            .unwrap_or("Unknown Title");
        let title = clean_html_text(raw_title);
        let artist = item
            .get("author")
            .and_then(Value::as_str)
            .unwrap_or("Bilibili")
            .to_string();
        let duration_sec = item
            .get("duration")
            .and_then(Value::as_str)
            .and_then(parse_duration_str);
        let cover_url = item
            .get("pic")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(normalize_https_url);
        let video_url = format!("https://www.bilibili.com/video/{bvid}");
        tracks.push(Track {
            id: bvid,
            source: Source::Bilibili,
            title,
            artist,
            duration_sec,
            url: video_url,
            cover_url,
            audio_quality: Some("DASH Hi-Fi".to_string()),
        });
    }
    Ok(tracks)
}

/// Fast native Bilibili DASH audio resolver (~200-300ms, completely bypasses yt-dlp).
pub fn resolve_bilibili_stream(bvid: &str) -> Result<ResolvedStream, String> {
    let buvid3 = get_buvid3();
    let view_url = format!("https://api.bilibili.com/x/web-interface/view?bvid={bvid}");
    let mut view_cmd = Command::new("curl");
    view_cmd.args([
        "-sS",
        "-m",
        "6",
        "-H",
        &format!("User-Agent: {USER_AGENT}"),
        "-H",
        "Referer: https://www.bilibili.com/",
    ]);
    if let Some(ref b3) = buvid3 {
        view_cmd.args(["-H", &format!("Cookie: buvid3={b3}")]);
    }
    view_cmd.arg(&view_url);

    let view_out = view_cmd
        .output()
        .map_err(|e| format!("bilibili view curl failed: {e}"))?;
    let view_v: Value = serde_json::from_slice(&view_out.stdout)
        .map_err(|e| format!("bilibili view json error: {e}"))?;
    if view_v.get("code").and_then(Value::as_i64) != Some(0) {
        return Err("bilibili view API returned non-zero code".to_string());
    }
    let cid = view_v
        .pointer("/data/cid")
        .and_then(Value::as_u64)
        .ok_or_else(|| "missing cid in bilibili view response".to_string())?;

    let play_url =
        format!("https://api.bilibili.com/x/player/playurl?bvid={bvid}&cid={cid}&fnval=16&fourk=1");
    let mut play_cmd = Command::new("curl");
    play_cmd.args([
        "-sS",
        "-m",
        "6",
        "-H",
        &format!("User-Agent: {USER_AGENT}"),
        "-H",
        &format!("Referer: https://www.bilibili.com/video/{bvid}"),
    ]);
    if let Some(ref b3) = buvid3 {
        play_cmd.args(["-H", &format!("Cookie: buvid3={b3}")]);
    }
    play_cmd.arg(&play_url);

    let play_out = play_cmd
        .output()
        .map_err(|e| format!("bilibili playurl curl failed: {e}"))?;
    let play_v: Value = serde_json::from_slice(&play_out.stdout)
        .map_err(|e| format!("bilibili playurl json error: {e}"))?;
    if play_v.get("code").and_then(Value::as_i64) != Some(0) {
        return Err("bilibili playurl returned non-zero code".to_string());
    }

    // Quality priority: Hi-Res FLAC > Dolby > highest-bandwidth DASH audio
    let (stream_url, quality_label) = if let Some(url) = play_v
        .pointer("/data/dash/flac/audio/baseUrl")
        .or_else(|| play_v.pointer("/data/dash/flac/audio/base_url"))
        .and_then(Value::as_str)
    {
        (url.to_string(), "FLAC Hi-Res".to_string())
    } else if let Some(url) = play_v
        .pointer("/data/dash/dolby/audio/0/baseUrl")
        .or_else(|| play_v.pointer("/data/dash/dolby/audio/0/base_url"))
        .and_then(Value::as_str)
    {
        (url.to_string(), "Dolby Audio".to_string())
    } else {
        let audios = play_v
            .pointer("/data/dash/audio")
            .and_then(Value::as_array)
            .ok_or_else(|| "no DASH audio streams in bilibili playurl".to_string())?;
        let best = audios
            .iter()
            .max_by_key(|a| a.get("bandwidth").and_then(Value::as_u64).unwrap_or(0))
            .ok_or_else(|| "empty DASH audio list".to_string())?;
        let url = best
            .get("baseUrl")
            .or_else(|| best.get("base_url"))
            .and_then(Value::as_str)
            .ok_or_else(|| "missing baseUrl in DASH audio".to_string())?;
        let kbps = best.get("bandwidth").and_then(Value::as_u64).unwrap_or(0) / 1000;
        let label = if kbps > 0 {
            format!("AAC {kbps}kbps")
        } else {
            "AAC DASH".to_string()
        };
        (url.to_string(), label)
    };

    Ok(ResolvedStream {
        stream_url,
        headers: vec![
            "Referer: https://www.bilibili.com/".to_string(),
            format!("User-Agent: {USER_AGENT}"),
        ],
        quality_label: Some(quality_label),
        resolved_at: Instant::now(),
    })
}

/// Background-friendly direct stream resolver for YouTube (used for prefetching next track).
pub fn resolve_youtube_stream(
    url: &str,
    cookies_from_browser: Option<&str>,
) -> Result<ResolvedStream, String> {
    let mut cmd = Command::new("yt-dlp");
    cmd.args([
        "-f",
        "bestaudio[acodec=opus]/bestaudio/best",
        "--no-playlist",
        "--get-url",
        "--no-warnings",
    ]);
    if let Some(browser) = cookies_from_browser
        && !browser.trim().is_empty()
    {
        cmd.args(["--cookies-from-browser", browser.trim()]);
    }
    cmd.arg(url);

    let output = cmd
        .output()
        .map_err(|e| format!("yt-dlp stream resolve failed: {e}"))?;
    if !output.status.success() {
        return Err("yt-dlp failed to extract direct stream url".to_string());
    }
    let stream_url = String::from_utf8_lossy(&output.stdout)
        .lines()
        .find(|l| l.starts_with("http"))
        .map(str::trim)
        .ok_or_else(|| "yt-dlp returned no stream url".to_string())?
        .to_string();

    Ok(ResolvedStream {
        stream_url,
        headers: Vec::new(),
        quality_label: Some("Opus Best".to_string()),
        resolved_at: Instant::now(),
    })
}

pub fn resolve_track_stream(
    track: &Track,
    cookies_from_browser: Option<&str>,
) -> Result<ResolvedStream, String> {
    match track.source {
        Source::Bilibili => {
            let bvid = if is_bvid(&track.id) {
                track.id.clone()
            } else {
                extract_bvid_from_url(&track.url)
                    .ok_or_else(|| "cannot extract bvid for native resolution".to_string())?
            };
            resolve_bilibili_stream(&bvid)
        }
        Source::Youtube => resolve_youtube_stream(&track.url, cookies_from_browser),
        Source::Direct => Ok(ResolvedStream {
            stream_url: track.url.clone(),
            headers: Vec::new(),
            quality_label: Some("Direct".to_string()),
            resolved_at: Instant::now(),
        }),
    }
}

pub fn resolve_input(input: &str, default_source: SearchSource) -> Result<Track, String> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return Err("track input cannot be empty".to_string());
    }

    if is_bvid(trimmed) {
        return resolve_bilibili_bvid(trimmed);
    }

    if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
        if let Some(bvid) = extract_bvid_from_url(trimmed) {
            return resolve_bilibili_bvid(&bvid);
        }
        if trimmed.contains("youtube.com") || trimmed.contains("youtu.be") {
            return resolve_via_ytdlp(trimmed, Source::Youtube);
        }
        if trimmed.contains("bilibili.com") || trimmed.contains("b23.tv") {
            return resolve_via_ytdlp(trimmed, Source::Bilibili);
        }
        return Ok(Track {
            id: trimmed.to_string(),
            source: Source::Direct,
            title: trimmed.to_string(),
            artist: "Direct".to_string(),
            duration_sec: None,
            url: trimmed.to_string(),
            cover_url: None,
            audio_quality: Some("Direct".to_string()),
        });
    }

    let results = search(trimmed, default_source, 1)?;
    results
        .into_iter()
        .next()
        .ok_or_else(|| format!("no track found for '{trimmed}'"))
}

fn resolve_bilibili_bvid(bvid: &str) -> Result<Track, String> {
    let url = format!("https://www.bilibili.com/video/{bvid}");
    let api_url = format!("https://api.bilibili.com/x/web-interface/view?bvid={bvid}");
    let mut cmd = Command::new("curl");
    cmd.args([
        "-sS",
        "-m",
        "6",
        "-H",
        &format!("User-Agent: {USER_AGENT}"),
        "-H",
        "Referer: https://www.bilibili.com/",
    ]);
    if let Some(b3) = get_buvid3() {
        cmd.args(["-H", &format!("Cookie: buvid3={b3}")]);
    }
    cmd.arg(&api_url);

    if let Ok(output) = cmd.output()
        && let Ok(v) = serde_json::from_slice::<Value>(&output.stdout)
        && v.get("code").and_then(Value::as_i64) == Some(0)
    {
        let title = v
            .pointer("/data/title")
            .and_then(Value::as_str)
            .unwrap_or(bvid)
            .to_string();
        let artist = v
            .pointer("/data/owner/name")
            .and_then(Value::as_str)
            .unwrap_or("Bilibili")
            .to_string();
        let duration_sec = v.pointer("/data/duration").and_then(Value::as_u64);
        let cover_url = v
            .pointer("/data/pic")
            .and_then(Value::as_str)
            .map(normalize_https_url);
        return Ok(Track {
            id: bvid.to_string(),
            source: Source::Bilibili,
            title,
            artist,
            duration_sec,
            url,
            cover_url,
            audio_quality: Some("DASH Hi-Fi".to_string()),
        });
    }

    Ok(Track {
        id: bvid.to_string(),
        source: Source::Bilibili,
        title: bvid.to_string(),
        artist: "Bilibili".to_string(),
        duration_sec: None,
        url,
        cover_url: None,
        audio_quality: Some("DASH Hi-Fi".to_string()),
    })
}

fn resolve_via_ytdlp(url: &str, source: Source) -> Result<Track, String> {
    if let Ok(output) = Command::new("yt-dlp")
        .args([
            "--no-playlist",
            "--skip-download",
            "--dump-single-json",
            "--no-warnings",
            url,
        ])
        .output()
        && output.status.success()
        && let Ok(v) = serde_json::from_slice::<Value>(&output.stdout)
    {
        let id = v
            .get("id")
            .and_then(Value::as_str)
            .unwrap_or(url)
            .to_string();
        let title = v
            .get("title")
            .and_then(Value::as_str)
            .unwrap_or(url)
            .to_string();
        let artist = v
            .get("uploader")
            .or_else(|| v.get("channel"))
            .and_then(Value::as_str)
            .unwrap_or("Unknown")
            .to_string();
        let duration_sec = v.get("duration").and_then(Value::as_f64).map(|d| d as u64);
        let webpage = v
            .get("webpage_url")
            .and_then(Value::as_str)
            .unwrap_or(url)
            .to_string();
        let cover_url = v
            .get("thumbnail")
            .and_then(Value::as_str)
            .map(normalize_https_url);
        return Ok(Track {
            id,
            source,
            title,
            artist,
            duration_sec,
            url: webpage,
            cover_url,
            audio_quality: Some("Opus/Best".to_string()),
        });
    }

    Ok(Track {
        id: url.to_string(),
        source,
        title: url.to_string(),
        artist: source.to_string(),
        duration_sec: None,
        url: url.to_string(),
        cover_url: None,
        audio_quality: None,
    })
}

pub fn pick_radio_seed(rng_val: u64) -> String {
    let idx = (rng_val as usize) % RADIO_SEEDS.len();
    RADIO_SEEDS[idx].to_string()
}

pub fn fetch_radio_tracks(
    seed: Option<&str>,
    source: SearchSource,
    exclude_urls: &HashSet<String>,
    desired: usize,
    rng_val: u64,
) -> Result<(String, Vec<Track>), String> {
    let query = match seed {
        Some(s) if !s.trim().is_empty() => s.trim().to_string(),
        _ => pick_radio_seed(rng_val),
    };

    let fetch_limit = (desired + exclude_urls.len().min(10)).clamp(8, 24);
    let mut tracks = search(&query, source, fetch_limit)?;
    tracks.retain(|t| !exclude_urls.contains(&t.url));

    if tracks.is_empty() && seed.is_none() {
        let fallback_query = pick_radio_seed(rng_val.wrapping_add(3));
        tracks = search(&fallback_query, source, 12)?;
        tracks.retain(|t| !exclude_urls.contains(&t.url));
        return Ok((fallback_query, tracks));
    }

    Ok((query, tracks))
}

pub fn normalize_https_url(url: &str) -> String {
    if url.starts_with("//") {
        format!("https:{url}")
    } else if let Some(rest) = url.strip_prefix("http://") {
        format!("https://{rest}")
    } else {
        url.to_string()
    }
}

pub fn is_bvid(s: &str) -> bool {
    s.len() == 12 && s.starts_with("BV") && s.chars().all(|c| c.is_ascii_alphanumeric())
}

pub fn extract_bvid_from_url(url: &str) -> Option<String> {
    let pos = url.find("BV")?;
    let candidate = &url[pos..];
    let bvid: String = candidate
        .chars()
        .take(12)
        .take_while(|c| c.is_ascii_alphanumeric())
        .collect();
    if is_bvid(&bvid) { Some(bvid) } else { None }
}

pub fn parse_duration_str(s: &str) -> Option<u64> {
    let parts: Vec<u64> = s
        .trim()
        .split(':')
        .map(|p| p.parse::<u64>().ok())
        .collect::<Option<Vec<_>>>()?;
    match parts.as_slice() {
        [m, sec] => Some(m * 60 + sec),
        [h, m, sec] => Some(h * 3600 + m * 60 + sec),
        [sec] => Some(*sec),
        _ => None,
    }
}

pub fn clean_html_text(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut in_tag = false;
    for ch in input.chars() {
        match ch {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => out.push(ch),
            _ => {}
        }
    }
    out.replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&apos;", "'")
}

pub fn url_encode(input: &str) -> String {
    let mut out = String::with_capacity(input.len() * 3);
    for b in input.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push('%');
            out.push_str(&format!("{b:02X}"));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cleans_bilibili_highlight_tags() {
        assert_eq!(
            clean_html_text("【<em class=\"keyword\">LiSA</em>】红莲华 &amp; 炎"),
            "【LiSA】红莲华 & 炎"
        );
    }

    #[test]
    fn parses_durations() {
        assert_eq!(parse_duration_str("4:05"), Some(245));
        assert_eq!(parse_duration_str("1:02:03"), Some(3723));
        assert_eq!(parse_duration_str("147:16"), Some(8836));
        assert_eq!(parse_duration_str("bad"), None);
    }

    #[test]
    fn detects_bvid() {
        assert!(is_bvid("BV1HaCazXEhL"));
        assert!(!is_bvid("BV123"));
        assert_eq!(
            extract_bvid_from_url("https://www.bilibili.com/video/BV1HaCazXEhL?p=1"),
            Some("BV1HaCazXEhL".to_string())
        );
    }

    #[test]
    fn normalizes_cover_urls() {
        assert_eq!(
            normalize_https_url("//i0.hdslb.com/bfs/archive/abc.jpg"),
            "https://i0.hdslb.com/bfs/archive/abc.jpg"
        );
        assert_eq!(
            normalize_https_url("http://i2.hdslb.com/a.jpg"),
            "https://i2.hdslb.com/a.jpg"
        );
    }
}
