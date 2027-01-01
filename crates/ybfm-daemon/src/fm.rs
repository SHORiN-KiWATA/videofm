//! 随机 FM 的选歌规则。

use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

use unicode_normalization::UnicodeNormalization;
use ybfm_core::{Track, protocol::TrackId};
use ybfm_source::Hit;

pub const RECOMMEND: &str = "推荐";

/// 没有关键词时从这些里随机挑一个去搜。
const SEEDS: [&str; 8] = [
    "华语流行",
    "日系音乐",
    "city pop",
    "lofi",
    "indie pop",
    "欧美流行",
    "民谣",
    "电子音乐",
];

/// 超过这个时长多半是合集，有足够单曲时就不选。
const LONG: u32 = 12 * 60;
/// 再长就不适合随机播放了。
const TOO_LONG: u32 = 4 * 3600;
/// 更短的多半是片段。
const SHORT: u32 = 60;
/// 播放量低于这个数的去掉。剩得太少时逐步放宽。
const LEAST_PLAYS: u64 = 1000;
/// 筛选之后至少要留这么多，不够就放宽条件。
const ENOUGH: usize = 8;
/// 从最相关的这么多首里随机挑。
const WINDOW: usize = 20;
/// 完全不含关键词，相当于在网站的排名里后退这么多位。
const MISS: f32 = 45.0;

/// 标题里有这些词的是教程、点评或伴奏，不是拿来听的歌。关键词里本来就有的不算。
static TALK: LazyLock<Vec<String>> = LazyLock::new(|| {
    "教程 教学 零基础 入门 音乐基础 音乐设备 学唱 分钟学会 精读 科普 如何 什么是 为什么 快速了解 素材 问答 答疑 解説 \
     reaction 反应 海外の反応 锐评 乐评 点评 解析 解说 解读 赏析 揭秘 吐槽 怎么样 采访 访谈 纪录片 \
     测评 评测 开箱 拆箱 伴奏 ktv 卡拉ok カラオケ ニコカラ karaoke off\u{a0}vocal instrumental 音源 \
     简谱 鼓谱 贝斯谱 吉他谱 扒谱 谱子 花絮 幕后 预告 抢先看 trailer teaser \
     tutorial how\u{a0}to lesson 播放量最高 asmr"
        .split(' ')
        .map(plain)
        .collect()
});

/// 说的是同一件事的词，出现一个就算对上。
static ALIKE: LazyLock<Vec<Vec<String>>> = LazyLock::new(|| {
    [
        "日文 日语 日本語",
        "现场 live 演唱会 concert",
        "翻唱 cover 歌ってみた",
        "原版 原唱 原曲 original",
        "伴奏 instrumental カラオケ",
    ]
    .map(|group| group.split(' ').map(plain).collect())
    .into()
});

/// 修饰用的词，对不上时没有歌名和歌手那么要紧。
static MINOR: LazyLock<HashSet<String>> = LazyLock::new(|| {
    let words = "无损 高音质 完整版 纯音乐 粤语 国语 中文 英文 歌词 钢琴版 吉他 合集 歌单 dj remix 女声 男声";
    let alike = ALIKE.iter().flatten().cloned();
    words.split(' ').map(plain).chain(alike).collect()
});

/// 统一全半角、大小写和繁简，方便比较。
fn plain(text: &str) -> String {
    fast2s::convert(&text.nfkc().collect::<String>().to_lowercase())
}

struct Candidate {
    hit: Hit,
    title: String,
    /// 与关键词的相符程度，0 到 1。
    match_: f32,
    /// 越小越靠前。
    place: f32,
}

