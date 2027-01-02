//! 后台退出后要记住的播放进度。

use serde::{Deserialize, Serialize};
use videofm_core::{Track, protocol::Mode};

use crate::fm::Pool;

#[derive(Serialize, Deserialize)]
pub struct Session {
    pub mode: Mode,
    pub track: Option<Track>,
    pub position: f64,
    pub duration: f64,
    pub parts: Vec<String>,
    pub picked: bool,
    pub aside: Option<Track>,
    pub queue: Vec<Track>,
    /// 见 [`crate::Engine`] 里同名的两项。
    #[serde(default)]
    pub running: Option<String>,
    #[serde(default)]
    pub shelf: Option<Shelf>,
    pub results: (Vec<Track>, usize),
    pub history: Vec<Track>,
    pub upcoming: Option<Track>,
    pub pool: Pool,
    pub page: u32,
}

/// 收藏里的合集放到了哪里。
#[derive(Clone, Serialize, Deserialize)]
pub struct Shelf {
    pub id: String,
    pub at: usize,
    /// 第 `at` 个视频的编号，合集更新后靠它找回位置。
    pub video: String,
}
