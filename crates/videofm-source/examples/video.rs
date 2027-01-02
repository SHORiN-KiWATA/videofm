//! 连真实接口检查视频和弹幕：cargo run -p videofm-source --example video -- BV号或YouTube编号
use videofm_core::{Source, Track};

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
            online: None,
            collection: None,
            cover_url: String::new(),
        };
        let sources = videofm_source::Sources::default();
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
