//! 系统的媒体控制（MPRIS）：媒体键、桌面上的播放卡片等。由后台提供，所以关掉窗口后也在。

use std::collections::HashMap;
use std::fs;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::mpsc::Receiver;
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread;

use videofm_core::protocol::{Playback, Request, Response};
use videofm_core::{Source, Track};
use videofm_daemon::{Handle, Now};
use zbus::blocking::{Connection, connection};
use zbus::fdo::{self, RequestNameFlags};
use zbus::zvariant::{ObjectPath, Value};

use crate::service;

const PATH: &str = "/org/mpris/MediaPlayer2";
const PLAYER: &str = "org.mpris.MediaPlayer2.Player";
const NAME: &str = "org.mpris.MediaPlayer2.videofm";
/// 封面文件名的开头。
const COVER: &str = "cover-";

/// 会变的属性，顺序固定。
type Properties = [(&'static str, Value<'static>); 5];

/// 给桌面看的内容。封面下载好之后才有，是 `(网上的地址, 本机文件的地址)`。
#[derive(Default)]
struct State {
    now: Now,
    cover: Option<(String, String)>,
}

/// 在会话总线上出现。没有总线时照常运行。`dir` 用来放当前的封面。
pub fn show(handle: Handle, exe: PathBuf, dir: PathBuf) {
    thread::spawn(move || {
        if let Err(e) = run(&handle, exe, dir) {
            eprintln!("无法接入系统的媒体控制：{e}");
        }
    });
}

/// 一直运行到后台停止。
fn run(handle: &Handle, exe: PathBuf, dir: PathBuf) -> zbus::Result<()> {
    let changes = handle.observe();
    let Ok(now) = changes.recv() else {
        return Ok(());
    };
    let state = Arc::new(Mutex::new(State { now, cover: None }));
    let root = Root {
        handle: handle.clone(),
        exe,
    };
    let player = Player {
        handle: handle.clone(),
        state: state.clone(),
    };
    let bus = connection::Builder::session()?
        .serve_at(PATH, root)?
        .serve_at(PATH, player)?
        .build()?;
    claim(&bus)?;
    let sent = properties(&lock(&state)).into();
    let board = Arc::new(Board { bus, state, sent });
    {
        let (board, covers) = (board.clone(), handle.observe());
        thread::spawn(move || follow_covers(&covers, &board, &dir));
    }
    for now in changes {
        let old = std::mem::replace(&mut lock(&board.state).now, now.clone());
        board.publish()?;
        if now.jumps != old.jumps {
            let at = micros(handle.position());
            (board.bus).emit_signal(None::<&str>, PATH, PLAYER, "Seeked", &at)?;
        }
    }
    Ok(())
}

/// 把变了的属性通知出去。
struct Board {
    bus: Connection,
    state: Arc<Mutex<State>>,
    /// 上次通知时的样子。
    sent: Mutex<Properties>,
}

impl Board {
    fn publish(&self) -> zbus::Result<()> {
        let mut sent = lock(&self.sent);
        let new = properties(&lock(&self.state));
        let changed: HashMap<_, _> = (new.iter().zip(sent.iter()))
            .filter(|(new, old)| new != old)
            .map(|((name, value), _)| (*name, value))
            .collect();
        if !changed.is_empty() {
            let body = (PLAYER, changed, [""; 0].as_slice());
            let properties = "org.freedesktop.DBus.Properties";
            (self.bus).emit_signal(None::<&str>, PATH, properties, "PropertiesChanged", &body)?;
        }
        *sent = new;
        Ok(())
    }
}

/// 不少桌面只认本机的图片，所以先下载下来。只留当前的一张。
fn follow_covers(changes: &Receiver<Now>, board: &Board, dir: &Path) {
    clear_covers(dir, None);
    let mut shown = String::new();
    let mut newer = None;
    while let Some(now) = newer.take().or_else(|| changes.recv().ok()) {
        // 连着换歌时只取最后一首的
        let now = changes.try_iter().last().unwrap_or(now);
        let Some(track) = now.track else { continue };
        if track.cover_url.is_empty() || track.cover_url == shown {
            continue;
        }
        // 没取到的等下次有变化时再试
        let Some(file) = save_cover(&track, dir) else {
            continue;
        };
        // 下载时可能又换了歌
        newer = changes.try_iter().last();
        let current = newer.as_ref().and_then(|n: &Now| n.track.as_ref());
        if current.is_some_and(|t| t.cover_url != track.cover_url) {
            let _ = fs::remove_file(file);
            continue;
        }
        shown.clone_from(&track.cover_url);
        lock(&board.state).cover = Some((track.cover_url, file_uri(&file)));
        if board.publish().is_err() {
            return;
        }
        clear_covers(dir, Some(&file));
    }
    clear_covers(dir, None);
}

