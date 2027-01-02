//! 引擎里和合集有关的部分：并成一项加入播放列表、记住放到了哪里、更新内容。

use std::collections::HashSet;
use std::thread;

use videofm_core::Track;
use videofm_core::protocol::{Playback, TrackId};
use videofm_source::{Album, Error};

use super::{Engine, Message};

impl Engine {
    pub(super) fn video_index(&self, id: &str, video: &str) -> Option<usize> {
        self.albums.videos(id).iter().position(|t| t.id == video)
    }

    /// 合集 `id` 里从第 `from` 个往后，第一个没有标记不感兴趣的。
    pub(super) fn wanted_from(&self, id: &str, from: usize) -> Option<usize> {
        let videos = self.albums.videos(id).iter().enumerate().skip(from);
        let mut videos = videos.filter(|(_, t)| !self.dislikes(t));
        videos.next().map(|(i, _)| i)
    }

    /// 第 `at` 个之前最近的一个。
    pub(super) fn wanted_before(&self, id: &str, at: usize) -> Option<usize> {
        let videos = self.albums.videos(id).iter().enumerate().take(at);
        let mut videos = videos.rev().filter(|(_, t)| !self.dislikes(t));
        videos.next().map(|(i, _)| i)
    }

    /// 正在放的合集在播放列表里的位置。
    pub(super) fn running_index(&self) -> Option<usize> {
        let id = self.running.as_ref()?;
        self.queue.iter().position(|t| t.id == *id)
    }

    /// 播放列表里的合集从第 `from` 个往后该放哪个。特意加进来的，标记过不感兴趣也放。
    pub(super) fn queued_from(&self, entry: &Track, from: usize) -> Option<usize> {
        let added = &entry.collection.as_ref()?.added;
        let videos = self.albums.videos(&entry.id).iter().enumerate().skip(from);
        let mut videos = videos.filter(|(_, t)| !self.dislikes(t) || added.contains(&t.id));
        videos.next().map(|(i, _)| i)
    }

    /// 合集放完第 `at` 个之后从第几个接着找。放着的那个已经从合集里删掉时，
    /// 第 `at` 个就是它后面的。
    pub(super) fn after(&self, id: &str, at: usize, video: &str) -> usize {
        let here = self.albums.videos(id).get(at);
        at + usize::from(here.is_some_and(|t| t.id == video))
    }

    /// 正在放的合集的下一个视频。
    pub(super) fn next_video(&self) -> Option<(usize, usize)> {
        let index = self.running_index()?;
        let entry = &self.queue[index];
        let place = entry.collection.as_ref()?;
        let from = self.after(&entry.id, place.at as usize, &place.video);
        Some((index, self.queued_from(entry, from)?))
    }

    pub(super) fn previous_video(&self) -> Option<(usize, usize)> {
        let index = self.running_index()?;
        let entry = &self.queue[index];
        let at = entry.collection.as_ref()?.at as usize;
        Some((index, self.wanted_before(&entry.id, at)?))
    }

    /// 换到正在放的合集里的另一个视频。
    pub(super) fn start_video(&mut self, index: usize, at: usize) {
        self.aim(index, at, 0);
        let track = self.albums.videos(&self.queue[index].id)[at].clone();
        self.start_part(track);
    }

    /// 记下播放列表里的第 `index` 个合集放到了哪里。
    pub(super) fn aim(&mut self, index: usize, at: usize, part: u32) {
        let entry = &mut self.queue[index];
        let video = self.albums.videos(&entry.id).get(at);
        if let (Some(place), Some(video)) = (&mut entry.collection, video) {
            (place.at, place.part) = (at as u32, part);
            place.video.clone_from(&video.id);
        }
    }

    /// 收藏和标记不感兴趣的是整个合集，不带播放进度。单个视频原样返回。
    pub(super) fn rewound(&mut self, mut track: Track) -> Track {
        self.ready(&track);
        if let Some(place) = &mut track.collection {
            let videos = self.albums.videos(&track.id);
            (place.at, place.part) = (0, 0);
            place.added.clear();
            if let Some(first) = videos.first() {
                place.video.clone_from(&first.id);
            }
        }
        track
    }

