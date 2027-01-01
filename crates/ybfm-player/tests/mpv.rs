//! 用真实的 mpv 测试，声音输出到空设备。

use std::sync::mpsc::Receiver;
use std::thread::sleep;
use std::time::{Duration, Instant};

use ybfm_player::{Event, Player};

fn start() -> (Player, Receiver<Event>) {
    Player::spawn(&["--ao=null"]).expect("需要安装 mpv")
}

fn tone(hz: u32, seconds: f32) -> String {
    format!("av://lavfi:sine=frequency={hz}:sample_rate=48000:duration={seconds}")
}

fn next(events: &Receiver<Event>) -> Event {
    events
        .recv_timeout(Duration::from_secs(5))
        .expect("没有等到事件")
}

#[test]
fn plays_to_the_end() {
    let (player, events) = start();
    let entry = player.load(&tone(440, 0.5), &[]).unwrap();
    assert_eq!(next(&events), Event::Started);
    assert_eq!(next(&events), Event::Finished(entry));
}

#[test]
fn replacing_a_track_is_not_an_ending() {
    let (player, events) = start();
    player.load(&tone(440, 30.0), &[]).unwrap();
    assert_eq!(next(&events), Event::Started);
    let second = player.load(&tone(880, 0.3), &[]).unwrap();
    assert_eq!(next(&events), Event::Started);
    assert_eq!(next(&events), Event::Finished(second));
}

#[test]
fn reports_a_bad_address() {
    let (player, events) = start();
    let entry = player.load("/不存在/的文件", &[]).unwrap();
    assert!(matches!(next(&events), Event::Failed(e, _) if e == entry));
}

#[test]
fn accepts_headers_with_commas() {
    let (player, events) = start();
    let headers = [("User-Agent".to_owned(), "A (KHTML, like Gecko)".to_owned())];
    player.load(&tone(440, 5.0), &headers).unwrap();
    assert_eq!(next(&events), Event::Started);
}

#[test]
fn pauses_and_seeks() {
    let (player, events) = start();
    assert_eq!(player.position(), None);
    player.load("av://lavfi:anullsrc=duration=60", &[]).unwrap();
    assert_eq!(next(&events), Event::Started);
    player.set_pause(true).unwrap();
    sleep(Duration::from_millis(100));
    let at = player.position().unwrap();
    sleep(Duration::from_millis(200));
    assert_eq!(player.position().unwrap(), at);
    player.set_volume(30).unwrap();
    player.set_mute(true).unwrap();
}

#[test]
fn spectrum_follows_the_pitch() {
    let peak = |hz| {
        let (player, events) = start();
        player.set_spectrum(true).unwrap();
        player.load(&tone(hz, 10.0), &[]).unwrap();
        assert_eq!(next(&events), Event::Started);
        sleep(Duration::from_millis(500));
        let levels = player.spectrum().expect("没有频谱");
        let peak = (0..levels.len())
            .max_by(|a, b| levels[*a].total_cmp(&levels[*b]))
            .unwrap();
        assert!(levels[peak] > 0.3, "{levels:?}");
        player.set_spectrum(false).unwrap();
        assert_eq!(player.spectrum(), None);
        peak
    };
    let (low, middle, high) = (peak(100), peak(1000), peak(8000));
    assert!(low < middle && middle < high, "{low} {middle} {high}");
}

#[test]
fn spectrum_works_at_any_sample_rate() {
    for rate in [8000, 22050, 44100, 96000] {
        let (player, events) = start();
        player
            .load(
                &format!("av://lavfi:sine=sample_rate={rate}:duration=10"),
                &[],
            )
            .unwrap();
        assert_eq!(next(&events), Event::Started);
        player.set_spectrum(true).unwrap();
        sleep(Duration::from_millis(500));
        let levels = player
            .spectrum()
            .unwrap_or_else(|| panic!("{rate} Hz 没有频谱"));
        assert!(levels.iter().any(|l| *l > 0.3), "{rate} Hz {levels:?}");
    }
}

#[test]
fn closes_quickly_and_reports_it() {
    let (player, events) = start();
    player.load(&tone(440, 30.0), &[]).unwrap();
    assert_eq!(next(&events), Event::Started);
    let begin = Instant::now();
    drop(player);
    assert!(
        begin.elapsed() < Duration::from_millis(900),
        "{:?}",
        begin.elapsed()
    );
    assert_eq!(next(&events), Event::Exited);
}
