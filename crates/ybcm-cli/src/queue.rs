use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::time::{SystemTime, UNIX_EPOCH};
use ybcm_core::model::{PlayMode, RadioState, Track};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QueueState {
    pub tracks: Vec<Track>,
    pub current_index: Option<usize>,
    pub mode: PlayMode,
    pub volume: u32,
    pub radio: RadioState,
    pub history: Vec<usize>,
    pub played_urls: Vec<String>,
    #[serde(skip)]
    rng_state: u64,
}

impl Default for QueueState {
    fn default() -> Self {
        Self::new(80)
    }
}

impl QueueState {
    pub fn new(default_volume: u32) -> Self {
        Self {
            tracks: Vec::new(),
            current_index: None,
            mode: PlayMode::Sequential,
            volume: default_volume.clamp(0, 150),
            radio: RadioState::default(),
            history: Vec::new(),
            played_urls: Vec::new(),
            rng_state: seed_rng(),
        }
    }

    pub fn reseed_if_zero(&mut self) {
        if self.rng_state == 0 {
            self.rng_state = seed_rng();
        }
    }

    pub fn next_rand(&mut self) -> u64 {
        self.reseed_if_zero();
        let mut x = self.rng_state;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.rng_state = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    pub fn shuffle_slice<T>(&mut self, items: &mut [T]) {
        if items.len() <= 1 {
            return;
        }
        for i in (1..items.len()).rev() {
            let j = (self.next_rand() as usize) % (i + 1);
            items.swap(i, j);
        }
    }

    pub fn current_track(&self) -> Option<&Track> {
        self.current_index.and_then(|i| self.tracks.get(i))
    }

    pub fn peek_next_track(&self) -> Option<&Track> {
        let len = self.tracks.len();
        if len == 0 {
            return None;
        }
        let next_idx = match self.mode {
            PlayMode::Single => self.current_index?,
            PlayMode::Loop => match self.current_index {
                Some(i) => (i + 1) % len,
                None => 0,
            },
            PlayMode::Sequential => match self.current_index {
                Some(i) if i + 1 < len => i + 1,
                _ => return None,
            },
            PlayMode::Shuffle => {
                // Best-effort prefetch of the next index in list if available
                match self.current_index {
                    Some(i) if len > 1 => (i + 1) % len,
                    _ => return None,
                }
            }
        };
        self.tracks.get(next_idx)
    }

    pub fn record_played(&mut self, index: usize) {
        if let Some(track) = self.tracks.get(index)
            && self.played_urls.last().map(String::as_str) != Some(track.url.as_str())
        {
            self.played_urls.push(track.url.clone());
            if self.played_urls.len() > 200 {
                let excess = self.played_urls.len() - 200;
                self.played_urls.drain(0..excess);
            }
        }
        if self.history.last().copied() != Some(index) {
            self.history.push(index);
            if self.history.len() > 200 {
                let excess = self.history.len() - 200;
                self.history.drain(0..excess);
            }
        }
    }

    pub fn add_tracks(&mut self, new_tracks: Vec<Track>, play_next: bool) -> usize {
        let added = new_tracks.len();
        if added == 0 {
            return 0;
        }
        if play_next {
            let insert_at = self
                .current_index
                .map(|i| (i + 1).min(self.tracks.len()))
                .unwrap_or(0);
            for (offset, t) in new_tracks.into_iter().enumerate() {
                self.tracks.insert(insert_at + offset, t);
            }
            for h in &mut self.history {
                if *h >= insert_at {
                    *h += added;
                }
            }
        } else {
            self.tracks.extend(new_tracks);
        }
        added
    }

    pub fn insert_and_select(&mut self, track: Track) -> usize {
        let insert_at = self
            .current_index
            .map(|i| (i + 1).min(self.tracks.len()))
            .unwrap_or(self.tracks.len());
        self.tracks.insert(insert_at, track);
        for h in &mut self.history {
            if *h >= insert_at {
                *h += 1;
            }
        }
        self.current_index = Some(insert_at);
        self.record_played(insert_at);
        insert_at
    }

    pub fn select_index(&mut self, idx: usize) -> Result<&Track, String> {
        if idx >= self.tracks.len() {
            return Err(format!(
                "index {} out of range (queue has {} tracks)",
                idx + 1,
                self.tracks.len()
            ));
        }
        self.current_index = Some(idx);
        self.record_played(idx);
        Ok(&self.tracks[idx])
    }

    pub fn remove_index(&mut self, idx: usize) -> Result<(Track, bool), String> {
        if idx >= self.tracks.len() {
            return Err(format!(
                "index {} out of range (queue has {} tracks)",
                idx + 1,
                self.tracks.len()
            ));
        }
        let removed = self.tracks.remove(idx);
        let removed_current = self.current_index == Some(idx);

        self.history.retain(|&h| h != idx);
        for h in &mut self.history {
            if *h > idx {
                *h -= 1;
            }
        }

        if let Some(cur) = self.current_index {
            if cur == idx {
                if self.tracks.is_empty() {
                    self.current_index = None;
                } else if idx < self.tracks.len() {
                    self.current_index = Some(idx);
                } else {
                    self.current_index = Some(self.tracks.len() - 1);
                }
            } else if cur > idx {
                self.current_index = Some(cur - 1);
            }
        }

        Ok((removed, removed_current))
    }

    pub fn move_track(&mut self, from: usize, to: usize) -> Result<(), String> {
        let len = self.tracks.len();
        if from >= len || to >= len {
            return Err(format!("indices out of range (queue has {len} tracks)"));
        }
        if from == to {
            return Ok(());
        }
        let item = self.tracks.remove(from);
        self.tracks.insert(to, item);

        let remap = |idx: usize| -> usize {
            if idx == from {
                to
            } else if from < to && idx > from && idx <= to {
                idx - 1
            } else if to < from && idx >= to && idx < from {
                idx + 1
            } else {
                idx
            }
        };

        self.current_index = self.current_index.map(remap);
        for h in &mut self.history {
            *h = remap(*h);
        }
        Ok(())
    }

    pub fn clear(&mut self) {
        self.tracks.clear();
        self.current_index = None;
        self.history.clear();
    }

    pub fn advance_next(&mut self, auto_advance: bool) -> Option<usize> {
        if self.tracks.is_empty() {
            self.current_index = None;
            return None;
        }

        let len = self.tracks.len();
        let next_idx = match self.mode {
            PlayMode::Single if auto_advance => self.current_index.or(Some(0)),
            PlayMode::Single | PlayMode::Loop => match self.current_index {
                Some(i) => Some((i + 1) % len),
                None => Some(0),
            },
            PlayMode::Sequential => match self.current_index {
                Some(i) if i + 1 < len => Some(i + 1),
                Some(_) => None,
                None => Some(0),
            },
            PlayMode::Shuffle => {
                if len == 1 {
                    Some(0)
                } else {
                    let cur = self.current_index;
                    let recent_limit = (len / 2).max(1);
                    let recent: HashSet<usize> = self
                        .history
                        .iter()
                        .rev()
                        .take(recent_limit)
                        .copied()
                        .collect();
                    let candidates: Vec<usize> = (0..len)
                        .filter(|i| Some(*i) != cur && !recent.contains(i))
                        .collect();
                    let pool: Vec<usize> = if !candidates.is_empty() {
                        candidates
                    } else {
                        (0..len).filter(|i| Some(*i) != cur).collect()
                    };
                    let pick = (self.next_rand() as usize) % pool.len();
                    Some(pool[pick])
                }
            }
        };

        if let Some(idx) = next_idx {
            self.current_index = Some(idx);
            self.record_played(idx);
        }
        next_idx
    }

    pub fn step_prev(&mut self) -> Option<usize> {
        if self.tracks.is_empty() {
            self.current_index = None;
            return None;
        }

        if let Some(cur) = self.current_index
            && self.history.last().copied() == Some(cur)
        {
            self.history.pop();
        }
        while let Some(prev) = self.history.pop() {
            if prev < self.tracks.len() && Some(prev) != self.current_index {
                self.current_index = Some(prev);
                self.history.push(prev);
                return Some(prev);
            }
        }

        let len = self.tracks.len();
        let prev_idx = match self.current_index {
            Some(0) => match self.mode {
                PlayMode::Loop | PlayMode::Single => len - 1,
                _ => 0,
            },
            Some(i) => i - 1,
            None => 0,
        };
        self.current_index = Some(prev_idx);
        self.record_played(prev_idx);
        Some(prev_idx)
    }

    pub fn remaining_after_current(&self) -> usize {
        match self.current_index {
            Some(i) if i < self.tracks.len() => self.tracks.len() - i - 1,
            _ => self.tracks.len(),
        }
    }

    pub fn known_urls(&self) -> HashSet<String> {
        let mut set: HashSet<String> = self.tracks.iter().map(|t| t.url.clone()).collect();
        for u in &self.played_urls {
            set.insert(u.clone());
        }
        set
    }
}

fn seed_rng() -> u64 {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0x9E37_79B9_7F4A_7C15);
    let pid = std::process::id() as u64;
    let mixed = nanos ^ pid.wrapping_mul(0xBF58_476D_1CE4_E5B9);
    if mixed == 0 {
        0xDEAD_BEEF_CAFE_BABE
    } else {
        mixed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ybcm_core::model::Source;

    fn mk_track(n: usize) -> Track {
        Track {
            id: format!("id{n}"),
            source: Source::Youtube,
            title: format!("Track {n}"),
            artist: "Artist".to_string(),
            duration_sec: Some(180),
            url: format!("https://example.com/{n}"),
            cover_url: None,
            audio_quality: None,
        }
    }

    #[test]
    fn sequential_stops_at_end() {
        let mut q = QueueState::new(80);
        q.add_tracks(vec![mk_track(1), mk_track(2)], false);
        assert_eq!(q.advance_next(false), Some(0));
        assert_eq!(q.advance_next(true), Some(1));
        assert_eq!(q.advance_next(true), None);
    }

    #[test]
    fn loop_wraps_around() {
        let mut q = QueueState::new(80);
        q.mode = PlayMode::Loop;
        q.add_tracks(vec![mk_track(1), mk_track(2)], false);
        assert_eq!(q.advance_next(false), Some(0));
        assert_eq!(q.advance_next(true), Some(1));
        assert_eq!(q.advance_next(true), Some(0));
    }

    #[test]
    fn single_repeats_on_auto_but_skips_on_manual_next() {
        let mut q = QueueState::new(80);
        q.mode = PlayMode::Single;
        q.add_tracks(vec![mk_track(1), mk_track(2)], false);
        assert_eq!(q.advance_next(false), Some(0));
        assert_eq!(q.advance_next(true), Some(0));
        assert_eq!(q.advance_next(false), Some(1));
    }

    #[test]
    fn shuffle_avoids_immediate_repeat() {
        let mut q = QueueState::new(80);
        q.mode = PlayMode::Shuffle;
        q.add_tracks(
            vec![mk_track(1), mk_track(2), mk_track(3), mk_track(4)],
            false,
        );
        let first = q.advance_next(false).unwrap();
        let second = q.advance_next(false).unwrap();
        assert_ne!(first, second);
    }

    #[test]
    fn play_next_inserts_after_current() {
        let mut q = QueueState::new(80);
        q.add_tracks(vec![mk_track(1), mk_track(2)], false);
        q.select_index(0).unwrap();
        q.add_tracks(vec![mk_track(99)], true);
        assert_eq!(q.tracks[1].id, "id99");
        assert_eq!(q.tracks[2].id, "id2");
    }

    #[test]
    fn remove_and_move_preserve_current_track() {
        let mut q = QueueState::new(80);
        q.add_tracks(vec![mk_track(1), mk_track(2), mk_track(3)], false);
        q.select_index(1).unwrap();
        q.move_track(1, 2).unwrap();
        assert_eq!(q.current_index, Some(2));
        assert_eq!(q.current_track().unwrap().id, "id2");
        let (removed, was_current) = q.remove_index(0).unwrap();
        assert_eq!(removed.id, "id1");
        assert!(!was_current);
        assert_eq!(q.current_index, Some(1));
        assert_eq!(q.current_track().unwrap().id, "id2");
    }

    #[test]
    fn prev_follows_history() {
        let mut q = QueueState::new(80);
        q.add_tracks(vec![mk_track(1), mk_track(2), mk_track(3)], false);
        q.select_index(0).unwrap();
        q.select_index(2).unwrap();
        assert_eq!(q.step_prev(), Some(0));
    }
}
