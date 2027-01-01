//! 连真实接口检查：cargo run -p ybfm-source --example probe -- 关键词
use std::time::Instant;
use ybfm_core::{Source, format_time};

fn main() {
    let query = std::env::args().nth(1).unwrap_or_else(|| "lofi".into());
    let sources = ybfm_source::Sources::default();
    for source in [Source::Bilibili, Source::Youtube] {
        for page in [1, ybfm_source::MAX_PAGE] {
            let t = Instant::now();
            match sources.search(source, &query, page) {
                Ok(list) => {
                    println!(
                        "{} 第{page}页 {} 首 {:?}",
                        source.label(),
                        list.len(),
                        t.elapsed()
                    );
                    let Some(track) = list.first().map(|hit| &hit.track) else {
                        continue;
                    };
                    println!(
                        "  {} / {} / {}\n  {}",
                        track.title,
                        track.artist,
                        format_time(track.duration),
                        track.cover_url
                    );
                    let t = Instant::now();
                    match sources.resolve(track) {
                        Ok(s) => println!(
                            "  {} 简介{}字 直链{}字节 {:?}",
                            s.quality,
                            s.description.chars().count(),
                            s.url.len(),
                            t.elapsed()
                        ),
                        Err(e) => println!("  解析失败 {e}"),
                    }
                }
                Err(e) => println!("搜索失败 {e}"),
            }
        }
    }
}
