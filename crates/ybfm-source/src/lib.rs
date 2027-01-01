//! 音源：搜索视频，取得音频直链和简介。调用会阻塞，由上层放到后台线程。

mod bilibili;
mod youtube;

use std::fmt;

use ybfm_core::{Source, Track};

/// 每个关键词最多翻到第几页。越往后越不相关。
pub const MAX_PAGE: u32 = 5;

/// 搜到的一首歌，按网站给出的相关度排列。
#[derive(Debug, Clone)]
pub struct Hit {
    pub track: Track,
    /// 播放量，不知道时为 0。
    pub plays: u64,
    /// 标签和简介，用来判断是否与关键词相关。
    pub about: String,
    /// 网站归为教学或乐评，不是音乐本身。
    pub talk: bool,
}

#[derive(Debug, Clone)]
pub struct Stream {
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub quality: String,
    pub description: String,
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
}

impl Sources {
    /// 搜索第 `page` 页（从 1 开始）。页数超出时返回空列表。
    pub fn search(&self, source: Source, query: &str, page: u32) -> Result<Vec<Hit>, Error> {
        match source {
            Source::Bilibili => self.bilibili.search(query, page),
            Source::Youtube => youtube::search(query, page),
        }
    }

    pub fn resolve(&self, track: &Track) -> Result<Stream, Error> {
        match track.source {
            Source::Bilibili => self.bilibili.resolve(track),
            Source::Youtube => youtube::resolve(track),
        }
    }
}
