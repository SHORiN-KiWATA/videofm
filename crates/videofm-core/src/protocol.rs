//! 前端与后台之间的协议：每行一个 JSON。一条请求对应一条回复；
//! 发出 `Watch` 之后，这条连接改为持续收到 [`Push`]。

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::{Favorite, Settings, Sort, Source, Track};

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
        /// `track` 是合集时，从里面的哪个视频开始。不指定则从第一个开始。
        #[serde(default, skip_serializing_if = "Option::is_none")]
        video: Option<String>,
    },
    Play,
    Pause,
    Toggle,
    Next,
    Prev,
    Seek {
        seconds: f64,
    },
    /// 播放历史里的一首。
    PlayHistory {
        track: TrackId,
    },
    /// 从播放历史中删除一条。
    RemoveHistory {
        track: TrackId,
    },
    ClearHistory,
    /// 标记或取消「不感兴趣」，标记的是当前歌曲时换下一首。
    SetDisliked {
        track: Track,
        on: bool,
    },
    /// 开始登录，进度见 [`Status::login`]。Bilibili 是扫码；
    /// YouTube 是使用 `browser` 里已有的登录，取值见 [`Status::browsers`]。
    Login {
        source: Source,
        browser: Option<String>,
    },
    /// 结束登录流程，不影响已经登录的账号。
    CancelLogin,
    Logout {
        source: Source,
    },
    /// 收藏或取消收藏当前歌曲。
    ToggleFavorite,
    AddFavorite {
        track: Track,
        group: String,
    },
    /// 加入播放列表，已经在里面的不重复加。视频属于某个合集时，随后会换成整个合集，
    /// 从这个视频开始放。
    Enqueue {
        tracks: Vec<Track>,
    },
    /// 马上播放播放列表里的一个，不指定则按播放顺序取。
    PlayQueued {
        track: Option<TrackId>,
        /// `track` 是合集时，从里面的哪个视频开始。不指定则接着放。
        #[serde(default, skip_serializing_if = "Option::is_none")]
        video: Option<String>,
    },
    /// 播放列表、收藏或不感兴趣列表里一个合集的全部视频，返回 [`Response::Results`]。
    Collection {
        track: TrackId,
    },
    /// 移出播放列表，不指定则全部清空。给的是合集里的视频时，撤销的是加入它的那一次。
    Dequeue {
        track: Option<TrackId>,
    },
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
    /// 搜索一个音源的第 `page` 页（从 1 开始），返回 [`Response::Results`]。
    Search {
        query: String,
        source: Source,
        page: u32,
        /// 不指定则用设置里的默认方式。
        #[serde(default)]
        sort: Option<Sort>,
    },
    /// 从搜索结果的第 `index` 个开始，按顺序往下播放。
    PlayResults {
        query: String,
        tracks: Vec<Track>,
        index: usize,
    },
    /// 多少分钟后暂停，0 为取消。
    Timer {
        minutes: u32,
    },
    Describe {
        track: Track,
    },
    /// 用 mpv 看当前视频，从听到的位置接着放。
    OpenVideo {
        /// 窗口显示在哪里，见 [`display`]。
        display: Vec<(String, String)>,
    },
    /// 暂停或继续正在看的视频，不关窗口。没有在看时不起作用。
    PauseVideo {
        on: bool,
    },
    /// 关闭视频，接着听。
    CloseVideo,
    /// 下载视频，`path` 是保存的完整路径。
    Download {
        track: Track,
        path: PathBuf,
    },
    CancelDownload {
        track: Track,
    },
    /// 只退出后台，开着的窗口会重新启动它。换新版时用。
    Shutdown,
    /// 退出后台，并关掉窗口。
    Quit,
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
    Results(Vec<Track>),
    Error(String),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Push {
    Status(Box<Status>),
    Frame {
        position: f64,
        levels: Vec<f32>,
    },
    /// 用户要退出，窗口也该关掉。
    Quit,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Details {
    pub quality: String,
    #[serde(default)]
    pub views: Option<u64>,
    /// 发布时间，Unix 秒。
    #[serde(default)]
    pub published: Option<i64>,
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
    Fm {
        query: String,
    },
    Favorites {
        group: Option<String>,
    },
    /// 按顺序播放搜索结果。
    Results {
        query: String,
    },
}

/// 分集视频放到了哪一集。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Part {
    /// 从 1 开始。
    pub number: u32,
    pub count: u32,
    pub title: String,
}

