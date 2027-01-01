//! 看看一个关键词会随机到哪些歌：cargo run -p ybfm-daemon --example picks -- 关键词
use ybfm_core::{Source, format_time};
use ybfm_daemon::fm::Pool;

fn main() {
    let sources = ybfm_source::Sources::default();
    for query in std::env::args().skip(1) {
        for source in [Source::Bilibili, Source::Youtube] {
            let started = std::time::Instant::now();
            let hits = match sources.search(source, &query, 1) {
                Ok(hits) => hits,
                Err(e) => {
                    println!("{e}");
                    continue;
                }
            };
            let took = started.elapsed();
            println!(
                "== {query} {} 搜到 {} 用时 {took:.1?}",
                source.label(),
                hits.len()
            );
            let mut pool = Pool::default();
            pool.add(&query, hits.clone());
            while let Some(track) = pool.take() {
                let plays = hits
                    .iter()
                    .find(|h| h.track.same(&track))
                    .map_or(0, |h| h.plays);
                let title: String = track.title.chars().take(44).collect();
                println!("{plays:>11} {:>8} {title}", format_time(track.duration));
            }
        }
    }
}
