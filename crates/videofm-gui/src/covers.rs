//! 封面：下载、缩小、取色。收藏的封面存在磁盘上。

use std::collections::{HashMap, HashSet};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use cpui::{Bitmap, Color, Waker};
use videofm_core::protocol::TrackId;
use videofm_core::{Favorite, Source, Track};

use crate::link::Shared;

const WORKERS: usize = 3;
const MAX_BYTES: u64 = 8 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Size {
    Large,
    Thumb,
}

impl Size {
    fn width(self) -> u32 {
        match self {
            Size::Large => 712,
            Size::Thumb => 160,
        }
    }
}

type Key = (TrackId, Size);

#[derive(Clone)]
pub struct Cover {
    pub bitmap: Bitmap,
    pub tint: Color,
}

struct Job {
    key: Key,
    url: String,
    /// 存到哪里，不是收藏就不存。
    file: Option<PathBuf>,
}

pub struct Covers {
    dir: PathBuf,
    jobs: Sender<Job>,
    done: Receiver<(Key, Option<Cover>)>,
    /// 正在下载的也在里面，值是 `None`。
    loaded: HashMap<Key, Option<Cover>>,
}

impl Covers {
    pub fn new(dir: PathBuf, waker: &Waker) -> Self {
        let (jobs, queue) = channel::<Job>();
        let (sender, done) = channel();
        let queue: Shared<Job> = Arc::new(Mutex::new(queue));
        for _ in 0..WORKERS {
            let (queue, sender, waker) = (queue.clone(), sender.clone(), waker.clone());
            thread::spawn(move || {
                loop {
                    let job = queue.lock().unwrap_or_else(|e| e.into_inner()).recv();
                    let Ok(job) = job else { return };
                    let cover = load(&job);
                    if sender.send((job.key, cover)).is_err() {
                        return;
                    }
                    waker.wake();
                }
            });
        }
        Self {
            dir,
            jobs,
            done,
            loaded: HashMap::new(),
        }
    }

    /// 取封面，还没有就开始下载。
    pub fn get(&mut self, track: &Track, size: Size, keep: bool) -> Option<Cover> {
        while let Ok((key, cover)) = self.done.try_recv() {
            self.loaded.insert(key, cover);
        }
        if track.cover_url.is_empty() {
            return None;
        }
        let key = key(track, size);
        if let Some(cover) = self.loaded.get(&key) {
            return cover.clone();
        }
        if size == Size::Large {
            // 大图占内存，只留当前用到的几张
            if self.loaded.keys().filter(|k| k.1 == Size::Large).count() > 2 {
                self.loaded.retain(|k, _| k.1 != Size::Large);
            }
        }
        self.loaded.insert(key.clone(), None);
        let file = keep.then(|| self.dir.join(file_name(&key)));
        let _ = self.jobs.send(Job {
            key,
            url: address(track, size),
            file,
        });
        None
    }

    /// 换了一批搜索结果，之前的小图不再留在内存里。
    pub fn forget_thumbs(&mut self) {
        self.loaded
            .retain(|(_, size), cover| *size != Size::Thumb || cover.is_none());
    }

    /// 删掉不再收藏的封面。
    pub fn prune(&mut self, favorites: &[Favorite]) {
        let keep: HashSet<String> = favorites
            .iter()
            .flat_map(|f| [Size::Large, Size::Thumb].map(|s| file_name(&key(&f.track, s))))
            .collect();
        for entry in fs::read_dir(&self.dir).into_iter().flatten().flatten() {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if name.ends_with(".img") && !keep.contains(&*name) {
                let _ = fs::remove_file(entry.path());
            }
        }
    }
}

fn key(track: &Track, size: Size) -> Key {
    let mut id = TrackId::from(track);
    if track.collection.is_some() {
        // 合集会换封面，地址不同就不是同一张
        let image = track.cover_url.rsplit('/').next().unwrap_or_default();
        id.id = format!("{}-{image}", id.id);
    }
    (id, size)
}

fn file_name((id, size): &Key) -> String {
    let source = match id.source {
        Source::Bilibili => "bilibili",
        Source::Youtube => "youtube",
        Source::BiliLive => "bili-live",
    };
    let safe: String = id
        .id
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' {
                c
            } else {
                '_'
            }
        })
        .collect();
    let size = if *size == Size::Large {
        "large"
    } else {
        "thumb"
    };
    format!("{source}-{safe}-{size}.img")
}

/// 下载封面大图，原样返回图片文件的内容。
pub fn fetch_cover(track: &Track) -> Option<Vec<u8>> {
    download(&address(track, Size::Large)).ok()
}

/// 两个网站都能按需要的大小给图。
fn address(track: &Track, size: Size) -> String {
    match (track.source, size) {
        (Source::Bilibili | Source::BiliLive, Size::Large) => {
            format!("{}@712w.jpg", track.cover_url)
        }
        (Source::Bilibili | Source::BiliLive, Size::Thumb) => {
            format!("{}@160w_90h_1c.jpg", track.cover_url)
        }
        (Source::Youtube, Size::Large) => track.cover_url.clone(),
        (Source::Youtube, Size::Thumb) => {
            format!("https://i.ytimg.com/vi/{}/mqdefault.jpg", track.id)
        }
    }
}

