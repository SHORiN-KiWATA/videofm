//! 前端与后台之间的协议：每行一个 JSON。一条请求对应一条回复；
//! 发出 `Watch` 之后，这条连接改为持续收到 [`Push`]。

use serde::{Deserialize, Serialize};

use crate::{Favorite, Settings, Source, Track};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "cmd", rename_all = "snake_case")]
pub enum Request {
    Status,
    /// 持续接收状态；`spectrum` 为真时还有频谱。
    Watch {
        spectrum: bool,
    },
    /// 按关键词开始随机 FM。空关键词表示推荐。
    Fm {
        query: String,
    },
    /// 播放收藏：`track` 指定从哪首开始，`group` 限定分组。
    PlayFavorites {
        group: Option<String>,
        track: Option<TrackId>,
    },
    Play,
    Pause,
    Toggle,
    Next,
    Prev,
    Seek {
        seconds: f64,
    },
    /// 收藏或取消收藏当前歌曲。
    ToggleFavorite,
    RemoveFavorites {
        tracks: Vec<TrackId>,
    },
    RenameGroup {
        from: String,
        to: String,
    },
    SetSettings {
        settings: Settings,
    },
    /// 删除一条搜索历史，不指定则全部清空。
    ForgetSearches {
        query: Option<String>,
    },
    /// 多少分钟后暂停，0 为取消。
    Timer {
        minutes: u32,
    },
    Describe {
        track: TrackId,
    },
    Shutdown,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct TrackId {
    pub source: Source,
    pub id: String,
}

impl From<&Track> for TrackId {
    fn from(track: &Track) -> Self {
        Self {
            source: track.source,
            id: track.id.clone(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Response {
    Ok(Box<Status>),
    Details(Details),
    Error(String),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Push {
    Status(Box<Status>),
    Frame { position: f64, levels: Vec<f32> },
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Details {
    pub quality: String,
    pub description: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Playback {
    Stopped,
    Loading,
    Playing,
    Paused,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Mode {
    Fm { query: String },
    Favorites { group: Option<String> },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Status {
    pub playback: Playback,
    pub mode: Mode,
    pub track: Option<Track>,
    pub position: f64,
    pub duration: f64,
    /// 当前歌曲是否已收藏。
    pub favorite: bool,
    pub favorites: Vec<Favorite>,
    /// 搜索过的关键词，最近的在前。
    #[serde(default)]
    pub searches: Vec<String>,
    pub settings: Settings,
    /// 定时暂停剩余和总共的秒数。
    pub timer: Option<(u32, u32)>,
    /// 最近一次出错的说明，恢复播放后清空。
    pub error: Option<String>,
}
