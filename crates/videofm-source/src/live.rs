//! Bilibili 直播。和视频共用登录。

use serde_json::Value;
use videofm_core::{Sort, Source, Track, parse_beijing_time};

use crate::bilibili::{Bilibili, bad, headers, plain_text, secure};
use crate::{Error, Stream, Video};

/// 没有开播时的错误，内容固定，供上层分辨。
pub const OFFLINE: &str = "直播间未开播";

const API: &str = "https://api.live.bilibili.com/xlive/web-room";
/// 原画。没有登录时网站会自动降低。
const BEST: &str = "10000";

impl Bilibili {
    /// 只列出正在直播的。关键词也可以是直播间的链接或房间号。
    pub fn search_live(&self, query: &str, page: u32, sort: Sort) -> Result<Vec<Track>, Error> {
        let order = match sort {
            Sort::Recommended => "",
            Sort::Views => "online",
            Sort::Newest => "live_time",
        };
        let data = self.get(
            "/web-interface/search/type",
            &[
                ("search_type", "live_room"),
                ("keyword", query),
                ("page", &page.to_string()),
                ("order", order),
            ],
        )?;
        let found = data["result"].as_array().into_iter().flatten();
        let mut tracks: Vec<Track> = found.filter_map(parse_room).collect();
        if sort == Sort::Views {
            // 网站只是大致按人气排
            tracks.sort_by_key(|t| std::cmp::Reverse(t.online));
        }
        if page == 1
            && let Some(id) = room_number(query)
            && let Ok(room) = self.room(id)
            && let Some(mut track) = parse_room(&room)
        {
            if room["live_status"] != 1 {
                track.online = None;
            }
            tracks.retain(|t| !t.same(&track));
            tracks.insert(0, track);
        }
        Ok(tracks)
    }

    fn room(&self, id: &str) -> Result<Value, Error> {
        let query = [("req_biz", "web_room_componet"), ("room_ids", id)];
        let mut data = self.get_url(&format!("{API}/v1/index/getRoomBaseInfo"), &query)?;
        // 用短号查询时，结果里是真正的房间号
        let rooms = data["by_room_ids"].as_object_mut();
        let room = rooms.and_then(|rooms| rooms.values_mut().next());
        Ok(room.ok_or_else(|| bad("直播间不存在"))?.take())
    }

    /// 内容相同的几个地址，以及实际的清晰度。
    fn live_urls(&self, track: &Track, audio: bool) -> Result<(Vec<String>, u64), Error> {
        let query = [
            ("room_id", track.id.as_str()),
            ("protocol", "0"),
            ("format", "0"),
            ("codec", "0"),
            ("qn", BEST),
            ("platform", "web"),
            ("ptype", "8"),
            ("only_audio", if audio { "1" } else { "0" }),
        ];
        let data = self.get_url(&format!("{API}/v2/index/getRoomPlayInfo"), &query)?;
        // 0 是未开播，2 是轮播录像
        if data["live_status"] != 1 {
            return Err(Error(OFFLINE.into()));
        }
        let stream = &data["playurl_info"]["playurl"]["stream"][0];
        let codec = &stream["format"][0]["codec"][0];
        let base = codec["base_url"].as_str().unwrap_or_default();
        let hosts = codec["url_info"].as_array().into_iter().flatten();
        let urls: Vec<String> = hosts
            .filter_map(|u| {
                Some(format!(
                    "{}{base}{}",
                    u["host"].as_str()?,
                    u["extra"].as_str()?
                ))
            })
            .collect();
        if base.is_empty() || urls.is_empty() {
            return Err(bad("该直播间无法播放，可能已加密或仅限付费观看"));
        }
        Ok((urls, codec["current_qn"].as_u64().unwrap_or(0)))
    }