/// 文件名随地址变化，免得桌面把新封面当成旧的。
fn save_cover(track: &Track, dir: &Path) -> Option<PathBuf> {
    let bytes = videofm_gui::fetch_cover(track)?;
    let kind = match bytes.as_slice() {
        [0xff, 0xd8, ..] => "jpg",
        [0x89, b'P', ..] => "png",
        _ => "webp",
    };
    let mut hash = DefaultHasher::new();
    track.cover_url.hash(&mut hash);
    let file = dir.join(format!("{COVER}{:016x}.{kind}", hash.finish()));
    match fs::write(&file, bytes) {
        Ok(()) => Some(file),
        Err(e) => {
            eprintln!("封面保存失败：{e}");
            None
        }
    }
}

fn clear_covers(dir: &Path, keep: Option<&Path>) {
    for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
        let ours = entry.file_name().to_string_lossy().starts_with(COVER);
        if ours && keep != Some(&entry.path()) {
            let _ = fs::remove_file(entry.path());
        }
    }
}

fn file_uri(path: &Path) -> String {
    let mut uri = String::from("file://");
    for byte in path.as_os_str().as_bytes() {
        match byte {
            b'/' | b'-' | b'.' | b'_' | b'~' => uri.push(char::from(*byte)),
            b if b.is_ascii_alphanumeric() => uri.push(char::from(*b)),
            b => uri += &format!("%{b:02X}"),
        }
    }
    uri
}

/// 名字被另一个实例占着时，按规范加上进程号。
fn claim(bus: &Connection) -> zbus::Result<()> {
    let flags = RequestNameFlags::DoNotQueue.into();
    match bus.request_name_with_flags(NAME, flags) {
        Err(zbus::Error::NameTaken) => {
            let name = format!("{NAME}.instance{}", std::process::id());
            bus.request_name_with_flags(name, flags).map(drop)
        }
        result => result.map(drop),
    }
}

fn lock<T>(value: &Mutex<T>) -> MutexGuard<'_, T> {
    value.lock().unwrap_or_else(|e| e.into_inner())
}

fn properties(state: &State) -> Properties {
    let now = &state.now;
    [
        ("PlaybackStatus", status(now).into()),
        ("Metadata", metadata(state).into()),
        ("Volume", volume(now).into()),
        ("CanGoPrevious", now.track.is_some().into()),
        ("CanSeek", can_seek(now).into()),
    ]
}

/// 加载也算在播放，免得每次换歌都闪一下。
fn status(now: &Now) -> &'static str {
    match (now.video, now.playback) {
        (Some(true), _) | (None, Playback::Playing | Playback::Loading) => "Playing",
        (Some(false), _) | (None, Playback::Paused) => "Paused",
        (None, Playback::Stopped) => "Stopped",
    }
}

fn volume(now: &Now) -> f64 {
    match now.muted {
        true => 0.0,
        false => f64::from(now.volume) / 100.0,
    }
}

/// 直播没有时长，也不能跳转。
fn length(now: &Now) -> Option<f64> {
    let live = now.track.as_ref().is_none_or(Track::is_live);
    (!live && now.duration > 0.0).then_some(now.duration)
}

fn can_seek(now: &Now) -> bool {
    length(now).is_some()
}

fn metadata(state: &State) -> HashMap<&'static str, Value<'static>> {
    let now = &state.now;
    let Some(track) = &now.track else {
        return HashMap::new();
    };
    let title = track.full_title(now.part.as_deref());
    let mut data = HashMap::from([
        ("mpris:trackid", track_id(track).into()),
        ("xesam:title", title.into()),
        ("xesam:url", track.url.clone().into()),
    ]);
    if !track.artist.is_empty() {
        data.insert("xesam:artist", vec![track.artist.clone()].into());
    }
    if let Some(length) = length(now) {
        data.insert("mpris:length", micros(length).into());
    }
    if let Some((url, file)) = &state.cover
        && *url == track.cover_url
    {
        data.insert("mpris:artUrl", file.clone().into());
    }
    data
}

/// 对象路径里只能有字母、数字和下划线。
fn track_id(track: &Track) -> ObjectPath<'static> {
    let source = match track.source {
        Source::Bilibili => "bilibili",
        Source::Youtube => "youtube",
        Source::BiliLive => "bili_live",
    };
    let id: String = track.id.bytes().map(|b| format!("{b:02x}")).collect();
    let path = format!("/videofm/{source}/v{id}/{}", track.part);
    ObjectPath::try_from(path).expect("只含允许的字符")
}

fn micros(seconds: f64) -> i64 {
    (seconds * 1e6).round() as i64
}

