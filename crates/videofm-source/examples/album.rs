//! 连真实接口看一个视频所在的合集：cargo run -p videofm-source --example album -- BV 号…
use videofm_core::{Source, Track, format_time};

fn main() {
    let sources = videofm_source::Sources::default();
    for id in std::env::args().skip(1) {
        let track = Track {
            url: format!("https://www.bilibili.com/video/{id}"),
            id,
            source: Source::Bilibili,
            title: String::new(),
            artist: String::new(),
            duration: 0,
            part: 0,
            online: None,
            collection: None,
            cover_url: String::new(),
        };
        match sources.album(&track) {
            Ok(Some(album)) => println!(
                "{}：{} · {} · {} 个视频 · {} · 停在第 {} 个",
                track.id,
                album.entry.title,
                album.entry.artist,
                album.videos.len(),
                format_time(album.entry.duration),
                album.entry.collection.map_or(0, |c| c.at + 1),
            ),
            Ok(None) => println!("{}：不在合集里", track.id),
            Err(e) => println!("{}：{e}", track.id),
        }
    }
}
