use std::sync::Mutex;
use std::time::Duration;

use serde_json::Value;
use ureq::Agent;
use ybfm_core::{Source, Track};

use crate::{Error, Hit, Stream};

const UA: &str = "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/143.0.0.0 Safari/537.36";
const REFERER: &str = "https://www.bilibili.com/";
const API: &str = "https://api.bilibili.com/x";

pub struct Bilibili {
    agent: Agent,
    cookie: Mutex<Option<String>>,
}

impl Default for Bilibili {
    fn default() -> Self {
        let config = Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(10)))
            .user_agent(UA)
            .build();
        Self {
            agent: config.into(),
            cookie: Mutex::new(None),
        }
    }
}

impl Bilibili {
    /// 匿名访问也要带设备标识，否则搜索会被拦。只取一次，失败时下次再取。
    fn cookie(&self) -> Result<String, Error> {
        let mut slot = self.cookie.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(cookie) = &*slot {
            return Ok(cookie.clone());
        }
        let data = self.fetch("/frontend/finger/spi", &[], "")?;
        let id = data["b_3"].as_str().ok_or_else(|| bad("缺少设备标识"))?;
        let cookie = format!("buvid3={id}");
        *slot = Some(cookie.clone());
        Ok(cookie)
    }

    fn get(&self, path: &str, query: &[(&str, &str)]) -> Result<Value, Error> {
        let cookie = self.cookie()?;
        self.fetch(path, query, &cookie)
    }

    fn fetch(&self, path: &str, query: &[(&str, &str)], cookie: &str) -> Result<Value, Error> {
        let mut request = self
            .agent
            .get(format!("{API}{path}"))
            .header("Referer", REFERER)
            .query_pairs(query.iter().copied());
        if !cookie.is_empty() {
            request = request.header("Cookie", cookie);
        }
        let mut body: Value = request
            .call()
            .and_then(|mut r| r.body_mut().read_json())
            .map_err(|e| bad(&e.to_string()))?;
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

    /// 按相关度搜索音乐区。
    pub fn search(&self, query: &str, page: u32) -> Result<Vec<Hit>, Error> {
        let data = self.get(
            "/web-interface/search/type",
            // tids=3 是音乐区
            &[
                ("search_type", "video"),
                ("tids", "3"),
                ("keyword", query),
                ("page", &page.to_string()),
                ("page_size", "50"),
                ("order", "totalrank"),
            ],
        )?;
        let text = |item: &Value, key: &str| item[key].as_str().unwrap_or_default().to_owned();
        Ok(data["result"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|item| {
                Some(Hit {
                    track: parse_track(item)?,
                    plays: item["play"].as_u64().unwrap_or(0),
                    about: format!("{} {}", text(item, "tag"), text(item, "description")),
                    talk: matches!(item["typename"].as_str(), Some("音乐教学" | "乐评盘点")),
                })
            })
            .collect())
    }

    pub fn resolve(&self, track: &Track) -> Result<Stream, Error> {
        let view = self.get("/web-interface/view", &[("bvid", &track.id)])?;
        let cid = view["cid"]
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
        })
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