fn ask(handle: &Handle, request: Request) -> fdo::Result<()> {
    match handle.request(request) {
        Response::Error(e) => Err(fdo::Error::Failed(e)),
        _ => Ok(()),
    }
}

struct Root {
    handle: Handle,
    exe: PathBuf,
}

#[zbus::interface(name = "org.mpris.MediaPlayer2")]
impl Root {
    fn raise(&self) {
        service::open_window(&self.exe, None);
    }

    fn quit(&self) -> fdo::Result<()> {
        ask(&self.handle, Request::Quit)
    }

    #[zbus(property(emits_changed_signal = "const"))]
    fn can_raise(&self) -> bool {
        true
    }

    #[zbus(property(emits_changed_signal = "const"))]
    fn can_quit(&self) -> bool {
        true
    }

    #[zbus(property(emits_changed_signal = "const"))]
    fn has_track_list(&self) -> bool {
        false
    }

    #[zbus(property(emits_changed_signal = "const"))]
    fn identity(&self) -> &'static str {
        videofm_gui::NAME
    }

    #[zbus(property(emits_changed_signal = "const"))]
    fn desktop_entry(&self) -> &'static str {
        "videofm"
    }

    #[zbus(property(emits_changed_signal = "const"))]
    fn supported_uri_schemes(&self) -> Vec<String> {
        Vec::new()
    }

    #[zbus(property(emits_changed_signal = "const"))]
    fn supported_mime_types(&self) -> Vec<String> {
        Vec::new()
    }
}

struct Player {
    handle: Handle,
    state: Arc<Mutex<State>>,
}

impl Player {
    fn state(&self) -> MutexGuard<'_, State> {
        lock(&self.state)
    }

    /// 正在看视频时控制的是视频，不关掉它。
    fn set_paused(&self, paused: bool) -> fdo::Result<()> {
        let watching = self.state().now.video.is_some();
        let request = match (watching, paused) {
            (true, on) => Request::PauseVideo { on },
            (false, true) => Request::Pause,
            (false, false) => Request::Play,
        };
        ask(&self.handle, request)
    }
}

#[zbus::interface(name = "org.mpris.MediaPlayer2.Player")]
impl Player {
    fn next(&self) -> fdo::Result<()> {
        ask(&self.handle, Request::Next)
    }

    fn previous(&self) -> fdo::Result<()> {
        ask(&self.handle, Request::Prev)
    }

    fn play(&self) -> fdo::Result<()> {
        self.set_paused(false)
    }

    fn pause(&self) -> fdo::Result<()> {
        self.set_paused(true)
    }

    fn play_pause(&self) -> fdo::Result<()> {
        let video = self.state().now.video;
        ask(
            &self.handle,
            match video {
                Some(on) => Request::PauseVideo { on },
                None => Request::Toggle,
            },
        )
    }

    /// 没有单独的停止，停在原处。
    fn stop(&self) -> fdo::Result<()> {
        self.set_paused(true)
    }

    fn seek(&self, offset: i64) -> fdo::Result<()> {
        let Some(length) = length(&self.state().now) else {
            return Ok(());
        };
        let seconds = self.handle.position() + offset as f64 / 1e6;
        // 规范要求超出结尾时换下一首
        let request = match seconds > length {
            true => Request::Next,
            false => Request::Seek { seconds },
        };
        ask(&self.handle, request)
    }

    /// 已经换了一首，或者超出范围时不理会，规范如此。
    fn set_position(&self, track: ObjectPath<'_>, position: i64) -> fdo::Result<()> {
        let valid = {
            let now = &self.state().now;
            let current = now.track.as_ref().is_some_and(|t| track_id(t) == track);
            current && length(now).is_some_and(|l| (0..=micros(l)).contains(&position))
        };
        if !valid {
            return Ok(());
        }
        let seconds = position as f64 / 1e6;
        ask(&self.handle, Request::Seek { seconds })
    }

    fn open_uri(&self, _uri: &str) -> fdo::Result<()> {
        Err(fdo::Error::NotSupported("不支持打开地址".into()))
    }

    #[zbus(signal)]
    async fn seeked(
        emitter: &zbus::object_server::SignalEmitter<'_>,
        position: i64,
    ) -> zbus::Result<()>;

