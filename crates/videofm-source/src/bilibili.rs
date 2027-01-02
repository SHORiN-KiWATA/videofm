use std::collections::HashSet;
use std::io::Read;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread;
use std::time::Duration;

use serde::Deserialize;
use serde_json::Value;
use ureq::Agent;
use videofm_core::{Collection, Sort, Source, Track};

use crate::danmaku::{self, Comments, Rules};
use crate::download::{self, Part, Progress};
use crate::{Album, Error, Relay, Stream, Video};

/// 1080p 的编号，更高的是大会员专享。
const MAX_QUALITY: u64 = 80;
/// 最多取 20 小时的弹幕。
const MAX_SEGMENTS: usize = 200;
const WORKERS: usize = 6;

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

    fn cookie(&self) -> Result<String, Error> {
        let device = self.device()?;
        Ok(match &*lock(&self.login) {
            Some(login) => format!("{device}; {login}"),
            None => device,
        })
    }

    fn bytes(&self, path: &str, query: &[(&str, &str)]) -> Result<Vec<u8>, Error> {
        let request = self.agent.get(format!("{API}{path}"));
        let request = request.header("Referer", REFERER);
        let request = request.header("Cookie", self.cookie()?);
        let response = request.query_pairs(query.iter().copied()).call();
        (response.and_then(|mut r| r.body_mut().read_to_vec())).map_err(|e| bad(&e.to_string()))
    }

    pub(crate) fn get(&self, path: &str, query: &[(&str, &str)]) -> Result<Value, Error> {
        self.get_url(&format!("{API}{path}"), query)
    }

    pub(crate) fn get_url(&self, url: &str, query: &[(&str, &str)]) -> Result<Value, Error> {
        let cookie = self.cookie()?;
        let (body, _) = self.fetch(url, query, &cookie)?;
        unwrap(body)
    }

    /// 内容的开头几个字节，用来判断格式。
    pub(crate) fn head(&self, url: &str) -> Option<[u8; 5]> {
        let request = self.agent.get(url).header("Referer", REFERER).config();
        let request = request.timeout_global(Some(Duration::from_secs(4))).build();
        let mut head = [0; 5];
        let mut response = request.call().ok()?;
        (response.body_mut().as_reader().read_exact(&mut head)).ok()?;
        Some(head)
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

    /// `music` 为只搜音乐区。
    pub fn search(
        &self,
        query: &str,
        page: u32,
        music: bool,
        sort: Sort,
    ) -> Result<Vec<Track>, Error> {
        let order = match sort {
            Sort::Recommended => "totalrank",
            Sort::Views => "click",
            Sort::Newest => "pubdate",
        };
        let data = self.get(
            "/web-interface/search/type",
            &[
                ("search_type", "video"),
                // 3 是音乐区，0 是全站
                ("tids", if music { "3" } else { "0" }),
                ("keyword", query),
                ("page", &page.to_string()),
                ("page_size", "50"),
                ("order", order),
            ],
        )?;
        Ok(data["result"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(parse_track)
            .collect())
    }

    /// 视频的资料，以及选中的那一集。
    fn view(&self, track: &Track) -> Result<(Value, Value), Error> {
        let view = self.get("/web-interface/view", &[("bvid", &track.id)])?;
        // 集数变少了就从第一集放
        let pages = view["pages"].as_array();
        let page = pages.and_then(|p| p.get(track.part as usize));
        let page = page.unwrap_or(&view).clone();
        Ok((view, page))
    }

    fn streams(&self, track: &Track, cid: u64) -> Result<Value, Error> {
        let cid = cid.to_string();
        let query = [
            ("bvid", track.id.as_str()),
            ("cid", &cid),
            ("qn", "80"),
            ("fnval", "4048"),
        ];
        self.get("/player/playurl", &query)
    }

    /// 最高 1080p，能到多少取决于账号。
    pub fn video(&self, track: &Track) -> Result<Video, Error> {
        let (view, page) = self.view(track)?;
        let cid = page["cid"].as_u64().ok_or_else(|| bad("该视频无法播放"))?;
        let play = self.streams(track, cid)?;
        let (best, audio) = pick_video(&play["dash"])?;
        let parts = std::iter::once(best).chain(audio).map(part).collect();
        let relay = Relay::open(parts, headers()).map_err(|e| bad(&e.to_string()))?;
        let side = |name| best[name].as_u64().unwrap_or(0) as u32;
        Ok(Video {
            url: relay.url(0),
            audio: audio.map(|_| relay.url(1)),
            headers: Vec::new(),
            size: (side("width"), side("height")),
            duration: page["duration"].as_f64().unwrap_or(0.0),
            chat: view["aid"].as_u64().map(|aid| (cid, aid)),
            relay: Some(Arc::new(relay)),
            live: false,
        })
    }

    pub fn download(
        &self,
        track: &Track,
        path: &Path,
        progress: Progress<'_>,
    ) -> Result<(), Error> {
        let (_, page) = self.view(track)?;
        let cid = page["cid"].as_u64().ok_or_else(|| bad("该视频无法播放"))?;
        let play = self.streams(track, cid)?;
        let (video, audio) = pick_video(&play["dash"])?;
        let parts: Vec<Part> = std::iter::once(video).chain(audio).map(part).collect();
        download::merge(&parts, &headers(), path, progress)
    }

    /// 弹幕和账号的屏蔽规则。个别取不到时用已有的。
    pub fn comments(&self, video: &Video) -> Comments {
        let Some((cid, aid)) = video.chat else {
            return Comments::default();
        };
        let cid = cid.to_string();
        // 每段 6 分钟
        let count = ((video.duration / 360.0).ceil() as usize).clamp(1, MAX_SEGMENTS);
        let next = AtomicUsize::new(1);
        let list = Mutex::new(Vec::new());
        let rules = thread::scope(|scope| {
            for _ in 0..count.min(WORKERS) {
                scope.spawn(|| {
                    loop {
                        let index = next.fetch_add(1, Ordering::Relaxed);
                        if index > count {
                            return;
                        }
                        let index = index.to_string();
                        let query = [("type", "1"), ("oid", &cid), ("segment_index", &index)];
                        if let Ok(data) = self.bytes("/v2/dm/web/seg.so", &query) {
                            lock(&list).extend(danmaku::parse_segment(&data));
                        }
                    }
                });
            }
            self.rules(&cid, aid)
        });
        let mut list = list.into_inner().unwrap_or_else(|e| e.into_inner());
        list.sort_by(|a, b| a.at.total_cmp(&b.at));
        Comments { list, rules }
    }

    /// 账号里的屏蔽词、正则和用户。
    fn account_rules(&self) -> Rules {
        let data = self.get("/dm/filter/user", &[]).unwrap_or_default();
        let all = data["rule"].as_array().map_or(&[][..], Vec::as_slice);
        let of = |kind: u64| {
            (all.iter().filter(move |r| r["type"] == kind)).filter_map(|r| r["filter"].as_str())
        };
        Rules::new(of(0), of(1), of(2))
    }

    /// 直播间另有一份屏蔽词和用户，和账号里的合起来用。
    pub fn live_rules(&self, track: &Track) -> Rules {
        if lock(&self.login).is_none() {
            return Rules::default();
        }
        let mut rules = self.account_rules();
        let url = "https://api.live.bilibili.com/xlive/web-room/v1/index/getInfoByUser";
        let data = self.get_url(url, &[("room_id", &track.id)]);
        let shield = data.unwrap_or_default()["shield_info"].take();
        let list = |name: &str| shield[name].as_array().map_or(&[][..], Vec::as_slice);
        rules.extend(
            list("keyword_list").iter().filter_map(Value::as_str),
            (list("shield_user_list").iter()).filter_map(|u| u["uid"].as_u64()),
        );
        rules
    }

    /// 登录的用户编号和签名用的密钥。没有登录时编号是 0。
    pub(crate) fn identity(&self) -> Result<(u64, String), Error> {
        let (body, _) = self.fetch(&format!("{API}/web-interface/nav"), &[], &self.cookie()?)?;
        let data = &body["data"];
        let key = |name: &str| {
            let url = data["wbi_img"][name].as_str()?;
            let file = url.rsplit('/').next()?;
            file.split('.').next().map(str::to_owned)
        };
        let keys = key("img_url").zip(key("sub_url"));
        let (a, b) = keys.ok_or_else(|| bad("未能取得签名密钥"))?;
        Ok((data["mid"].as_u64().unwrap_or(0), a + &b))
    }

    pub(crate) fn device_id(&self) -> Result<String, Error> {
        let device = self.device()?;
        Ok(device.trim_start_matches("buvid3=").to_owned())
    }

    fn rules(&self, cid: &str, aid: u64) -> Rules {
        if lock(&self.login).is_none() {
            return Rules::default();
        }
        let mut rules = self.account_rules();
        let query = [("type", "1"), ("oid", cid), ("pid", &aid.to_string())];
        if let Ok(data) = self.bytes("/v2/dm/web/view", &query) {
            danmaku::apply_settings(&data, &mut rules);
        }
        rules
    }

    pub fn resolve(&self, track: &Track) -> Result<Stream, Error> {
        let (view, page) = self.view(track)?;
        let pages = view["pages"].as_array().map_or(&[][..], Vec::as_slice);
        let cid = page["cid"].as_u64().ok_or_else(|| bad("该视频无法播放"))?;
        let play = self.streams(track, cid)?;
        let (urls, quality) =
            pick_audio(&play["dash"]).ok_or_else(|| bad("该视频没有可用的音频"))?;
        Ok(Stream {
            urls,
            headers: headers(),
            quality,
            description: view["desc"].as_str().unwrap_or_default().trim().to_owned(),
            views: view["stat"]["view"].as_u64(),
            published: view["pubdate"].as_i64(),
            parts: match pages {
                [] | [_] => Vec::new(),
                pages => (pages.iter())
                    .map(|p| p["part"].as_str().unwrap_or_default().trim().to_owned())
                    .collect(),
            },
            title: None,
            collection: view["ugc_season"]["id"].as_u64().map(collection_id),
        })
    }

    pub fn album(&self, track: &Track) -> Result<Option<Album>, Error> {
        let request = self.agent.get(format!("{API}/web-interface/view"));
        let request = request.header("Referer", REFERER);
        let request = request.header("Cookie", self.cookie()?);
        let response = request.query("bvid", &track.id).call();
        let reply: Result<Reply, _> = response.and_then(|mut r| r.body_mut().read_json());
        let reply = reply.map_err(|e| bad(&e.to_string()))?;
        check(reply.code, &reply.message)?;
        Ok(reply.data.and_then(|view| parse_album(view, &track.id)))
    }
}

/// 视频的资料里和合集有关的部分。合集大时资料有一兆多，只取用得到的，省内存。
#[derive(Deserialize)]
struct Reply {
    code: i64,
    #[serde(default)]
    message: String,
    data: Option<View>,
}

#[derive(Deserialize)]
struct View {
    owner: Person,
    ugc_season: Option<Season>,
}

#[derive(Default, Deserialize)]
struct Person {
    #[serde(default)]
    mid: u64,
    #[serde(default)]
    name: String,
}

#[derive(Deserialize)]
struct Season {
    id: u64,
    #[serde(default)]
    mid: u64,
    title: String,
    #[serde(default)]
    cover: String,
    sections: Vec<Section>,
}

#[derive(Deserialize)]
struct Section {
    #[serde(default)]
    episodes: Vec<Item>,
}

#[derive(Deserialize)]
struct Item {
    bvid: String,
    title: String,
    arc: Archive,
}

#[derive(Deserialize)]
struct Archive {
    #[serde(default)]
    pic: String,
    #[serde(default)]
    duration: u32,
    #[serde(default)]
    author: Person,
}

/// 合集和视频的编号放在一起用，开头加上标记才不会混淆。
fn collection_id(season: u64) -> String {
    format!("season/{season}")
}

/// 从视频 `id` 的资料里读出它所在的合集。只有一个视频的合集和单个视频没有区别，不算。
fn parse_album(view: View, id: &str) -> Option<Album> {
    let (owner, season) = (view.owner.name, view.ugc_season?);
    // 合集里可以有别人的视频，建合集的不一定是这个视频的作者
    let mut all = season.sections.iter().flat_map(|s| &s.episodes);
    let maker = all.find(|item| item.arc.author.mid == season.mid);
    let maker = maker.map(|item| item.arc.author.name.clone());
    let maker = maker.filter(|name| !name.is_empty());
    let mut seen = HashSet::new();
    let items = season.sections.into_iter().flat_map(|s| s.episodes);
    let items = items.filter(|item| !item.bvid.is_empty() && seen.insert(item.bvid.clone()));
    let videos: Vec<Track> = items.map(|item| item.into_track(&owner)).collect();
    let at = videos.iter().position(|t| t.id == id)?;
    if videos.len() < 2 {
        return None;
    }
    let (mid, number) = (season.mid, season.id);
    // 没有设置过封面的，网站给的是一张白底的占位图
    let cover = match season.cover.is_empty() || season.cover.contains("/york-static/") {
        true => videos[at].cover_url.clone(),
        false => secure(&season.cover),
    };
    let entry = Track {
        id: collection_id(number),
        source: Source::Bilibili,
        title: season.title.trim().to_owned(),
        artist: maker.unwrap_or(owner),
        part: 0,
        online: None,
        collection: Some(Collection {
            count: videos.len() as u32,
            at: at as u32,
            video: id.to_owned(),
            ..Collection::default()
        }),
        duration: videos
            .iter()
            .fold(0, |sum, t| sum.saturating_add(t.duration)),
        url: format!("https://space.bilibili.com/{mid}/lists/{number}?type=season"),
        cover_url: cover,
    };
    Some(Album { entry, videos })
}

impl Item {
    fn into_track(self, owner: &str) -> Track {
        let artist = match self.arc.author.name {
            name if name.is_empty() => owner.to_owned(),
            name => name,
        };
        Track {
            url: format!("https://www.bilibili.com/video/{}", self.bvid),
            id: self.bvid,
            source: Source::Bilibili,
            title: self.title.trim().to_owned(),
            artist,
            part: 0,
            online: None,
            collection: None,
            duration: self.arc.duration,
            cover_url: secure(&self.arc.pic),
        }
    }
}

pub(crate) fn headers() -> Vec<(String, String)> {
    vec![
        ("Referer".into(), REFERER.into()),
        ("User-Agent".into(), UA.into()),
    ]
}

/// 画面和声音。没有声音的视频也能看。
fn pick_video(dash: &Value) -> Result<(&Value, Option<&Value>), Error> {
    let best = (dash["video"].as_array().into_iter().flatten())
        .filter(|v| v["id"].as_u64().is_some_and(|id| id <= MAX_QUALITY))
        // 同样清晰时用 AVC，几乎都能硬件解码
        .max_by_key(|v| (v["id"].as_u64(), v["codecid"] == 7))
        .ok_or_else(|| bad("该视频没有可用的画面"))?;
    let audio =
        (dash["audio"].as_array().into_iter().flatten()).max_by_key(|a| a["bandwidth"].as_u64());
    Ok((best, audio))
}

fn part(stream: &Value) -> Part {
    Part::new(addresses(stream))
}

/// 主地址和备用地址，内容相同。
fn addresses(stream: &Value) -> Vec<String> {
    let main = stream["baseUrl"].as_str().or(stream["base_url"].as_str());
    let backup = (stream["backupUrl"].as_array()).or(stream["backup_url"].as_array());
    let backup = backup.into_iter().flatten().filter_map(Value::as_str);
    main.into_iter().chain(backup).map(str::to_owned).collect()
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

fn unwrap(mut body: Value) -> Result<Value, Error> {
    let message = body["message"].as_str().unwrap_or_default();
    check(body["code"].as_i64().unwrap_or(-1), message)?;
    Ok(body["data"].take())
}

/// 接口返回的代码，0 是成功。
fn check(code: i64, message: &str) -> Result<(), Error> {
    match (code, message) {
        (0, _) => Ok(()),
        (-404 | 62002, _) => Err(bad("视频已失效")),
        (_, "") => Err(bad(&format!("未知错误 ({code})"))),
        _ => Err(bad(&format!("{message} ({code})"))),
    }
}

pub(crate) fn bad(message: &str) -> Error {
    Error(format!("Bilibili：{message}"))
}

/// 有无损就用无损，否则用码率最高的。
fn pick_audio(dash: &Value) -> Option<(Vec<String>, String)> {
    let lossless = addresses(&dash["flac"]["audio"]);
    if !lossless.is_empty() {
        return Some((lossless, "FLAC".into()));
    }
    let best = dash["audio"]
        .as_array()?
        .iter()
        .max_by_key(|a| a["bandwidth"].as_u64())?;
    let kbps = best["bandwidth"].as_u64().unwrap_or(0) / 1000;
    let urls = addresses(best);
    (!urls.is_empty()).then(|| (urls, format!("AAC {kbps} kbps")))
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
        online: None,
        collection: None,
        duration: parse_duration(item["duration"].as_str()?)?,
        url: format!("https://www.bilibili.com/video/{id}"),
        cover_url: secure(cover),
    })
}