/// 合集放到了哪个视频。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Place {
    pub id: TrackId,
    /// 从 1 开始。
    pub number: u32,
    pub count: u32,
    /// 合集的标题。
    pub title: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Video {
    Opening,
    Playing,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Download {
    pub track: TrackId,
    pub part: u32,
    pub path: PathBuf,
    pub state: DownloadState,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DownloadState {
    /// 进度，0 到 1。
    Running(f32),
    Done,
    Failed(String),
}

/// 当前程序所在的桌面。后台可能是从别处启动的，不知道窗口该开在哪里。
pub fn display() -> Vec<(String, String)> {
    ["WAYLAND_DISPLAY", "DISPLAY", "XAUTHORITY"]
        .into_iter()
        .filter_map(|name| Some((name.to_owned(), std::env::var(name).ok()?)))
        .collect()
}

/// 已登录的账号。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Account {
    pub source: Source,
    /// Bilibili 是账号名，YouTube 是浏览器名。
    pub name: String,
}

/// 正在进行的登录。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Login {
    pub source: Source,
    /// 二维码的内容，取到之前为空。
    pub url: String,
    pub phase: LoginPhase,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LoginPhase {
    Preparing,
    /// 等待扫码。
    Waiting,
    /// 已扫码，等待在手机上确认。
    Scanned,
    Expired,
    Done,
    Failed(String),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Status {
    pub playback: Playback,
    pub mode: Mode,
    pub track: Option<Track>,
    /// 当前视频有多集时才有。
    #[serde(default)]
    pub part: Option<Part>,
    /// 当前视频是从合集里放到的才有。
    #[serde(default)]
    pub collection: Option<Place>,
    /// 正在查刚加入的视频属于哪个合集。
    #[serde(default)]
    pub gathering: bool,
    pub position: f64,
    pub duration: f64,
    /// 当前歌曲是否已收藏。
    pub favorite: bool,
    pub favorites: Vec<Favorite>,
    /// 播放列表，当前视频放完后依次播放，放过的会移出。合集整个放完才移出。
    #[serde(default)]
    pub queue: Vec<Track>,
    /// 搜索过的关键词，最近的在前。
    #[serde(default)]
    pub searches: Vec<String>,
    /// 播放过的歌，按播放先后排列，最近的在最后。
    #[serde(default)]
    pub played: Vec<Track>,
    /// 标记为不感兴趣的，最近的在最后。
    #[serde(default)]
    pub disliked: Vec<Track>,
    /// 正在看视频。
    #[serde(default)]
    pub video: Option<Video>,
    /// 装了 mpv，可以看视频。
    #[serde(default)]
    pub has_mpv: bool,
    /// 正在下载的和最近下载完的。
    #[serde(default)]
    pub downloads: Vec<Download>,
    #[serde(default)]
    pub accounts: Vec<Account>,
    /// 本机能用来登录 YouTube 的浏览器。
    #[serde(default)]
    pub browsers: Vec<String>,
    #[serde(default)]
    pub login: Option<Login>,
    pub settings: Settings,
    /// 定时暂停剩余和总共的秒数。
    pub timer: Option<(u32, u32)>,
    /// 最近一次出错的说明，恢复播放后清空。
    pub error: Option<String>,
}

/// 没有开播时的错误，内容固定，供界面分辨。
pub const OFFLINE: &str = "直播间未开播";
/// 听着的时候下播了。
pub const ENDED: &str = "直播已结束";

impl Status {
    /// 停在没有开播的直播间时，返回要显示的说明。
    pub fn offline(&self) -> Option<&'static str> {
        let idle = matches!(self.playback, Playback::Paused | Playback::Stopped);
        if !idle || self.video.is_some() || !self.track.as_ref().is_some_and(Track::is_live) {
            return None;
        }
        match self.error.as_deref()? {
            OFFLINE => Some("未开播"),
            ENDED => Some("直播已结束"),
            _ => None,
        }
    }

    pub fn can_watch(&self) -> bool {
        self.has_mpv && self.settings.watch
    }

    /// 这一集的下载进度，没有在下载时为 `None`。
    pub fn downloading(&self, track: &Track) -> Option<f32> {
        let mut list = self.downloads.iter();
        list.find_map(|d| match d.state {
            DownloadState::Running(done) if d.track == track.into() && d.part == track.part => {
                Some(done)
            }
            _ => None,
        })
    }

    pub fn queued(&self, track: &Track) -> bool {
        let mut queue = self.queue.iter();
        queue.any(|t| t.stands_for(track.source, &track.id))
    }

    pub fn dislikes(&self, track: &Track) -> bool {
        self.disliked.iter().any(|t| t.same(track))
    }

    pub fn account(&self, source: Source) -> Option<&str> {
        // 直播和视频是同一个账号
        let source = match source {
            Source::BiliLive => Source::Bilibili,
            source => source,
        };
        let account = self.accounts.iter().find(|a| a.source == source)?;
        Some(&account.name)
    }
}