    pub fn listen_live(&self, track: &Track) -> Result<Stream, Error> {
        let (urls, _) = self.live_urls(track, true)?;
        // 资料取不到也不影响收听
        let room = self.room(&track.id).unwrap_or_default();
        let about = room["description"].as_str().unwrap_or_default();
        Ok(Stream {
            urls,
            headers: headers(),
            quality: "AAC 直播流".into(),
            description: strip_tags(about).trim().to_owned(),
            views: room["online"].as_u64(),
            published: room["live_time"].as_str().and_then(parse_beijing_time),
            parts: Vec::new(),
            title: room["title"].as_str().map(plain_text),
        })
    }

    pub fn watch_live(&self, track: &Track) -> Result<Video, Error> {
        let (urls, _) = self.live_urls(track, false)?;
        Ok(Video {
            url: urls.into_iter().next().unwrap_or_default(),
            headers: headers(),
            live: true,
            ..Video::default()
        })
    }
}

/// 搜索结果和直播间资料的字段大多一样。
fn parse_room(room: &Value) -> Option<Track> {
    let id = (room["roomid"].as_u64()).or(room["room_id"].as_u64())?;
    // 主播设置的封面，没有就用直播画面
    let cover = ["user_cover", "cover", "keyframe"].iter();
    let mut cover = cover.filter_map(|name| room[*name].as_str());
    Some(Track {
        id: id.to_string(),
        source: Source::BiliLive,
        title: plain_text(room["title"].as_str()?),
        artist: plain_text(room["uname"].as_str().unwrap_or_default()),
        duration: 0,
        part: 0,
        online: room["online"]
            .as_u64()
            .map(|n| n.min(u32::MAX.into()) as u32),
        url: format!("https://live.bilibili.com/{id}"),
        cover_url: secure(cover.find(|url| !url.is_empty()).unwrap_or_default()),
    })
}

/// 关键词是直播间链接或房间号时，取出房间号。
fn room_number(query: &str) -> Option<&str> {
    let query = query.trim();
    let text = match query.split_once("live.bilibili.com/") {
        Some((_, path)) => path.trim_start_matches("h5/"),
        None if query.bytes().all(|b| b.is_ascii_digit()) => query,
        None => return None,
    };
    let end = text.find(|c: char| !c.is_ascii_digit());
    let number = &text[..end.unwrap_or(text.len())];
    (!number.is_empty()).then_some(number)
}

/// 直播间简介是一段网页，只留文字。
fn strip_tags(html: &str) -> String {
    let (mut out, mut rest) = (String::new(), html);
    while let Some(at) = rest.find('<') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        let tag = rest[1..].starts_with(|c: char| c == '/' || c.is_ascii_alphabetic());
        let Some(end) = rest.find('>').filter(|_| tag) else {
            out.push('<');
            rest = &rest[1..];
            continue;
        };
        let name = rest[1..end].trim_end_matches('/').trim();
        if ["br", "/p", "/div", "/li"].contains(&name) {
            out.push('\n');
        }
        rest = &rest[end + 1..];
    }
    out.push_str(rest);
    plain_text(&out).replace("&nbsp;", " ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_room_numbers() {
        assert_eq!(
            room_number("https://live.bilibili.com/123?a=4"),
            Some("123")
        );
        assert_eq!(room_number("live.bilibili.com/h5/77"), Some("77"));
        assert_eq!(room_number(" 6 "), Some("6"));
        assert_eq!(room_number("2077 直播"), None);
        assert_eq!(room_number(""), None);
    }

    #[test]
    fn strips_tags() {
        assert_eq!(
            strip_tags("<p>1 < 2&nbsp;<b>好</b></p>再见<br/>"),
            "1 < 2 好\n再见\n"
        );
        assert_eq!(strip_tags("没有关<b"), "没有关<b");
    }

    #[test]
    fn parses_rooms() {
        let room = serde_json::json!({
            "roomid": 5, "title": "<em class=\"keyword\">歌</em>", "uname": "甲",
            "online": 30, "user_cover": "", "cover": "//i0/a.jpg",
        });
        let track = parse_room(&room).unwrap();
        assert_eq!((track.id.as_str(), track.title.as_str()), ("5", "歌"));
        assert_eq!(
            (track.online, track.cover_url.as_str()),
            (Some(30), "https://i0/a.jpg")
        );
    }
}
