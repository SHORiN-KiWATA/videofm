use image::imageops::FilterType;
use std::fs;
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::thread;
use tiny_skia::Pixmap;
use ybcm_core::paths::AppPaths;

const COVER_SIZE: u32 = 144;
const UA: &str = "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";

pub struct CoverLoader {
    paths: AppPaths,
    current_key: Option<String>,
    pixmap: Arc<Mutex<Option<(String, Pixmap)>>>,
}

impl CoverLoader {
    pub fn new(paths: AppPaths) -> Self {
        Self {
            paths,
            current_key: None,
            pixmap: Arc::new(Mutex::new(None)),
        }
    }

    pub fn request(&mut self, track_id: &str, cover_url: Option<&str>) {
        let Some(url) = cover_url else {
            self.current_key = None;
            if let Ok(mut g) = self.pixmap.lock() {
                *g = None;
            }
            return;
        };

        let key = track_id.to_string();
        if self.current_key.as_deref() == Some(key.as_str()) {
            return;
        }
        self.current_key = Some(key.clone());

        let paths = self.paths.clone();
        let url_owned = url.to_string();
        let slot = Arc::clone(&self.pixmap);

        thread::spawn(move || {
            if let Some(pm) = load_or_fetch_circular_cover(&paths, &key, &url_owned)
                && let Ok(mut g) = slot.lock()
            {
                *g = Some((key, pm));
            }
        });
    }

    pub fn current_pixmap(&self) -> Option<Pixmap> {
        let key = self.current_key.as_deref()?;
        let guard = self.pixmap.lock().ok()?;
        let (k, pm) = guard.as_ref()?;
        if k == key { Some(pm.clone()) } else { None }
    }
}

fn load_or_fetch_circular_cover(paths: &AppPaths, key: &str, url: &str) -> Option<Pixmap> {
    let _ = paths.ensure_dirs();
    let cache_path = paths.cover_cache_path(key);

    let bytes = if let Ok(b) = fs::read(&cache_path)
        && !b.is_empty()
    {
        b
    } else {
        let out = Command::new("curl")
            .args([
                "-sSL",
                "-m",
                "8",
                "-H",
                &format!("User-Agent: {UA}"),
                "-H",
                "Referer: https://www.bilibili.com/",
                url,
            ])
            .output()
            .ok()?;
        if !out.status.success() || out.stdout.is_empty() {
            return None;
        }
        let tmp = cache_path.with_extension("img.tmp");
        if fs::write(&tmp, &out.stdout).is_ok() {
            let _ = fs::rename(&tmp, &cache_path);
            paths.prune_cover_cache();
        }
        out.stdout
    };

    let img = image::load_from_memory(&bytes).ok()?;
    let w = img.width();
    let h = img.height();
    let side = w.min(h);
    let x0 = (w - side) / 2;
    let y0 = (h - side) / 2;
    let cropped = img.crop_imm(x0, y0, side, side);
    let resized = cropped
        .resize_exact(COVER_SIZE, COVER_SIZE, FilterType::Triangle)
        .to_rgba8();

    let mut pixmap = Pixmap::new(COVER_SIZE, COVER_SIZE)?;
    let dst = pixmap.data_mut();
    let center = COVER_SIZE as f32 / 2.0;
    let radius = center - 1.0;

    for y in 0..COVER_SIZE {
        for x in 0..COVER_SIZE {
            let dx = x as f32 + 0.5 - center;
            let dy = y as f32 + 0.5 - center;
            let dist = (dx * dx + dy * dy).sqrt();
            let alpha_edge = (radius - dist).clamp(0.0, 1.0);
            let idx = ((y * COVER_SIZE + x) * 4) as usize;
            if alpha_edge <= 0.001 {
                dst[idx] = 0;
                dst[idx + 1] = 0;
                dst[idx + 2] = 0;
                dst[idx + 3] = 0;
                continue;
            }
            let p = resized.get_pixel(x, y);
            let a = (p[3] as f32 / 255.0) * alpha_edge;
            dst[idx] = (p[0] as f32 * a).round() as u8;
            dst[idx + 1] = (p[1] as f32 * a).round() as u8;
            dst[idx + 2] = (p[2] as f32 * a).round() as u8;
            dst[idx + 3] = (a * 255.0).round() as u8;
        }
    }

    Some(pixmap)
}
