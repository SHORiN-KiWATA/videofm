//! 连真实接口检查：cargo run -p videofm-source --example probe -- 关键词
use std::time::Instant;
use videofm_core::{Sort, Source, format_time};

fn main() {
    let query = std::env::args().nth(1).unwrap_or_else(|| "lofi".into());
    let sources = videofm_source::Sources::default();
    let sort = match std::env::args().nth(2).as_deref() {
        Some("views") => Sort::Views,
        Some("newest") => Sort::Newest,
        _ => Sort::Recommended,
    };
    for source in [Source::Bilibili, Source::Youtube] {
        for page in [1, videofm_source::MAX_PAGE] {
            let t = Instant::now();
            match sources.search(source, &query, page, true, sort) {
                Ok(list) => {
                    println!(
                        "{} 第{page}页 {} 首 {:?}",
                        source.label(),
                        list.len(),
                        t.elapsed()
                    );
                    let Some(track) = list.first() else {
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
                            "  {} 简介{}字 {}条线路 {:?}",
                            s.quality,
                            s.description.chars().count(),
                            s.urls.len(),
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
