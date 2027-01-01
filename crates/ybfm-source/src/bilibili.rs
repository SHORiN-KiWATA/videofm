use std::sync::{Mutex, MutexGuard};
use std::time::Duration;

use serde_json::Value;
use ureq::Agent;
use ybfm_core::{Source, Track};

use crate::{Error, Stream};

const UA: &str = "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/143.0.0.0 Safari/537.36";
const REFERER: &str = "https://www.bilibili.com/";
const API: &str = "https://api.bilibili.com/x";
const QR: &str = "https://passport.bilibili.com/x/passport-login/web/qrcode";

/// 一次扫码登录。
#[derive(Debug, Clone)]
pub struct Ticket {
    /// 二维码的内容。
    pub url: String,
    key: String,
}

impl Ticket {
    pub fn new(url: String, key: String) -> Self {
        Self { url, key }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Poll {
    Waiting,
    /// 已扫码，还没有确认。
    Scanned,
    Expired,
    /// 登录成功，内容是要保存的登录信息。
    Done(String),
}

pub struct Bilibili {
    agent: Agent,
    device: Mutex<Option<String>>,
    login: Mutex<Option<String>>,
}

impl Default for Bilibili {
    fn default() -> Self {
        let config = Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(10)))
            .user_agent(UA)
            .build();
        Self {
            agent: config.into(),
            device: Mutex::new(None),
            login: Mutex::new(None),
        }
    }
}

impl Bilibili {
    /// 设备标识，缺了搜索会被拦。只取一次，失败时下次再取。
    fn device(&self) -> Result<String, Error> {
        let mut slot = lock(&self.device);
        if let Some(device) = &*slot {
            return Ok(device.clone());
        }
        let (body, _) = self.fetch(&format!("{API}/frontend/finger/spi"), &[], "")?;
        let data = unwrap(body)?;
        let id = data["b_3"].as_str().ok_or_else(|| bad("缺少设备标识"))?;
        let device = format!("buvid3={id}");
        *slot = Some(device.clone());
        Ok(device)
    }

    fn get(&self, path: &str, query: &[(&str, &str)]) -> Result<Value, Error> {
        let mut cookie = self.device()?;
        if let Some(login) = &*lock(&self.login) {
            cookie = format!("{cookie}; {login}");
        }
        let (body, _) = self.fetch(&format!("{API}{path}"), query, &cookie)?;
        unwrap(body)
    }

    /// 返回内容，以及服务器要求保存的 cookie。
    fn fetch(
        &self,
        url: &str,
        query: &[(&str, &str)],
        cookie: &str,
    ) -> Result<(Value, Vec<String>), Error> {
        let mut request = self
            .agent
            .get(url)
            .header("Referer", REFERER)
            .query_pairs(query.iter().copied());
        if !cookie.is_empty() {
            request = request.header("Cookie", cookie);
        }
        let mut response = request.call().map_err(|e| bad(&e.to_string()))?;
        let cookies = (response.headers().get_all("set-cookie").iter())
            .filter_map(|v| Some(v.to_str().ok()?.split(';').next()?.trim().to_owned()))
            .collect();
        let body = response.body_mut().read_json();
        Ok((body.map_err(|e| bad(&e.to_string()))?, cookies))
    }

    pub fn set_login(&self, cookie: Option<String>) {
        *lock(&self.login) = cookie;
    }

    pub fn login_start(&self) -> Result<Ticket, Error> {
        let (body, _) = self.fetch(&format!("{QR}/generate"), &[], "")?;
        let data = unwrap(body)?;
        match (data["url"].as_str(), data["qrcode_key"].as_str()) {
            (Some(url), Some(key)) => Ok(Ticket::new(url.into(), key.into())),
            _ => Err(bad("未能获取二维码")),
        }
    }

    pub fn login_poll(&self, ticket: &Ticket) -> Result<Poll, Error> {
        let query = [("qrcode_key", ticket.key.as_str())];
        let (body, cookies) = self.fetch(&format!("{QR}/poll"), &query, "")?;
        let data = unwrap(body)?;
        match data["code"].as_i64() {
            Some(0) if cookies.iter().any(|c| c.starts_with("SESSDATA=")) => {
                Ok(Poll::Done(cookies.join("; ")))
            }
            Some(86101) => Ok(Poll::Waiting),
            Some(86090) => Ok(Poll::Scanned),
            Some(86038) => Ok(Poll::Expired),
            _ => Err(bad(data["message"].as_str().unwrap_or("登录失败"))),
        }
    }

    pub fn account(&self, cookie: &str) -> Result<Option<String>, Error> {
        let (body, _) = self.fetch(&format!("{API}/web-interface/nav"), &[], cookie)?;
        if body["code"] == -101 {
            return Ok(None);
        }
        let data = unwrap(body)?;
        Ok(data["uname"].as_str().map(str::to_owned))
    }

