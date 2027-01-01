//! 用真实的音频文件和本机 HTTP 服务测试，声音输出到空设备。

use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::Receiver;
use std::thread::{self, sleep};
use std::time::{Duration, Instant};

use videofm_player::{Event, Output, Player};

fn media(name: &str) -> String {
    format!("{}/tests/media/{name}", env!("CARGO_MANIFEST_DIR"))
}

fn start() -> (Player, Receiver<Event>) {
    Player::new(Output::Null)
}

#[track_caller]
fn next(events: &Receiver<Event>) -> Event {
    events
        .recv_timeout(Duration::from_secs(8))
        .expect("没有等到事件")
}

/// 对第几个请求怎么答复。
#[derive(Clone, Copy)]
enum Act {
    Serve,
    /// 直接断开。
    Drop,
    /// 只发一半就断开。
    Half,
    Refuse,
    /// 一直不答复。
    Hang,
}

/// 提供 `media` 目录的服务，返回地址和请求次数。
fn server(act: impl Fn(u32) -> Act + Send + Sync + 'static) -> (String, Arc<AtomicU32>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    let count = Arc::new(AtomicU32::new(0));
    let (seen, act) = (count.clone(), Arc::new(act));
    thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let (seen, act) = (seen.clone(), act.clone());
            thread::spawn(move || serve(stream, &seen, &*act));
        }
    });
    (address, count)
}

fn serve(mut stream: TcpStream, seen: &AtomicU32, act: &dyn Fn(u32) -> Act) -> Option<()> {
    let mut reader = BufReader::new(stream.try_clone().unwrap());
    loop {
        let (mut path, mut range) = (String::new(), None);
        loop {
            let mut line = String::new();
            if reader.read_line(&mut line).ok()? == 0 {
                return None;
            }
            if let Some(rest) = line.strip_prefix("GET /") {
                path = rest.split(' ').next()?.to_owned();
            } else if let Some(rest) = line.to_lowercase().strip_prefix("range: bytes=") {
                let (a, b) = rest.trim().split_once('-')?;
                range = Some((a.parse::<usize>().ok()?, b.parse::<usize>().ok()?));
            } else if line.trim().is_empty() {
                break;
            }
        }
        let act = act(seen.fetch_add(1, Ordering::SeqCst));
        let data = std::fs::read(media(&path)).ok()?;
        let (from, to) = range.unwrap_or((0, data.len() - 1));
        let body = &data[from..(to + 1).min(data.len())];
        let status = if range.is_some() { 206 } else { 200 };
        let head = format!(
            "HTTP/1.1 {status} OK\r\nContent-Length: {}\r\n\r\n",
            body.len()
        );
        match act {
            Act::Serve => {
                stream.write_all(head.as_bytes()).ok()?;
                stream.write_all(body).ok()?;
            }
            Act::Drop => return None,
            Act::Half => {
                stream.write_all(head.as_bytes()).ok()?;
                stream.write_all(&body[..body.len() / 2]).ok()?;
                return None;
            }
            Act::Refuse => {
                let reply = b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\n\r\n";
                stream.write_all(reply).ok()?;
            }
            Act::Hang => sleep(Duration::from_secs(30)),
        }
    }
}

/// 直播断开后接着收听，一直连不上才算失败。
#[test]
fn live_reconnects_until_refused() {
    let (base, count) = server(|n| match n {
        0 | 1 => Act::Serve,
        _ => Act::Refuse,
    });
    let (player, events) = start();
    let entry = player.load_live(&[format!("{base}/live.flv")], &[], 100.0);
    assert_eq!(next(&events), Event::Started(entry));
    assert_eq!(player.duration(), None);
    let Event::Failed(failed, reason) = next(&events) else {
        panic!("应当失败");
    };
    assert_eq!(failed, entry);
    assert!(reason.contains("403"), "{reason}");
    assert!(count.load(Ordering::SeqCst) >= 4);
    let heard = player.position() - 100.0;
    assert!(heard > 1.5, "只听了 {heard} 秒");
}

#[test]
fn plays_to_the_end() {
    let (player, events) = start();
    let entry = player.load(&[&media("short.m4a")], &[], 0.0);
    assert_eq!(next(&events), Event::Started(entry));
    let begin = Instant::now();
    assert_eq!(next(&events), Event::Finished(entry));
    let took = begin.elapsed().as_secs_f64();
    assert!((0.35..0.9).contains(&took), "{took}");
}

#[test]
fn plays_every_container() {
    let (url, _) = server(|_| Act::Serve);
    for (name, duration) in [("list.m3u8", 12.0), ("steps.m4a", 40.0), ("long.m4a", 60.0)] {
        for base in [media(name), format!("{url}/{name}")] {
            let (player, events) = start();
            let entry = player.load(&[&base], &[], duration - 0.6);
            assert_eq!(next(&events), Event::Started(entry), "{base}");
            assert!(
                (player.duration().unwrap() - duration).abs() < 0.1,
                "{base}"
            );
            assert_eq!(next(&events), Event::Finished(entry), "{base}");
            assert!((player.position() - duration).abs() < 0.2, "{base}");
        }
    }
}

