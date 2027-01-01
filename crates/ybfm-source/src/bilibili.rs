use std::sync::Mutex;
use std::thread;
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
            code => Err(bad(&format!(
                "{} ({})",
                body["message"].as_str().unwrap_or("未知错误"),
                code.unwrap_or(-1)
            ))),
        }
    }

    /// 以相关度为主，再补上同样对得上关键词的热门视频。
    pub fn search(&self, query: &str, page: u32) -> Result<Vec<Hit>, Error> {
        // 先取好标识，免得几个线程都去等它
        self.cookie()?;
        let (first, second, popular) = thread::scope(|s| {
            let second = s.spawn(|| self.search_page(query, page * 2, "totalrank"));
            let popular = s.spawn(|| self.search_page(query, page, "click"));
            let first = self.search_page(query, page * 2 - 1, "totalrank");
            (first, second.join(), popular.join())
        });
        let mut items = first?;
        items.extend(second.ok().and_then(Result::ok).unwrap_or_default());
        let popular = popular.ok().and_then(Result::ok).unwrap_or_default();
        items.extend(popular.into_iter().filter(|item| mentions(item, query)));
        let is_talk =
            |item: &Value| matches!(item["typename"].as_str(), Some("音乐教学" | "乐评盘点"));
        if !items.iter().all(is_talk) {
            items.retain(|item| !is_talk(item));
        }
        Ok(items
            .iter()
            .filter_map(|item| {
                Some(Hit {
                    track: parse_track(item)?,
                    plays: item["play"].as_u64().unwrap_or(0),
                })
            })
            .collect())
    }

    fn search_page(&self, query: &str, page: u32, order: &str) -> Result<Vec<Value>, Error> {
        let mut data = self.get(
            "/web-interface/search/type",
            // tids=3 是音乐区
            &[
                ("search_type", "video"),
                ("tids", "3"),
                ("keyword", query),
                ("page", &page.to_string()),
                ("order", order),
            ],
        )?;
        Ok(match data["result"].take() {
            Value::Array(items) => items,
            _ => Vec::new(),
        })
    }

    pub fn resolve(&self, track: &Track) -> Result<Stream, Error> {
        let view = self.get("/web-interface/view", &[("bvid", &track.id)])?;
        let cid = view["cid"]
            .as_u64()
            .ok_or_else(|| bad("视频没有可播放的内容"))?
            .to_string();
        let play = self.get(
            "/player/playurl",
            &[("bvid", &track.id), ("cid", &cid), ("fnval", "4048")],
        )?;
        let (url, quality) = pick_audio(&play["dash"]).ok_or_else(|| bad("视频没有独立音轨"))?;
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

/// 标题或作者里有全部关键词。按热度排时，网站会给出只是沾边的视频。
fn mentions(item: &Value, query: &str) -> bool {
    let text = |key: &str| plain_text(item[key].as_str().unwrap_or_default());
    let text = format!("{} {}", text("title"), text("author")).to_lowercase();
    query
        .to_lowercase()
        .split_whitespace()
        .all(|word| text.contains(word))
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
    fn checks_keywords() {
        let item = serde_json::json!({
            "title": "【<em class=\"keyword\">Lofi</em>】雨夜", "author": "小明"
        });
        assert!(mentions(&item, "lofi 小明"));
        assert!(!mentions(&item, "lofi 钢琴"));
    }

    #[test]
    fn parses_durations() {
        assert_eq!(parse_duration("66:31"), Some(3991));
        assert_eq!(parse_duration("1:02:03"), Some(3723));
        assert_eq!(parse_duration(""), None);
    }
}