/// 把网站给的一批结果筛选、重排，最相关的在前。
///
/// 以网站的相关度排名为基础，标题对不上关键词的往后放；播放量只用来去掉几乎没人看的。
fn rank(query: &str, hits: Vec<Hit>) -> Vec<Track> {
    let query = plain(query);
    let words: Vec<&str> = query.split_whitespace().collect();
    let only_minor = words.iter().all(|w| MINOR.contains(*w));
    let weight = |word: &str| match MINOR.contains(word) && !only_minor {
        true => 1.0,
        false => 2.0,
    };
    let total: f32 = words.iter().map(|w| weight(w)).sum();

    let mut list: Vec<Candidate> = Vec::new();
    for (i, hit) in hits.into_iter().enumerate() {
        let title = plain(&hit.track.title);
        let front = format!("{title} {}", plain(&hit.track.artist));
        let about = plain(&hit.about);
        let score = |word: &&str| {
            let alike = ALIKE.iter().find(|g| g.iter().any(|w| w == word));
            let found = |text: &str| match alike {
                Some(group) => group.iter().any(|w| text.contains(w.as_str())),
                None => text.contains(word),
            };
            let score = match (found(&front), found(&about)) {
                (true, _) => 1.0,
                (_, true) => 0.6,
                _ => 0.0,
            };
            score * weight(word)
        };
        let match_ = words.iter().map(score).sum::<f32>() / total.max(1.0);
        list.push(Candidate {
            hit,
            title,
            match_,
            place: i as f32 + MISS * (1.0 - match_),
        });
    }

    narrow(&mut list, 1, |c| {
        let talk = |w: &&String| c.title.contains(w.as_str()) && !query.contains(w.as_str());
        !c.hit.talk
            && c.hit.track.duration >= SHORT
            && !TALK.iter().any(|w| talk(&w))
            && !is_medley(&c.title, c.hit.track.duration)
    });
    for least in [LEAST_PLAYS, LEAST_PLAYS / 10] {
        if narrow(&mut list, ENOUGH, |c| c.hit.plays >= least) {
            break;
        }
    }
    // lofi 这类词的结果本来就以长的为主，那就不强求单曲
    let single = |c: &Candidate| c.hit.track.duration <= LONG;
    let singles = list.iter().filter(|c| single(c)).count();
    let good = list.iter().filter(|c| single(c) && c.match_ >= 0.6).count();
    if good >= ENOUGH || singles * 2 >= list.len() {
        narrow(&mut list, 1, single);
    } else {
        narrow(&mut list, 1, |c| c.hit.track.duration <= TOO_LONG);
    }

    // 同一个人的多了就往后放，除非搜的就是他
    let mut count: HashMap<String, usize> = HashMap::new();
    for c in &mut list {
        let artist = plain(&c.hit.track.artist);
        if !words.iter().any(|w| artist.contains(w)) {
            let n = count.entry(artist).or_default();
            *n += 1;
            c.place += 4.0 * n.saturating_sub(2) as f32;
        }
    }
    list.sort_by(|a, b| a.place.total_cmp(&b.place));
    let best = list.iter().map(|c| c.match_).fold(0.0, f32::max);
    if !narrow(&mut list, ENOUGH, |c| c.match_ >= best - 0.45) {
        list.truncate(ENOUGH);
    }
    list.into_iter().map(|c| c.hit.track).collect()
}

/// 只留下符合条件的；剩下的不到 `least` 个时保持原样，返回 `false`。
fn narrow(
    list: &mut Vec<Candidate>,
    least: usize,
    mut keep: impl FnMut(&Candidate) -> bool,
) -> bool {
    let kept: Vec<bool> = list.iter().map(&mut keep).collect();
    let enough = kept.iter().filter(|k| **k).count() >= least;
    if enough {
        let mut kept = kept.into_iter();
        list.retain(|_| kept.next().unwrap_or(true));
    }
    enough
}

/// “百大金曲”“50 首”却平均不到一分钟一首，是片段拼接。
fn is_medley(title: &str, duration: u32) -> bool {
    let number = |text: &str| text.parse::<u32>().ok().filter(|n| (5..=1000).contains(n));
    let before = title.split(['首', '大']).rev().skip(1).find_map(|part| {
        let part = part.trim_end();
        let digits = part.trim_end_matches(|c: char| c.is_ascii_digit());
        number(&part[digits.len()..])
    });
    let after = || {
        let rest = title.split_once("top")?.1.trim_start();
        let end = rest.find(|c: char| !c.is_ascii_digit());
        number(&rest[..end.unwrap_or(rest.len())])
    };
    before.or_else(after).is_some_and(|n| duration < n * 60)
}

#[derive(Default)]
pub struct Pool {
    /// 等着播放的，以及各自在那一批里的名次。
    waiting: Vec<(usize, Track)>,
    /// 这次 FM 里已经出现过的。
    seen: HashSet<TrackId>,
    titles: HashSet<String>,
}

impl Pool {
    /// 加入一个网站对 `query` 的一批结果。
    pub fn add(&mut self, query: &str, mut found: Vec<Hit>) {
        // 筛掉的也记下来，免得下次单独混进来
        found.retain(|hit| self.seen.insert(TrackId::from(&hit.track)));
        for (place, track) in rank(query, found).into_iter().enumerate() {
            let title: String = (plain(&track.title).chars())
                .filter(|c| c.is_alphanumeric())
                .collect();
            if title.is_empty() || self.titles.insert(title) {
                self.waiting.push((place, track));
            }
        }
        // 两个网站的结果按名次交错
        self.waiting.sort_by_key(|(place, _)| *place);
    }