#[test]
fn seeking_lands_on_the_right_sound() {
    let (player, events) = start();
    let entry = player.load(&[&media("steps.m4a")], &[], 0.0);
    assert_eq!(next(&events), Event::Started(entry));
    // 频率每 5 秒升高 100 Hz，越往后峰值所在频段越高
    let peak = |at: f64| {
        player.seek(at);
        sleep(Duration::from_millis(400));
        let now = player.position();
        assert!((at..at + 0.5).contains(&now), "{at} {now}");
        let levels = player.spectrum();
        (0..levels.len())
            .max_by(|a, b| levels[*a].total_cmp(&levels[*b]))
            .unwrap()
    };
    let (low, high, back) = (peak(1.0), peak(36.5), peak(2.0));
    assert!(low < high, "{low} {high}");
    assert_eq!(low, back);
}

#[test]
fn replacing_a_track_is_not_an_ending() {
    let (player, events) = start();
    let first = player.load(&[&media("long.m4a")], &[], 0.0);
    assert_eq!(next(&events), Event::Started(first));
    let second = player.load(&[&media("short.m4a")], &[], 0.0);
    assert_eq!(next(&events), Event::Started(second));
    assert_eq!(next(&events), Event::Finished(second));
}

#[test]
fn pausing_holds_the_position() {
    let (player, events) = start();
    let entry = player.load(&[&media("long.m4a")], &[], 0.0);
    assert_eq!(next(&events), Event::Started(entry));
    sleep(Duration::from_millis(200));
    player.set_pause(true);
    sleep(Duration::from_millis(50));
    let at = player.position();
    sleep(Duration::from_millis(200));
    assert_eq!(player.position(), at);
    player.seek(30.0);
    sleep(Duration::from_millis(200));
    assert_eq!(player.position(), 30.0);
    player.set_pause(false);
    sleep(Duration::from_millis(300));
    assert!(player.position() > 30.1);
}

#[test]
fn survives_a_flaky_network() {
    // 每三个请求断一次，还有一次只发一半
    let (url, count) = server(|n| match n {
        1 => Act::Half,
        n if n % 3 == 0 => Act::Drop,
        _ => Act::Serve,
    });
    let (player, events) = start();
    let entry = player.load(&[&format!("{url}/long.m4a")], &[], 55.0);
    assert_eq!(next(&events), Event::Started(entry));
    assert_eq!(next(&events), Event::Finished(entry));
    assert!(count.load(Ordering::SeqCst) >= 4);
}

#[test]
fn reports_an_expired_address() {
    let (url, count) = server(|n| if n < 3 { Act::Serve } else { Act::Refuse });
    let (player, events) = start();
    let entry = player.load(&[&format!("{url}/long.m4a")], &[], 0.0);
    assert_eq!(next(&events), Event::Started(entry));
    player.seek(50.0);
    match next(&events) {
        Event::Failed(e, reason) => {
            assert_eq!(e, entry);
            assert!(reason.contains("失效"), "{reason}");
        }
        other => panic!("{other:?}"),
    }
    assert!((player.position() - 50.0).abs() < 0.1);
    assert!(count.load(Ordering::SeqCst) < 16);
}

#[test]
fn a_stuck_server_does_not_block_the_next_track() {
    let (url, _) = server(|_| Act::Hang);
    let (player, events) = start();
    player.load(&[&format!("{url}/long.m4a")], &[], 0.0);
    sleep(Duration::from_millis(200));
    let begin = Instant::now();
    let entry = player.load(&[&media("long.m4a")], &[], 0.0);
    assert_eq!(next(&events), Event::Started(entry));
    player.load(&[&format!("{url}/long.m4a")], &[], 0.0);
    sleep(Duration::from_millis(200));
    drop(player);
    assert!(
        begin.elapsed() < Duration::from_secs(1),
        "{:?}",
        begin.elapsed()
    );
}

#[test]
fn reports_what_it_cannot_play() {
    let (player, events) = start();
    for name in ["没有这个文件", "player.rs", "media/list0.aac"] {
        let path = format!("{}/tests/{name}", env!("CARGO_MANIFEST_DIR"));
        let entry = player.load(&[&path], &[], 0.0);
        assert!(
            matches!(next(&events), Event::Failed(e, _) if e == entry),
            "{name}"
        );
    }
}

#[test]
fn a_crashing_decoder_only_loses_one_track() {
    let (player, events) = start();
    let entry = player.load(&[&media("odd.m4a")], &[], 0.0);
    while !matches!(next(&events), Event::Failed(e, _) if e == entry) {}
    let entry = player.load(&[&media("short.m4a")], &[], 0.0);
    assert_eq!(next(&events), Event::Started(entry));
}

#[test]
fn rapid_changes_end_on_the_last_one() {
    let (player, events) = start();
    let mut last = 0;
    for i in 0..60 {
        last = player.load(&[&media("long.m4a")], &[], f64::from(i));
        player.seek(f64::from(60 - i) * 0.9);
        if i % 7 == 0 {
            sleep(Duration::from_millis(15));
        }
    }
    while next(&events) != Event::Started(last) {}
}

#[test]
fn switches_to_another_address() {
    let (bad, refused) = server(|_| Act::Refuse);
    let (player, events) = start();
    let urls = [format!("{bad}/long.m4a"), media("long.m4a")];
    let begin = Instant::now();
    let entry = player.load(&urls, &[], 0.0);
    assert_eq!(next(&events), Event::Started(entry));
    assert!(begin.elapsed() < Duration::from_secs(1), "换地址不用等");
    player.seek(30.0);
    sleep(Duration::from_millis(500));
    assert!(player.position() > 30.0);
    assert_eq!(refused.load(Ordering::SeqCst), 1, "之后一直用能用的");
}
