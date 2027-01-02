//! 播放列表、收藏和不感兴趣列表里的合集各有哪些视频。
//!
//! 一个合集可能有几百个视频，单独存成文件，不跟着播放进度反复写，也不随状态推送。

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use videofm_core::{Collection, Track};

use crate::Store;

/// 合集随时会更新，查过这么久之后，开始播放时再查一次。
const FRESH: Duration = Duration::from_secs(30 * 60);

struct Album {
    videos: Vec<Track>,
    /// 这次运行期间上一次查询的时刻。
    checked: Option<Instant>,
}

#[derive(Default)]
pub struct Albums(HashMap<String, Album>);

impl Albums {
    /// 准备好 `entry` 的视频。返回假表示没有存过，先用已知的一个视频顶替，还要再查。
    pub fn ready(&mut self, store: &Store, entry: &Track) -> bool {
        if self.0.contains_key(&entry.id) {
            return true;
        }
        let saved = store.load_album(&entry.id).unwrap_or_else(|e| {
            eprintln!("合集读取失败：{e}");
            None
        });
        let saved = saved.filter(|list| !list.is_empty());
        let known = saved.is_some();
        let videos = saved.unwrap_or_else(|| {
            let video = entry.collection.as_ref().map(|c| c.video.clone());
            let id = video.unwrap_or_default();
            vec![Track {
                url: format!("https://www.bilibili.com/video/{id}"),
                id,
                collection: None,
                ..entry.clone()
            }]
        });
        let album = Album {
            videos,
            checked: None,
        };
        self.0.insert(entry.id.clone(), album);
        known
    }

    /// 旧版不认识合集，存回来的只剩编号和标题，照存过的视频补上。
    pub fn revive(&mut self, store: &Store, entry: &mut Track) {
        if entry.collection.is_some() {
            return;
        }
        if let Ok(Some(videos)) = store.load_album(&entry.id)
            && let Some(first) = videos.first()
        {
            entry.collection = Some(Collection {
                count: videos.len() as u32,
                video: first.id.clone(),
                ..Collection::default()
            });
        }
    }

    pub fn put(&mut self, store: &Store, id: &str, videos: Vec<Track>) {
        if self.videos(id) != videos {
            // 没存上也能用，下次启动再查
            if let Err(e) = store.save_album(id, &videos) {
                eprintln!("合集保存失败：{e}");
            }
        }
        let album = Album {
            videos,
            checked: Some(Instant::now()),
        };
        self.0.insert(id.to_owned(), album);
    }

    pub fn videos(&self, id: &str) -> &[Track] {
        self.0.get(id).map_or(&[], |a| &a.videos)
    }

    /// 是否该重新查询。返回真之后，一段时间里不再返回真。
    pub fn outdated(&mut self, id: &str) -> bool {
        let Some(album) = self.0.get_mut(id) else {
            return false;
        };
        let old = album.checked.is_none_or(|at| at.elapsed() > FRESH);
        if old {
            album.checked = Some(Instant::now());
        }
        old
    }

    /// 只留下还用得到的。
    pub fn keep(&mut self, store: &Store, used: &HashSet<&str>) {
        self.0.retain(|id, _| {
            let keep = used.contains(id.as_str());
            if !keep && let Err(e) = store.remove_album(id) {
                eprintln!("合集删除失败：{e}");
            }
            keep
        });
    }
}