    /// 从最相关的那些里随机取一首。
    pub fn take(&mut self) -> Option<Track> {
        let near = self.waiting.len().min(WINDOW);
        (near > 0).then(|| self.waiting.remove(fastrand::usize(..near)).1)
    }

    pub fn is_empty(&self) -> bool {
        self.waiting.is_empty()
    }

    /// 全部放过一遍之后，允许重新出现。
    pub fn forget(&mut self) {
        self.seen.clear();
        self.titles.clear();
    }

    pub fn retain(&mut self, mut keep: impl FnMut(&Track) -> bool) {
        self.waiting.retain(|(_, track)| keep(track));
    }
}

pub fn search_words(query: &str) -> &str {
    if query == RECOMMEND {
        SEEDS[fastrand::usize(..SEEDS.len())]
    } else {
        query
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ybfm_core::Source;

    fn hit(id: u32, title: &str, duration: u32, plays: u64) -> Hit {
        let track = Track {
            id: id.to_string(),
            source: Source::Bilibili,
            title: title.into(),
            artist: format!("作者{id}"),
            duration,
            url: String::new(),
            cover_url: String::new(),
        };
        Hit {
            track,
            plays,
            about: String::new(),
            talk: false,
        }
    }

    fn songs(ids: std::ops::Range<u32>) -> Vec<Hit> {
        ids.map(|i| hit(i, &format!("晴天 {i}"), 200, 5000))
            .collect()
    }

    fn titles(query: &str, hits: Vec<Hit>) -> Vec<String> {
        rank(query, hits).into_iter().map(|t| t.title).collect()
    }

    #[test]
    fn prefers_songs_and_never_repeats() {
        let mut found = songs(0..10);
        found.extend((10..14).map(|i| hit(i, "晴天合集", 9000, 1_000_000)));
        let mut pool = Pool::default();
        pool.add("晴天", found.clone());
        pool.add("晴天", found);
        let taken: Vec<_> = std::iter::from_fn(|| pool.take()).collect();
        assert!(taken.iter().all(|t| t.duration == 200));
        assert_eq!(taken.len(), 10);
    }

    #[test]
    fn keeps_long_ones_when_they_are_the_norm() {
        let found = (0..10).map(|i| hit(i, &format!("lofi {i}"), 3600, 5000));
        assert_eq!(rank("lofi", found.collect()).len(), 10);
    }

    #[test]
    fn orders_by_relevance_not_plays() {
        let mut found = vec![hit(90, "别的歌", 200, 90_000_000)];
        found.extend(songs(0..9));
        let order = titles("晴天", found);
        assert_eq!(order[0], "晴天 0");
        assert!(!order.contains(&"别的歌".to_owned()));
    }

    #[test]
    fn drops_what_hardly_anyone_played() {
        let mut found = songs(0..10);
        found.insert(0, hit(90, "晴天 冷门", 200, 30));
        assert_eq!(titles("晴天", found).len(), 10);
        // 本来就少的词，冷门的也留着
        let rare = vec![hit(1, "晴天", 200, 30), hit(2, "晴天 二", 200, 5)];
        assert_eq!(titles("晴天", rare).len(), 2);
    }

    #[test]
    fn drops_lessons_unless_asked() {
        let mut found = songs(0..9);
        found.push(hit(90, "晴天 吉他教學", 200, 5000));
        found.push(hit(91, "盘点50首晴天", 300, 5000));
        assert_eq!(titles("晴天", found.clone()).len(), 9);
        assert!(titles("晴天 教学", found).contains(&"晴天 吉他教學".to_owned()));
    }

    #[test]
    fn sees_through_scripts_and_width() {
        let mut found = songs(0..9);
        found.insert(0, hit(90, "ＪＡＹ 陳奕迅 演唱會", 200, 5000));
        assert_eq!(titles("陈奕迅 现场", found)[0], "ＪＡＹ 陳奕迅 演唱會");
    }

    #[test]
    fn spots_medleys() {
        assert!(is_medley("50大金曲 一次听完", 400));
        assert!(is_medley("spotify top 30", 400));
        assert!(!is_medley("50首合集", 9000));
        assert!(!is_medley("大城小事", 200));
    }
}
