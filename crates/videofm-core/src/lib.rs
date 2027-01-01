//! 各层共用的数据模型，不含任何平台或网络代码。

pub mod files;
pub mod protocol;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Source {
    Bilibili,
    Youtube,
}

impl Source {
    pub fn label(self) -> &'static str {
        match self {
            Source::Bilibili => "Bilibili",
            Source::Youtube => "YouTube",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Track {
    pub id: String,
    pub source: Source,
    pub title: String,
    pub artist: String,
    pub duration: u32,
    pub url: String,
    #[serde(default)]
    pub cover_url: String,
    /// 分集视频的第几集，从 0 开始。
    #[serde(default)]
    pub part: u32,
}

impl Track {
    pub fn same(&self, other: &Track) -> bool {
        self.source == other.source && self.id == other.id
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Favorite {
    pub group: String,
    pub track: Track,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FavMode {
    Loop,
    Sequential,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FavScope {
    Group,
    All,
}

/// 一首播完之后：接着放，还是停住。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum EndBehavior {
    Loop,
    Pause,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Appearance {
    /// 跟随系统的 GTK 配色。
    System,
    Dark,
    Light,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub onboarded: bool,
    pub bilibili: bool,
    pub youtube: bool,
    pub fav_mode: FavMode,
    pub fav_scope: FavScope,
    /// 播放列表随机播放，关闭时按顺序。
    pub queue_shuffle: bool,
    pub end_behavior: EndBehavior,
    pub appearance: Appearance,
    pub show_cover: bool,
    /// 搜索后先列出结果，关闭时直接随机播放。
    pub show_results: bool,
    /// 只搜 Bilibili 的音乐分区。YouTube 没有对应的分区。
    pub music_only: bool,
    /// 搜索时的默认排序方式。
    pub sort: Sort,
    /// 可以用 mpv 看视频。
    pub watch: bool,
    /// 保存视频和封面时直接存到下载目录。
    pub save_directly: bool,
    pub danmaku: Danmaku,
    pub volume: u8,
    pub muted: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            onboarded: false,
            bilibili: true,
            youtube: true,
            fav_mode: FavMode::Loop,
            fav_scope: FavScope::Group,
            queue_shuffle: false,
            end_behavior: EndBehavior::Loop,
            appearance: Appearance::System,
            show_cover: true,
            show_results: true,
            music_only: true,
            sort: Sort::Recommended,
            watch: true,
            save_directly: false,
            danmaku: Danmaku::default(),
            volume: 75,
            muted: false,
        }
    }
}

/// 搜索结果的排序方式。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Sort {
    /// 网站给出的顺序。
    #[default]
    Recommended,
    Views,
    Newest,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Level {
    Low,
    #[default]
    Normal,
    High,
}

/// 看视频时怎样显示弹幕。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Danmaku {
    pub on: bool,
    /// 不透明度，10 到 100。
    pub opacity: u8,
    /// 占画面上方的百分之几：25、50、75 或 100。
    pub area: u8,
    pub speed: Level,
    pub size: Level,
    pub hide_top: bool,
    pub hide_bottom: bool,
    /// 沿用网页上的屏蔽规则。
    pub site_rules: bool,
}

impl Default for Danmaku {
    fn default() -> Self {
        Self {
            on: true,
            opacity: 60,
            area: 25,
            speed: Level::Normal,
            size: Level::Normal,
            hide_top: true,
            hide_bottom: true,
            site_rules: true,
        }
    }
}

/// `75` 显示成 `01:15`，超过一小时显示成 `1:02:03`。
pub fn format_time(seconds: u32) -> String {
    let (h, m, s) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m:02}:{s:02}")
    }
}

/// Unix 秒按本机时区显示成 `2026-12-30 18:05`。
pub fn format_date(seconds: i64) -> Option<String> {
    let time = chrono::DateTime::from_timestamp(seconds, 0)?;
    let time = time.with_timezone(&chrono::Local);
    Some(time.format("%Y-%m-%d %H:%M").to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates() {
        let date = format_date(1_767_182_400).unwrap();
        assert!(date.starts_with("2025-12-31 ") || date.starts_with("2026-01-01 "));
        assert_eq!(date.len(), 16);
        assert_eq!(format_date(i64::MAX), None);
    }

    #[test]
    fn formats_time() {
        assert_eq!(format_time(75), "01:15");
        assert_eq!(format_time(3723), "1:02:03");
    }
}