    /// 确保合集里的视频可用。文件丢了就重新查。
    pub(super) fn ready(&mut self, entry: &Track) {
        if entry.collection.is_some() && !self.albums.ready(&self.store, entry) {
            self.refresh(&entry.id);
        }
    }

    /// 启动时准备好各个列表里的合集。
    pub(super) fn ready_albums(&mut self) {
        let favorites = self.favorites.iter_mut().map(|f| &mut f.track);
        let all = self.queue.iter_mut().chain(favorites);
        for entry in all.chain(&mut self.disliked) {
            self.albums.revive(&self.store, entry);
        }
        let favorites = self.favorites.iter().map(|f| &f.track);
        let all = self.queue.iter().chain(favorites).chain(&self.disliked);
        for entry in all.cloned().collect::<Vec<_>>() {
            self.ready(&entry);
        }
        for index in 0..self.queue.len() {
            if let Some(place) = self.queue[index].collection.clone()
                && let Some(at) = self.video_index(&self.queue[index].id, &place.video)
            {
                self.aim(index, at, place.part);
            }
        }
        self.list_unwanted();
    }

    pub(super) fn list_unwanted(&mut self) {
        let videos = (self.disliked.iter())
            .filter(|t| t.collection.is_some())
            .flat_map(|t| self.albums.videos(&t.id));
        let all = self.disliked.iter().chain(videos);
        self.unwanted = all.map(TrackId::from).collect();
    }

    /// 有一阵没查过的合集重新查一次，可能多了新的视频。
    pub(super) fn refresh(&mut self, id: &str) {
        if !self.albums.outdated(id) {
            return;
        }
        let videos = self.albums.videos(id);
        // 第一个可能已经删掉了，就用最后一个查
        let known: Vec<Track> = videos
            .first()
            .into_iter()
            .chain(videos.last())
            .cloned()
            .collect();
        let (backend, outbox, id) = (self.backend.clone(), self.outbox.clone(), id.to_owned());
        thread::spawn(move || {
            let mut found = known.iter().filter_map(|video| backend.album(video).ok()?);
            if let Some(album) = found.find(|album| album.entry.id == id) {
                let _ = outbox.send(Message::Refreshed(album));
            }
        });
    }

    /// 换成重新查到的，放到哪里跟着视频走。
    pub(super) fn refreshed(&mut self, Album { entry, videos }: Album) {
        let id = &entry.id;
        let old = self.albums.videos(id).to_vec();
        self.albums.put(&self.store, id, videos);
        let videos = self.albums.videos(id);
        // 视频已经不在合集里时，停在它后面的那个上
        let moved = |at: usize, video: &str| {
            let find = |id: &str| videos.iter().position(|t| t.id == id);
            let mut before = old.iter().take(at).rev();
            let after = || Some(before.find_map(|t| find(&t.id))? + 1);
            find(video).or_else(after).unwrap_or(0)
        };
        if let Some(shelf) = self.shelf.as_mut().filter(|shelf| shelf.id == *id) {
            shelf.at = moved(shelf.at, &shelf.video);
        }
        let running = self.running.as_ref() == Some(id);
        let update = |track: &mut Track| {
            if track.id != *id {
                return;
            }
            let place = track.collection.take().map(|mut place| {
                place.count = videos.len() as u32;
                let mut at = moved(place.at as usize, &place.video);
                let gone = videos.get(at).is_none_or(|t| t.id != place.video);
                // 正在放的那个留着，放完才知道从哪里接着放
                if gone && !running {
                    at = at.min(videos.len() - 1);
                    place.video.clone_from(&videos[at].id);
                    place.part = 0;
                }
                place.at = at as u32;
                place
            });
            *track = Track {
                collection: place,
                ..entry.clone()
            };
        };
        self.queue.iter_mut().for_each(update);
        let mut favorites = self.favorites.clone();
        favorites.iter_mut().for_each(|f| update(&mut f.track));
        let mut disliked = self.disliked.clone();
        disliked.iter_mut().for_each(update);
        let saved = self.change_favorites(|f| *f = favorites);
        let saved = saved.and_then(|()| self.save_disliked(disliked));
        if let Err(e) = saved {
            eprintln!("{e}");
        }
        self.list_unwanted();
        self.dirty = true;
    }