    /// 按相关度搜索，`music` 为只搜音乐区。
    pub fn search(&self, query: &str, page: u32, music: bool) -> Result<Vec<Track>, Error> {
        let data = self.get(
            "/web-interface/search/type",
            &[
                ("search_type", "video"),
                // 3 是音乐区，0 是全站
                ("tids", if music { "3" } else { "0" }),
                ("keyword", query),
                ("page", &page.to_string()),
                ("page_size", "50"),
                ("order", "totalrank"),
            ],
        )?;
        Ok(data["result"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(parse_track)
            .collect())
    }

    pub fn resolve(&self, track: &Track) -> Result<Stream, Error> {
        let view = self.get("/web-interface/view", &[("bvid", &track.id)])?;
        let pages = view["pages"].as_array().map_or(&[][..], Vec::as_slice);
        // 集数变少了就从第一集放
        let page = pages.get(track.part as usize).unwrap_or(&view);
        let cid = page["cid"]
            .as_u64()
            .ok_or_else(|| bad("该视频无法播放"))?
            .to_string();
        let play = self.get(
            "/player/playurl",
            &[("bvid", &track.id), ("cid", &cid), ("fnval", "4048")],
        )?;
        let (url, quality) =
            pick_audio(&play["dash"]).ok_or_else(|| bad("该视频没有可用的音频"))?;
        Ok(Stream {
            url,
            headers: vec![
                ("Referer".into(), REFERER.into()),
                ("User-Agent".into(), UA.into()),
            ],
            quality,
            description: view["desc"].as_str().unwrap_or_default().trim().to_owned(),
            parts: match pages {
                [] | [_] => Vec::new(),
                pages => (pages.iter())
                    .map(|p| p["part"].as_str().unwrap_or_default().trim().to_owned())
                    .collect(),
            },
        })
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

fn unwrap(mut body: Value) -> Result<Value, Error> {
    match body["code"].as_i64() {
        Some(0) => Ok(body["data"].take()),
        Some(-404 | 62002) => Err(bad("视频已失效")),
        code => Err(bad(&format!(
            "{} ({})",
            body["message"].as_str().unwrap_or("未知错误"),
            code.unwrap_or(-1)
        ))),
    }
}

fn bad(message: &str) -> Error {
    Error(format!("Bilibili：{message}"))
}

/// 有无损就用无损，否则用码率最高的。
fn pick_audio(dash: &Value) -> Option<(String, String)> {
    let url = |a: &Value| {
        a["baseUrl"]
            .as_str()
            .or(a["base_url"].as_str())
            .map(str::to_owned)
    };
    if let Some(url) = url(&dash["flac"]["audio"]) {
        return Some((url, "FLAC".into()));
    }
    let best = dash["audio"]
        .as_array()?
        .iter()
        .max_by_key(|a| a["bandwidth"].as_u64())?;
    let kbps = best["bandwidth"].as_u64().unwrap_or(0) / 1000;
    Some((url(best)?, format!("AAC {kbps} kbps")))
}

fn parse_track(item: &Value) -> Option<Track> {
    let id = item["bvid"].as_str().filter(|s| !s.is_empty())?;
    let cover = item["pic"].as_str().unwrap_or_default();
    Some(Track {
        id: id.to_owned(),
        source: Source::Bilibili,
        title: plain_text(item["title"].as_str()?),
        artist: plain_text(item["author"].as_str().unwrap_or_default()),
        part: 0,
        duration: parse_duration(item["duration"].as_str()?)?,
        url: format!("https://www.bilibili.com/video/{id}"),
        cover_url: match cover.strip_prefix("//") {
            Some(rest) => format!("https://{rest}"),
            None => cover.replacen("http://", "https://", 1),
        },
    })
}

/// 接口给的是 `分:秒`，分钟可以超过 60。
fn parse_duration(text: &str) -> Option<u32> {
    text.split(':').try_fold(0u32, |total, part| {
        total
            .checked_mul(60)?
            .checked_add(part.trim().parse().ok()?)
    })
}

/// 去掉搜索高亮标签，还原 HTML 实体。
fn plain_text(html: &str) -> String {
    let mut out = String::with_capacity(html.len());
    let mut rest = html;
    while let Some(start) = rest.find("<em").or_else(|| rest.find("</em")) {
        let start = rest.find("</em").map_or(start, |close| close.min(start));
        let Some(len) = rest[start..].find('>') else {
            break;
        };
        out.push_str(&rest[..start]);
        rest = &rest[start + len + 1..];
    }
    out.push_str(rest);
    out.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&#x27;", "'")
        .replace("&amp;", "&")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cleans_titles() {
        assert_eq!(
            plain_text("【<em class=\"keyword\">Lofi</em>】A &amp; B"),
            "【Lofi】A & B"
        );
        assert_eq!(plain_text("1 < 2 <em"), "1 < 2 <em");
        assert_eq!(plain_text("&amp;lt;"), "&lt;");
        assert_eq!(plain_text("Nobody&#x27;s"), "Nobody's");
    }

    #[test]
    fn parses_durations() {
        assert_eq!(parse_duration("66:31"), Some(3991));
        assert_eq!(parse_duration("1:02:03"), Some(3723));
        assert_eq!(parse_duration(""), None);
    }
}
