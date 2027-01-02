//! 音源：搜索视频，取得音频直链和简介。调用会阻塞，由上层放到后台线程。

mod bilibili;
mod chat;
mod danmaku;
mod download;
mod hls;
mod live;
mod relay;
mod remux;
mod youtube;

pub use bilibili::{Poll, Ticket};
pub use danmaku::{Comment, Comments, Kind, Rules};
pub use download::Progress;
pub use live::OFFLINE;
pub use relay::Relay;

use std::fmt;
use std::path::Path;
use std::sync::Arc;

use videofm_core::{Sort, Source, Track};

/// 每个关键词最多翻到第几页。越往后越不相关。
pub const MAX_PAGE: u32 = 5;

#[derive(Debug, Clone)]
pub struct Stream {
    /// 内容相同的几个地址，前面的不行就用后面的。
    pub urls: Vec<String>,
    pub headers: Vec<(String, String)>,
    pub quality: String,
    pub description: String,
    /// 播放量，取不到时为 `None`。
    pub views: Option<u64>,
    /// 发布时间，Unix 秒。
    pub published: Option<i64>,
    /// 各集的标题，只有一集时为空。
    pub parts: Vec<String>,
    /// 直播间现在的标题，随时会变。
    pub title: Option<String>,
    /// 属于哪个合集，是 [`Album::entry`] 的编号。
    pub collection: Option<String>,
}

/// 一个合集和里面的全部视频。
#[derive(Debug, Clone)]
pub struct Album {
    /// 代表整个合集的一项，停在查询时给的那个视频上。
    pub entry: Track,
    /// 顺序和网站上的一致。
    pub videos: Vec<Track>,
}

/// 看视频需要的地址。
#[derive(Debug, Clone, Default)]
pub struct Video {
    pub url: String,
    /// 声音单独一份时才有。
    pub audio: Option<String>,
    pub headers: Vec<(String, String)>,
    pub size: (u32, u32),
    pub duration: f64,
    /// 取弹幕用的 (cid, aid)，仅 Bilibili 有。
    pub chat: Option<(u64, u64)>,
    /// 地址由它提供，看完之前要留着。
    pub relay: Option<Arc<Relay>>,
    pub live: bool,
}

#[derive(Debug, Clone)]
pub struct Error(pub String);

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Error {}

#[derive(Default)]
pub struct Sources {
    bilibili: bilibili::Bilibili,
    youtube: youtube::Youtube,
}

impl Sources {
    /// 搜索第 `page` 页（从 1 开始），顺序和网站给出的一致。页数超出时返回空列表。
    /// `music` 为只搜音乐分区，仅 Bilibili 支持。
    pub fn search(
        &self,
        source: Source,
        query: &str,
        page: u32,
        music: bool,
        sort: Sort,
    ) -> Result<Vec<Track>, Error> {
        match source {
            Source::Bilibili => self.bilibili.search(query, page, music, sort),
            Source::Youtube => self.youtube.search(query, page, sort),
            Source::BiliLive => self.bilibili.search_live(query, page, sort),
        }
    }

    /// 之后用这个账号访问 Bilibili，`None` 为不登录。
    pub fn set_login(&self, cookie: Option<String>) {
        self.bilibili.set_login(cookie);
    }

    /// 之后用这个浏览器里的登录访问 YouTube，`None` 为不登录。
    pub fn set_browser(&self, browser: Option<String>) {
        self.youtube.set_browser(browser);
    }

    pub fn browsers(&self) -> Vec<String> {
        youtube::browsers()
    }

    /// 浏览器里有没有登录 YouTube。
    pub fn browser_logged_in(&self, browser: &str) -> Result<bool, Error> {
        youtube::logged_in(browser)
    }

    pub fn login_start(&self) -> Result<Ticket, Error> {
        self.bilibili.login_start()
    }

    pub fn login_poll(&self, ticket: &Ticket) -> Result<Poll, Error> {
        self.bilibili.login_poll(ticket)
    }

    /// 查询登录信息对应的账号名，已失效时返回 `None`。
    pub fn account(&self, cookie: &str) -> Result<Option<String>, Error> {
        self.bilibili.account(cookie)
    }

    pub fn resolve(&self, track: &Track) -> Result<Stream, Error> {
        match track.source {
            Source::Bilibili => self.bilibili.resolve(track),
            Source::Youtube => self.youtube.resolve(track),
            Source::BiliLive => self.bilibili.listen_live(track),
        }
    }

    /// 视频所在的合集，不属于任何合集时返回 `None`。只有 Bilibili 有。
    pub fn album(&self, track: &Track) -> Result<Option<Album>, Error> {
        match track.source {
            Source::Bilibili => self.bilibili.album(track),
            Source::Youtube | Source::BiliLive => Ok(None),
        }
    }

    pub fn video(&self, track: &Track) -> Result<Video, Error> {
        match track.source {
            Source::Bilibili => self.bilibili.video(track),
            Source::Youtube => self.youtube.video(track),
            Source::BiliLive => self.bilibili.watch_live(track),
        }
    }

    pub fn comments(&self, video: &Video) -> Comments {
        self.bilibili.comments(video)
    }

    /// 接收直播间的实时弹幕，断开会重连，直到 `alive` 返回假。
    pub fn live_comments(
        &self,
        track: &Track,
        alive: &dyn Fn() -> bool,
        send: &mut dyn FnMut(Comment),
    ) {
        self.bilibili.live_comments(track, alive, send);
    }

    /// 账号在直播间里生效的屏蔽规则。
    pub fn live_rules(&self, track: &Track) -> Rules {
        self.bilibili.live_rules(track)
    }

    /// 下载成 MP4，直到完成或取消才返回。
    pub fn download(
        &self,
        track: &Track,
        path: &Path,
        progress: Progress<'_>,
    ) -> Result<(), Error> {
        match track.source {
            Source::Bilibili => self.bilibili.download(track, path, progress),
            Source::Youtube => self.youtube.download(track, path, progress),
            Source::BiliLive => Err(Error("直播不能下载".into())),
        }
    }
}
