//! 连真实接口检查视频和弹幕：cargo run -p ybfm-source --example video -- BV号或YouTube编号
use ybfm_core::{Source, Track};

fn main() {
    for id in std::env::args().skip(1) {
        let source = if id.starts_with("BV") {
            Source::Bilibili
        } else {
            Source::Youtube
        };
        let track = Track {
            url: format!("https://www.youtube.com/watch?v={id}"),
            id,
            source,
            title: String::new(),
            artist: String::new(),
            duration: 0,
            part: 0,
            cover_url: String::new(),
        };
        let sources = ybfm_source::Sources::default();
        match sources.video(&track) {
            Ok(v) => {
                let c = sources.comments(&v);
                println!(
                    "{:?} {}秒 声音单独 {} 弹幕 {}",
                    v.size,
                    v.duration,
                    v.audio.is_some(),
                    c.list.len()
                );
            }
            Err(e) => println!("{e}"),
        }
    }
}
