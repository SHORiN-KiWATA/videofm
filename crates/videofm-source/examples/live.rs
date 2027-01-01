//! 检查直播间取到的是哪种画面：cargo run -p videofm-source --example live -- 房间号…
//! 环境变量 BILIBILI_COOKIE 为登录信息，可以不设。
use videofm_core::{Sort, Source};

fn main() {
    let sources = videofm_source::Sources::default();
    sources.set_login(std::env::var("BILIBILI_COOKIE").ok());
    for id in std::env::args().skip(1) {
        let found = sources.search(Source::BiliLive, &id, 1, false, Sort::Recommended);
        let video = found.and_then(|list| match list.first() {
            Some(track) => sources.video(track),
            None => Err(videofm_source::Error("没有找到".into())),
        });
        match video {
            Ok(video) => println!("{id} {}", video.url),
            Err(e) => println!("{id} {e}"),
        }
    }
}
