//! 连真实接口测跳转要等多久：cargo run --release -p videofm-daemon --example seek -- BV号或YouTube编号
use std::time::{Duration, Instant};
use videofm_core::{Source, Track};
use videofm_player::{Output, Player};

fn main() {
    let sources = videofm_source::Sources::default();
    for id in std::env::args().skip(1) {
        let source = match id.starts_with("BV") {
            true => Source::Bilibili,
            false => Source::Youtube,
        };
        let track = Track {
            url: format!("https://www.youtube.com/watch?v={id}"),
            id,
            source,
            title: String::new(),
            artist: String::new(),
            duration: 0,
            cover_url: String::new(),
            part: 0,
            online: None,
            collection: None,
        };
        let begin = Instant::now();
        let stream = match sources.resolve(&track) {
            Ok(stream) => stream,
            Err(e) => {
                println!("{} {e}", track.id);
                continue;
            }
        };
        println!(
            "{} {} 取地址 {:?}",
            track.id,
            stream.quality,
            begin.elapsed()
        );
        let (player, events) = Player::new(Output::Null);
        player.load(&stream.urls, &stream.headers, 0.0);
        let begin = Instant::now();
        println!(
            "  {:?} {:?}",
            events.recv_timeout(Duration::from_secs(30)),
            begin.elapsed()
        );
        let total = player.duration().unwrap_or(0.0);
        for part in [0.5, 0.9, 0.2, 0.2, 0.7, 0.01] {
            std::thread::sleep(Duration::from_secs(3));
            let at = total * part;
            let begin = Instant::now();
            player.seek(at);
            while player.position() <= at + 0.02 && begin.elapsed() < Duration::from_secs(40) {
                std::thread::sleep(Duration::from_millis(5));
            }
            println!("  跳到 {at:.0} 秒：{:.2} 秒", begin.elapsed().as_secs_f64());
        }
    }
}
