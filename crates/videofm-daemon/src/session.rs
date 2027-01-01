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
    pub results: (Vec<Track>, usize),
    pub history: Vec<Track>,
    pub upcoming: Option<Track>,
    pub pool: Pool,
    pub page: u32,
}
