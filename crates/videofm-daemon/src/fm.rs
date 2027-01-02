//! 随机 FM 的选歌。结果和顺序都听网站的，这里只负责随机、不重复。

use std::collections::HashSet;

use serde::{Deserialize, Serialize};
use videofm_core::{Track, protocol::TrackId};

pub const RECOMMEND: &str = "推荐";

/// 没有关键词时从这些里随机挑一个去搜。
const SEEDS: [&str; 8] = [
    "华语流行歌曲",
    "日系音乐",
    "city pop 音乐",
    "lofi 音乐",
    "indie pop 音乐",
    "欧美流行歌曲",
    "民谣歌曲",
    "电子音乐",
];

/// 从最靠前的这么多首里随机挑。
const WINDOW: usize = 20;

#[derive(Clone, Default, Serialize, Deserialize)]
pub struct Pool {
    /// 等着播放的，以及各自在那一批里的名次。
    waiting: Vec<(usize, Track)>,
    /// 这次 FM 里已经出现过的。
    seen: HashSet<TrackId>,
}

impl Pool {
    /// 加入一个网站的一批结果。两个网站的按名次交错。
    pub fn add(&mut self, found: Vec<Track>) {
        for (place, track) in found.into_iter().enumerate() {
            if self.seen.insert(TrackId::from(&track)) {
                self.waiting.push((place, track));
            }
        }
        self.waiting.sort_by_key(|(place, _)| *place);
    }

    /// 从最靠前的那些里随机取一首。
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
    }

    /// 丢掉还没放的，以后可以再搜到。
    pub fn discard(&mut self) {
        for (_, track) in self.waiting.drain(..) {
            self.seen.remove(&TrackId::from(&track));
        }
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
    use videofm_core::Source;

    fn tracks(source: Source, ids: std::ops::Range<u32>) -> Vec<Track> {
        ids.map(|i| Track {
            id: i.to_string(),
            source,
            title: i.to_string(),
            artist: String::new(),
            duration: 200,
            part: 0,
            online: None,
            collection: None,
            url: String::new(),
            cover_url: String::new(),
        })
        .collect()
    }

    fn take_all(pool: &mut Pool) -> Vec<Track> {
        std::iter::from_fn(|| pool.take()).collect()
    }

    #[test]
    fn keeps_everything_once() {
        let mut pool = Pool::default();
        pool.add(tracks(Source::Bilibili, 0..50));
        pool.add(tracks(Source::Bilibili, 30..60));
        assert_eq!(take_all(&mut pool).len(), 60);
        pool.add(tracks(Source::Bilibili, 0..60));
        assert!(pool.is_empty());
        pool.forget();
        pool.add(tracks(Source::Bilibili, 0..60));
        pool.take();
        pool.discard();
        pool.add(tracks(Source::Bilibili, 0..60));
        assert_eq!(take_all(&mut pool).len(), 59, "只有放过的不再出现");
    }

    #[test]
    fn starts_near_the_top_of_both_sites() {
        let mut pool = Pool::default();
        pool.add(tracks(Source::Bilibili, 0..50));
        pool.add(tracks(Source::Youtube, 0..50));
        for n in 0..10 {
            let track = pool.take().unwrap();
            assert!(track.id.parse::<u32>().unwrap() < 10 + n, "{track:?}");
        }
    }
}
