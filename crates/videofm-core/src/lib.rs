//! 各层共用的数据模型，不含任何平台或网络代码。

pub mod files;
pub mod protocol;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Source {
    Bilibili,
    Youtube,
    BiliLive,
}

impl Source {
    pub const ALL: [Source; 3] = [Source::Bilibili, Source::Youtube, Source::BiliLive];

    /// 直播没有时长，不能跳转，也不会自己放完。
    pub fn is_live(self) -> bool {
        self == Source::BiliLive
    }

    pub fn label(self) -> &'static str {
        match self {
            Source::Bilibili => "Bilibili",
            Source::Youtube => "YouTube",
            Source::BiliLive => "Bili 直播",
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
    /// 搜到时直播间的人气，没有开播时为空。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub online: Option<u32>,
    /// 这一项是一整个合集时才有，这时标题、封面和时长等都是合集的。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub collection: Option<Collection>,
}

/// 一个合集放到了哪里。里面的视频另外存放，见 [`protocol::Request::Collection`]。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Collection {
    /// 一共有几个视频。
    pub count: u32,
    /// 接下来从第几个开始放，从 0 开始。
    pub at: u32,
    /// 那个视频的编号。
    pub video: String,
    /// 从那个视频的第几集开始放。
    #[serde(default)]
    pub part: u32,
    /// 用户是通过加入哪几个视频加进来的。整个加进来的记合集自己的编号。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub added: Vec<String>,
    /// 直接播放其中一个视频时带进来的，改听别的就移出。
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub visiting: bool,
}

impl Collection {
    /// 显示用的说明：还没有指定从哪里放时是总数，否则是放到第几个。
    pub fn label(&self) -> String {
        match self.at == 0 && self.added.is_empty() && !self.visiting {
            true => format!("{} 个视频", self.count),
            false => format!("第 {}/{} 个", (self.at + 1).min(self.count), self.count),
        }
    }
}

impl Track {
    pub fn same(&self, other: &Track) -> bool {
        self.source == other.source && self.id == other.id
    }

    /// 是这个视频，或者是通过它加进来的合集。
    pub fn stands_for(&self, source: Source, id: &str) -> bool {
        let added = self.collection.iter().flat_map(|c| &c.added);
        self.source == source && (self.id == id || added.into_iter().any(|v| v == id))
    }

    pub fn is_live(&self) -> bool {
        self.source.is_live()
    }

    /// 分集视频带上这一集的标题 `part`。
    pub fn full_title(&self, part: Option<&str>) -> String {
        match part {
            Some(part) => format!("{} P{} {part}", self.title, self.part + 1),
            None => self.title.clone(),
        }
    }

    /// 显示用的时长，直播没有时长。
    pub fn length(&self) -> String {
        match self.is_live() {
            true => "直播".into(),
            false => format_time(self.duration),
        }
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
    pub bili_live: bool,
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
            bili_live: true,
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

impl Settings {
    pub fn set_source(&mut self, source: Source, on: bool) {
        let setting = match source {
            Source::Bilibili => &mut self.bilibili,
            Source::Youtube => &mut self.youtube,
            Source::BiliLive => &mut self.bili_live,
        };
        *setting = on;
    }

    pub fn has_source(&self, source: Source) -> bool {
        match source {
            Source::Bilibili => self.bilibili,
            Source::Youtube => self.youtube,
            Source::BiliLive => self.bili_live,
        }
    }

    /// 已开启的音源。
    pub fn sources(&self) -> Vec<Source> {
        let all = Source::ALL.into_iter();
        all.filter(|s| self.has_source(*s)).collect()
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

/// 网站给的北京时间，例如 `2026-12-30 18:05:00`，换成 Unix 秒。
pub fn parse_beijing_time(text: &str) -> Option<i64> {
    let time = chrono::NaiveDateTime::parse_from_str(text, "%Y-%m-%d %H:%M:%S").ok()?;
    Some(time.and_utc().timestamp() - 8 * 3600)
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