fn load(job: &Job) -> Option<Cover> {
    let saved = job.file.as_ref().and_then(|f| fs::read(f).ok());
    if let Some(cover) = saved.and_then(|bytes| decode(&bytes, job.key.1)) {
        return Some(cover);
    }
    let bytes = download(&job.url).ok()?;
    let cover = decode(&bytes, job.key.1)?;
    if let Some(file) = &job.file {
        let _ = save(file, &bytes);
    }
    Some(cover)
}

pub fn download(url: &str) -> Result<Vec<u8>, ureq::Error> {
    let config = ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(15)));
    let agent: ureq::Agent = config.build().into();
    agent
        .get(url)
        .call()?
        .body_mut()
        .with_config()
        .limit(MAX_BYTES)
        .read_to_vec()
}

fn save(file: &Path, bytes: &[u8]) -> io::Result<()> {
    if let Some(dir) = file.parent() {
        fs::create_dir_all(dir)?;
    }
    let temp = file.with_extension("tmp");
    fs::write(&temp, bytes)?;
    fs::rename(temp, file)
}

fn decode(bytes: &[u8], size: Size) -> Option<Cover> {
    let bitmap = match bytes {
        [0xff, 0xd8, ..] => Bitmap::from_jpeg(bytes),
        [0x89, b'P', ..] => Bitmap::from_png(bytes),
        _ => Bitmap::from_webp(bytes),
    }
    .ok()?;
    let bitmap = trim(shrink(bitmap, size.width())?)?;
    let tint = tint(bitmap.rgba());
    Some(Cover { bitmap, tint })
}

/// 太大的图按整数倍缩小，省内存。
fn shrink(bitmap: Bitmap, width: u32) -> Option<Bitmap> {
    let (w, h) = bitmap.size();
    let step = w / width.max(1);
    if step < 2 || h < step {
        return Some(bitmap);
    }
    let (nw, nh) = (w / step, h / step);
    let source = bitmap.rgba();
    let mut out = Vec::with_capacity((nw * nh * 4) as usize);
    for y in 0..nh {
        for x in 0..nw {
            let mut sum = [0u32; 4];
            for sy in 0..step {
                for sx in 0..step {
                    let at = (((y * step + sy) * w + x * step + sx) * 4) as usize;
                    for (total, value) in sum.iter_mut().zip(&source[at..at + 4]) {
                        *total += u32::from(*value);
                    }
                }
            }
            out.extend(sum.map(|v| (v / (step * step)) as u8));
        }
    }
    Bitmap::from_rgba(nw, nh, out)
}

/// 去掉上下补的黑边。两边要一样高，免得误裁本来就暗的图。
fn trim(bitmap: Bitmap) -> Option<Bitmap> {
    let (w, h) = bitmap.size();
    let row = w as usize * 4;
    let black = |r: &[u8]| {
        r.as_chunks::<4>()
            .0
            .iter()
            .all(|p| p[0] < 20 && p[1] < 20 && p[2] < 20)
    };
    let rows = bitmap.rgba();
    let top = rows.chunks_exact(row).take_while(|r| black(r)).count();
    let bottom = rows
        .chunks_exact(row)
        .rev()
        .take_while(|r| black(r))
        .count();
    let edge = top.min(bottom);
    if edge * 20 < h as usize || edge * 3 > h as usize || top.abs_diff(bottom) > 3 {
        return Some(bitmap);
    }
    let edge = top.max(bottom) + 1;
    let kept = rows[edge * row..(h as usize - edge) * row].to_vec();
    Bitmap::from_rgba(w, h - 2 * edge as u32, kept)
}

/// 封面的主色：越鲜艳的像素分量越重。
fn tint(rgba: &[u8]) -> Color {
    let (mut sum, mut total) = ([0.0f32; 3], 0.0f32);
    for pixel in rgba.as_chunks::<4>().0.iter().step_by(37) {
        let rgb = [pixel[0], pixel[1], pixel[2]].map(|v| f32::from(v) / 255.0);
        let (high, low) = (
            rgb[0].max(rgb[1]).max(rgb[2]),
            rgb[0].min(rgb[1]).min(rgb[2]),
        );
        let weight = 0.02 + (high - low) * high;
        total += weight;
        for (s, v) in sum.iter_mut().zip(rgb) {
            *s += v * weight;
        }
    }
    let [r, g, b] = sum.map(|v| v / total.max(f32::EPSILON));
    Color { r, g, b, a: 1.0 }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shrinks_and_finds_the_color() {
        let red = [200u8, 20, 20, 255].repeat(512 * 288);
        let small = shrink(Bitmap::from_rgba(512, 288, red).unwrap(), 128).unwrap();
        assert_eq!(small.size(), (128, 72));
        let tint = tint(small.rgba());
        assert!(tint.r > 0.7 && tint.g < 0.1);
    }

    #[test]
    fn trims_black_bars() {
        let (black, white) = ([0u8, 0, 0, 255].repeat(40 * 5), [255u8; 40 * 20 * 4]);
        let image = [&black[..], &white[..], &black[..]].concat();
        let trimmed = trim(Bitmap::from_rgba(40, 30, image).unwrap()).unwrap();
        assert_eq!(trimmed.size(), (40, 18));
        let dark = Bitmap::from_rgba(40, 5, black).unwrap();
        assert_eq!(trim(dark).unwrap().size(), (40, 5));
    }

    #[test]
    fn file_names_are_safe() {
        let id = TrackId {
            source: Source::Youtube,
            id: "../a_b".into(),
        };
        assert_eq!(file_name(&(id, Size::Thumb)), "youtube-___a_b-thumb.img");
    }
}
