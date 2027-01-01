//! 随机 FM 的选歌规则。

use std::collections::{HashSet, VecDeque};

use ybfm_core::{Track, protocol::TrackId};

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
const ENOUGH: usize = 5;

#[derive(Default)]
pub struct Pool {
    waiting: VecDeque<Track>,
    /// 这次 FM 里已经出现过的。
    seen: HashSet<TrackId>,
}

impl Pool {
    pub fn add(&mut self, found: Vec<Track>) {
        let mut fresh: Vec<Track> = found
            .into_iter()
            .filter(|t| self.seen.insert(TrackId::from(t)))
            .collect();
        if fresh.iter().filter(|t| t.duration <= LONG).count() >= ENOUGH {
            fresh.retain(|t| t.duration <= LONG);
        }
        self.waiting.extend(fresh);
        fastrand::shuffle(self.waiting.make_contiguous());
    }

    pub fn take(&mut self) -> Option<Track> {
        self.waiting.pop_front()
    }

    pub fn is_empty(&self) -> bool {
        self.waiting.is_empty()
    }

    /// 全部放过一遍之后，允许重新出现。
    pub fn forget(&mut self) {
        self.seen.clear();
    }

    pub fn retain(&mut self, keep: impl FnMut(&Track) -> bool) {
        self.waiting.retain(keep);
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

    fn track(id: u32, duration: u32) -> Track {
        Track {
            id: id.to_string(),
            source: Source::Bilibili,
            title: String::new(),
            artist: String::new(),
            duration,
            url: String::new(),
            cover_url: String::new(),
        }
    }

    #[test]
    fn prefers_songs_and_never_repeats() {
        let mut pool = Pool::default();
        let found: Vec<_> = (0..10)
            .map(|i| track(i, if i < 6 { 200 } else { 9000 }))
            .collect();
        pool.add(found.clone());
        pool.add(found);
        let mut count = 0;
        while let Some(t) = pool.take() {
            assert_eq!(t.duration, 200);
            count += 1;
        }
        assert_eq!(count, 6);
    }

    #[test]
    fn keeps_long_ones_when_nothing_else() {
        let mut pool = Pool::default();
        pool.add(vec![track(1, 9000), track(2, 200)]);
        assert!(pool.take().is_some() && pool.take().is_some() && pool.is_empty());
    }
}