    /// 查刚加入的视频各属于哪个合集，查到一个就送回一个。
    pub(super) fn find_albums(&mut self, tracks: Vec<Track>) {
        if tracks.is_empty() {
            return;
        }
        self.gathering += 1;
        self.joining.extend(tracks.iter().map(TrackId::from));
        let (backend, outbox) = (self.backend.clone(), self.outbox.clone());
        thread::spawn(move || {
            let mut known = HashSet::new();
            let all = tracks.iter().map(TrackId::from).collect();
            for track in tracks {
                if known.contains(&track.id) {
                    continue;
                }
                let result = backend.album(&track);
                if let Ok(Some(album)) = &result {
                    known.extend(album.videos.iter().map(|t| t.id.clone()));
                }
                if outbox.send(Message::Joining(track, result)).is_err() {
                    return;
                }
            }
            let _ = outbox.send(Message::Joined(all));
        });
    }

    pub(super) fn found_album(&mut self, video: &Track, result: Result<Option<Album>, Error>) {
        match result {
            // 整个合集都不感兴趣，就只听特意加进来的这一个
            Ok(Some(album)) if self.dislikes(&album.entry) => {}
            Ok(Some(album)) => {
                let entry = album.entry.clone();
                self.refreshed(album);
                self.gather(entry, Some(video));
            }
            Ok(None) => {}
            Err(e) => self.error = Some(format!("未能查询视频所在的合集，先按单个视频加入：{e}")),
        }
        self.dirty = true;
        if self.playback == Playback::Playing {
            self.prepare_next();
        }
    }

    /// 把播放列表里属于这个合集的视频并成一项，从其中最靠前的开始放。合集已经放着时
    /// 不改变放到了哪里。`video` 是刚查完的，这期间可能已经开始放，甚至切走了。
    pub(super) fn gather(&mut self, entry: Track, video: Option<&Track>) {
        let id = entry.id.clone();
        let old = self.queue.iter().position(|t| t.id == id);
        let mut found = Vec::new();
        for (index, track) in self.queue.iter().enumerate() {
            if track.source == entry.source
                && let Some(at) = self.video_index(&id, &track.id)
            {
                found.push((index, at, track.part, track.id.clone()));
            }
        }
        // 已经不在播放列表里，也没有被移出，就是轮到它放了
        let started = video.filter(|v| {
            let waiting = found.iter().any(|(.., id)| *id == v.id);
            !waiting && old.is_none() && self.joining.contains(&TrackId::from(*v))
        });
        let started = started.and_then(|v| Some((self.video_index(&id, &v.id)?, v)));
        let current = self.track.as_ref().filter(|t| {
            self.picked && self.running.is_none() && started.is_some_and(|(_, v)| v.same(t))
        });
        let spot = match (old, found.first(), started) {
            (Some(old), ..) => old,
            (None, _, Some(_)) => 0,
            (None, Some((index, ..)), None) => *index,
            (None, None, None) => return,
        };
        let mut merged = match old {
            Some(old) => self.queue[old].clone(),
            None => entry,
        };
        let running = self.running.as_ref() == Some(&id);
        let Some(place) = &mut merged.collection else {
            return;
        };
        let mut start = (!running).then(|| {
            let old = old.map(|_| (place.at as usize, place.part));
            let new = found.iter().map(|(_, at, part, _)| (*at, *part));
            new.chain(old).min_by_key(|(at, _)| *at)
        });
        if let Some((at, video)) = started {
            place.added.push(video.id.clone());
            start = Some(Some(match current {
                Some(track) => (at, track.part),
                // 已经切走了，从它后面接着放
                None => (at + 1, 0),
            }));
        }
        if let Some((at, part)) = start.flatten() {
            let Some(video) = self.albums.videos(&id).get(at) else {
                return;
            };
            (place.at, place.part) = (at as u32, part);
            place.video.clone_from(&video.id);
        }
        place.added.extend(found.iter().map(|(.., v)| v.clone()));
        let current = current.is_some();
        match old {
            Some(old) => self.queue[old] = merged,
            None => self.queue.insert(spot, merged),
        }
        self.queue
            .retain(|t| !found.iter().any(|(.., v)| *v == t.id));
        if current {
            self.running = Some(id);
        }
    }
}