    #[zbus(property)]
    fn playback_status(&self) -> &'static str {
        status(&self.state().now)
    }

    #[zbus(property)]
    fn metadata(&self) -> HashMap<&'static str, Value<'static>> {
        metadata(&self.state())
    }

    #[zbus(property)]
    fn volume(&self) -> f64 {
        volume(&self.state().now)
    }

    #[zbus(property)]
    fn set_volume(&self, volume: f64) -> fdo::Result<()> {
        if volume.is_nan() {
            return Err(fdo::Error::InvalidArgs("音量无效".into()));
        }
        let Response::Ok(status) = self.handle.request(Request::Status) else {
            return Err(fdo::Error::Failed("后台已停止".into()));
        };
        let mut settings = status.settings;
        settings.volume = (volume * 100.0).round().clamp(0.0, 100.0) as u8;
        settings.muted = false;
        let volume = settings.volume;
        ask(&self.handle, Request::SetSettings { settings })?;
        // 返回后会马上通知新的音量
        let now = &mut self.state().now;
        (now.volume, now.muted) = (volume, false);
        Ok(())
    }

    #[zbus(property(emits_changed_signal = "false"))]
    fn position(&self) -> i64 {
        micros(self.handle.position())
    }

    #[zbus(property(emits_changed_signal = "const"))]
    fn rate(&self) -> f64 {
        1.0
    }

    #[zbus(property(emits_changed_signal = "const"))]
    fn minimum_rate(&self) -> f64 {
        1.0
    }

    #[zbus(property(emits_changed_signal = "const"))]
    fn maximum_rate(&self) -> f64 {
        1.0
    }

    /// 放到最后一首时会停下，其他时候总有下一首。
    #[zbus(property(emits_changed_signal = "const"))]
    fn can_go_next(&self) -> bool {
        true
    }

    #[zbus(property)]
    fn can_go_previous(&self) -> bool {
        self.state().now.track.is_some()
    }

    /// 没有歌时从推荐开始。
    #[zbus(property(emits_changed_signal = "const"))]
    fn can_play(&self) -> bool {
        true
    }

    #[zbus(property(emits_changed_signal = "const"))]
    fn can_pause(&self) -> bool {
        true
    }

    #[zbus(property)]
    fn can_seek(&self) -> bool {
        can_seek(&self.state().now)
    }

    #[zbus(property(emits_changed_signal = "const"))]
    fn can_control(&self) -> bool {
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn now(source: Source, playback: Playback) -> Now {
        let track = Track {
            id: "BV1-x_".into(),
            source,
            title: "歌".into(),
            artist: "谁".into(),
            duration: 60,
            url: "https://example.com/v".into(),
            cover_url: "https://example.com/c.jpg".into(),
            part: 1,
            online: None,
            collection: None,
        };
        Now {
            track: Some(track),
            playback,
            duration: 60.5,
            volume: 40,
            ..Now::default()
        }
    }

    #[test]
    fn describes_a_song() {
        let now = now(Source::Bilibili, Playback::Loading);
        assert_eq!(status(&now), "Playing");
        let mut state = State { now, cover: None };
        let data = metadata(&state);
        assert_eq!(data["mpris:length"], 60_500_000i64.into());
        assert_eq!(data["xesam:title"], "歌".into());
        assert!(!data.contains_key("mpris:artUrl"), "还没下载好");
        let file = file_uri(Path::new("/tmp/封 面.jpg"));
        assert_eq!(file, "file:///tmp/%E5%B0%81%20%E9%9D%A2.jpg");
        state.cover = Some(("https://example.com/c.jpg".into(), file.clone()));
        assert_eq!(metadata(&state)["mpris:artUrl"], file.into());
        state.cover = Some(("https://example.com/上一首.jpg".into(), String::new()));
        assert!(!metadata(&state).contains_key("mpris:artUrl"));
        state.now.part = Some("下".into());
        assert_eq!(metadata(&state)["xesam:title"], "歌 P2 下".into());
    }

    #[test]
    fn a_live_room_has_no_length() {
        let now = now(Source::BiliLive, Playback::Playing);
        assert!(!can_seek(&now));
        let state = State { now, cover: None };
        assert!(!metadata(&state).contains_key("mpris:length"));
    }

    #[test]
    fn nothing_to_play_and_odd_ids() {
        let empty = State::default();
        assert_eq!(status(&empty.now), "Stopped");
        assert!(metadata(&empty).is_empty() && !can_seek(&empty.now));
        let now = now(Source::Youtube, Playback::Paused);
        let mut odd = State { now, cover: None };
        let track = odd.now.track.as_mut().unwrap();
        (track.id, track.cover_url, track.artist) = ("".into(), "".into(), "".into());
        let data = metadata(&odd);
        assert!(!data.contains_key("mpris:artUrl") && !data.contains_key("xesam:artist"));
    }

    #[test]
    fn watching_follows_the_video() {
        let mut now = now(Source::Bilibili, Playback::Paused);
        now.video = Some(true);
        assert_eq!(status(&now), "Playing");
        now.video = Some(false);
        assert_eq!(status(&now), "Paused");
        now.muted = true;
        assert_eq!(volume(&now), 0.0);
    }
}
