//! 检查直播间取到的是哪种画面：cargo run -p videofm-source --example live -- 房间号…
//! 环境变量 BILIBILI_COOKIE 为登录信息，可以不设；设了 CHAT 就改为接收弹幕。
use videofm_core::{Sort, Source};

fn main() {
    let sources = videofm_source::Sources::default();
    sources.set_login(std::env::var("BILIBILI_COOKIE").ok());
    for id in std::env::args().skip(1) {
        let found = sources.search(Source::BiliLive, &id, 1, false, Sort::Recommended);
        let track = found.as_ref().ok().and_then(|list| list.first()).cloned();
        let video = found.and_then(|_| match &track {
            Some(track) => sources.video(track),
            None => Err(videofm_source::Error("没有找到".into())),
        });
        if let Some(track) = track.filter(|_| std::env::var("CHAT").is_ok()) {
            let end = std::time::Instant::now() + std::time::Duration::from_secs(40);
            let rules = sources.live_rules(&track);
            let (mut count, mut blocked) = (0, 0);
            let alive = || std::time::Instant::now() < end;
            sources.live_comments(&track, &alive, &mut |c| {
                count += 1;
                blocked += u32::from(!rules.allow(&c));
            });
            println!("{id} 40 秒收到 {count} 条弹幕，屏蔽 {blocked} 条");
            continue;
        }
        match video {
            Ok(video) => println!("{id} {}", video.url),
            Err(e) => println!("{id} {e}"),
        }
    }
}