/// 补全图片地址。
pub(crate) fn secure(url: &str) -> String {
    match url.strip_prefix("//") {
        Some(rest) => format!("https://{rest}"),
        None => url.replacen("http://", "https://", 1),
    }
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
pub(crate) fn plain_text(html: &str) -> String {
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
    use serde_json::json;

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
    fn reads_collections() {
        let episode = |id: &str, name: &str| {
            let mid = if name == "别人" { 9 } else { 1 };
            json!({
                "bvid": id,
                "title": format!("第 {id} 集"),
                "arc": {
                    "duration": 60,
                    "pic": "http://a/b.jpg",
                    "author": { "mid": mid, "name": name },
                },
            })
        };
        let view = |sections: Value| {
            json!({
                "owner": { "name": "作者" },
                "ugc_season": {
                    "id": 7, "mid": 9, "title": "合集", "cover": "", "sections": sections,
                },
            })
        };
        let both = view(json!([
            { "episodes": [episode("a", ""), episode("b", "别人")] },
            { "episodes": [episode("c", ""), episode("a", "")] },
        ]));
        let read =
            |view: &Value, id: &str| parse_album(serde_json::from_value(view.clone()).unwrap(), id);
        let album = read(&both, "b").unwrap();
        assert_eq!(album.entry.cover_url, "https://a/b.jpg");
        for (cover, shown) in [
            (
                "//s1/bfs/templar/york-static/viedeo_material_default.png",
                "https://a/b.jpg",
            ),
            ("http://a/c.jpg", "https://a/c.jpg"),
        ] {
            let mut view = both.clone();
            view["ugc_season"]["cover"] = json!(cover);
            assert_eq!(read(&view, "b").unwrap().entry.cover_url, shown);
        }
        let ids: Vec<_> = album.videos.iter().map(|t| t.id.as_str()).collect();
        assert_eq!(ids, ["a", "b", "c"], "各小节接在一起，重复的只算一次");
        assert_eq!(album.videos[0].artist, "作者");
        assert_eq!(album.videos[1].artist, "别人");
        assert_eq!(
            (album.entry.id.as_str(), album.entry.duration),
            ("season/7", 180)
        );
        assert_eq!(album.entry.artist, "别人", "建合集的人");
        let place = album.entry.collection.unwrap();
        assert_eq!((place.count, place.at, place.video.as_str()), (3, 1, "b"));

        assert!(read(&both, "z").is_none(), "不在里面");
        let one = view(json!([{ "episodes": [episode("a", "")] }]));
        assert!(read(&one, "a").is_none(), "只有一个视频");
        assert!(read(&json!({ "owner": {} }), "a").is_none());
    }

    #[test]
    fn parses_durations() {
        assert_eq!(parse_duration("66:31"), Some(3991));
        assert_eq!(parse_duration("1:02:03"), Some(3723));
        assert_eq!(parse_duration(""), None);
    }
}
