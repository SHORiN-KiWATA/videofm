use serde::{Deserialize, Serialize};
use std::fmt;
use std::str::FromStr;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Source {
    Youtube,
    Bilibili,
    Direct,
}

impl fmt::Display for Source {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Source::Youtube => write!(f, "youtube"),
            Source::Bilibili => write!(f, "bilibili"),
            Source::Direct => write!(f, "direct"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SearchSource {
    Youtube,
    Bilibili,
    All,
}

impl FromStr for SearchSource {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.to_ascii_lowercase().as_str() {
            "yt" | "youtube" => Ok(SearchSource::Youtube),
            "bili" | "bilibili" | "b" => Ok(SearchSource::Bilibili),
            "all" | "both" => Ok(SearchSource::All),
            _ => Err(format!("invalid source '{s}'; expected yt, bili, or all")),
        }
    }
}

impl fmt::Display for SearchSource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SearchSource::Youtube => write!(f, "yt"),
            SearchSource::Bilibili => write!(f, "bili"),
            SearchSource::All => write!(f, "all"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum PlayMode {
    #[default]
    Sequential,
    Loop,
    Single,
    Shuffle,
}

impl PlayMode {
    pub fn next_cycle(self) -> Self {
        match self {
            PlayMode::Sequential => PlayMode::Loop,
            PlayMode::Loop => PlayMode::Single,
            PlayMode::Single => PlayMode::Shuffle,
            PlayMode::Shuffle => PlayMode::Sequential,
        }
    }

    pub fn label_zh(self) -> &'static str {
        match self {
            PlayMode::Sequential => "顺序",
            PlayMode::Loop => "循环",
            PlayMode::Single => "单曲",
            PlayMode::Shuffle => "随机",
        }
    }
}

impl FromStr for PlayMode {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.to_ascii_lowercase().as_str() {
            "sequential" | "seq" | "order" | "normal" => Ok(PlayMode::Sequential),
            "loop" | "repeat" | "all" => Ok(PlayMode::Loop),
            "single" | "one" | "repeat-one" => Ok(PlayMode::Single),
            "shuffle" | "random" => Ok(PlayMode::Shuffle),
            _ => Err(format!(
                "invalid play mode '{s}'; expected sequential, loop, single, or shuffle"
            )),
        }
    }
}

impl fmt::Display for PlayMode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PlayMode::Sequential => write!(f, "sequential"),
            PlayMode::Loop => write!(f, "loop"),
            PlayMode::Single => write!(f, "single"),
            PlayMode::Shuffle => write!(f, "shuffle"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Track {
    pub id: String,
    pub source: Source,
    pub title: String,
    pub artist: String,
    pub duration_sec: Option<u64>,
    pub url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cover_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audio_quality: Option<String>,
}

impl Track {
    pub fn format_duration(&self) -> String {
        match self.duration_sec {
            Some(sec) => format_seconds(sec),
            None => "--:--".to_string(),
        }
    }
}

pub fn format_seconds(sec: u64) -> String {
    let h = sec / 3600;
    let m = (sec % 3600) / 60;
    let s = sec % 60;
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m:02}:{s:02}")
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct RadioState {
    pub enabled: bool,
    pub seed: Option<String>,
    pub source: Option<SearchSource>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PlaybackState {
    Playing,
    Paused,
    Stopped,
    Loading,
}

impl fmt::Display for PlaybackState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PlaybackState::Playing => write!(f, "playing"),
            PlaybackState::Paused => write!(f, "paused"),
            PlaybackState::Stopped => write!(f, "stopped"),
            PlaybackState::Loading => write!(f, "loading"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActionEvent {
    pub revision: u64,
    pub timestamp_ms: u64,
    pub summary: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StatusSnapshot {
    pub state: PlaybackState,
    pub current_index: Option<usize>,
    pub current_track: Option<Track>,
    pub position_sec: Option<f64>,
    pub duration_sec: Option<f64>,
    pub volume: u32,
    pub mode: PlayMode,
    pub radio: RadioState,
    pub queue_len: usize,
    pub daemon_pid: u32,
    pub mpv_pid: Option<u32>,
    #[serde(default)]
    pub revision: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_action: Option<ActionEvent>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stream_quality: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct AppConfig {
    pub cookies_from_browser: Option<String>,
    pub default_source: Option<SearchSource>,
    pub default_volume: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "cmd", rename_all = "snake_case")]
pub enum DaemonRequest {
    Ping,
    Status,
    FullState,
    Play {
        track: Option<Track>,
        index: Option<usize>,
    },
    Add {
        tracks: Vec<Track>,
        play_next: bool,
    },
    Pause,
    Resume,
    Toggle,
    Stop,
    Next,
    Prev,
    Seek {
        target: f64,
        relative: bool,
    },
    Volume {
        value: Option<i32>,
        relative: bool,
    },
    Mode {
        mode: Option<PlayMode>,
    },
    QueueList,
    QueueRemove {
        index: usize,
    },
    QueueMove {
        from: usize,
        to: usize,
    },
    QueueClear,
    RadioStart {
        seed: Option<String>,
        source: SearchSource,
        tracks: Vec<Track>,
    },
    RadioStop,
    Shutdown,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DaemonResponse {
    pub ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<StatusSnapshot>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub queue: Option<Vec<Track>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub current_index: Option<usize>,
}

impl DaemonResponse {
    pub fn ok_status(status: StatusSnapshot, message: impl Into<String>) -> Self {
        Self {
            ok: true,
            message: Some(message.into()),
            error: None,
            status: Some(status),
            queue: None,
            current_index: None,
        }
    }

    pub fn ok_message(message: impl Into<String>) -> Self {
        Self {
            ok: true,
            message: Some(message.into()),
            error: None,
            status: None,
            queue: None,
            current_index: None,
        }
    }

    pub fn err(error: impl Into<String>) -> Self {
        Self {
            ok: false,
            message: None,
            error: Some(error.into()),
            status: None,
            queue: None,
            current_index: None,
        }
    }
}
