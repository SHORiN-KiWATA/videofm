use crate::model::{
    AppConfig, DaemonRequest, DaemonResponse, PlayMode, PlaybackState, RadioState, SearchSource,
    StatusSnapshot, Track,
};
use crate::mpv::MpvProcess;
use crate::paths::AppPaths;
use crate::provider;
use crate::queue::QueueState;
use serde_json::Value;
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

struct DaemonCore {
    paths: AppPaths,
    config: AppConfig,
    queue: QueueState,
    mpv: Option<MpvProcess>,
    loading: bool,
    consecutive_errors: u32,
    refill_in_progress: Arc<AtomicBool>,
    shutdown_flag: Arc<AtomicBool>,
}

impl DaemonCore {
    fn load(paths: AppPaths) -> Self {
        let config: AppConfig = fs::read_to_string(paths.config_file())
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default();

        let default_vol = config.default_volume.unwrap_or(80).clamp(0, 150);
        let mut queue: QueueState = fs::read_to_string(paths.state_file())
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_else(|| QueueState::new(default_vol));
        queue.reseed_if_zero();

        Self {
            paths,
            config,
            queue,
            mpv: None,
            loading: false,
            consecutive_errors: 0,
            refill_in_progress: Arc::new(AtomicBool::new(false)),
            shutdown_flag: Arc::new(AtomicBool::new(false)),
        }
    }

    fn save_state(&self) {
        let target = self.paths.state_file();
        let tmp = target.with_extension("json.tmp");
        if let Ok(json) = serde_json::to_string_pretty(&self.queue)
            && fs::write(&tmp, json).is_ok()
        {
            let _ = fs::rename(&tmp, &target);
        }
    }

    fn ensure_mpv(&mut self, core_arc: &Arc<Mutex<DaemonCore>>) -> Result<(), String> {
        let alive = self.mpv.as_mut().is_some_and(MpvProcess::is_alive);
        if alive {
            return Ok(());
        }
        let mpv_sock = self.paths.mpv_socket();
        let proc = MpvProcess::spawn(
            &mpv_sock,
            self.config.cookies_from_browser.as_deref(),
            self.queue.volume,
        )?;
        let sock_clone = proc.socket_path().to_path_buf();
        self.mpv = Some(proc);
        spawn_mpv_event_listener(
            sock_clone,
            Arc::clone(core_arc),
            Arc::clone(&self.shutdown_flag),
        );
        Ok(())
    }

    fn play_current(&mut self, core_arc: &Arc<Mutex<DaemonCore>>) -> Result<Track, String> {
        let track = self
            .queue
            .current_track()
            .cloned()
            .ok_or_else(|| "no track selected in queue".to_string())?;
        self.ensure_mpv(core_arc)?;
        if let Some(mpv) = self.mpv.as_mut() {
            mpv.load_url(&track.url)?;
            self.loading = true;
        }
        self.save_state();
        Ok(track)
    }

    fn snapshot(&mut self) -> StatusSnapshot {
        let mut state = PlaybackState::Stopped;
        let mut position_sec = None;
        let mut duration_sec = self
            .queue
            .current_track()
            .and_then(|t| t.duration_sec)
            .map(|d| d as f64);
        let mut mpv_pid = None;

        if let Some(mpv) = self.mpv.as_mut()
            && mpv.is_alive()
        {
            mpv_pid = Some(mpv.pid());
            let idle = mpv.get_idle_active().unwrap_or(true);
            if idle {
                state = if self.loading {
                    PlaybackState::Loading
                } else {
                    PlaybackState::Stopped
                };
            } else {
                self.loading = false;
                let paused = mpv.get_pause().unwrap_or(false);
                state = if paused {
                    PlaybackState::Paused
                } else {
                    PlaybackState::Playing
                };
                position_sec = mpv.get_time_pos();
                if let Some(d) = mpv.get_duration() {
                    duration_sec = Some(d);
                }
            }
        }

        StatusSnapshot {
            state,
            current_index: self.queue.current_index,
            current_track: self.queue.current_track().cloned(),
            position_sec,
            duration_sec,
            volume: self.queue.volume,
            mode: self.queue.mode,
            radio: self.queue.radio.clone(),
            queue_len: self.queue.tracks.len(),
            daemon_pid: std::process::id(),
            mpv_pid,
        }
    }

    fn maybe_trigger_radio_refill(&mut self, core_arc: &Arc<Mutex<DaemonCore>>) {
        if !self.queue.radio.enabled {
            return;
        }
        if self.queue.remaining_after_current() > 2 {
            return;
        }
        if self
            .refill_in_progress
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            return;
        }

        let seed = self.queue.radio.seed.clone();
        let source = self.queue.radio.source.unwrap_or(SearchSource::All);
        let exclude = self.queue.known_urls();
        let rng_val = self.queue.next_rand();
        let core_clone = Arc::clone(core_arc);
        let flag = Arc::clone(&self.refill_in_progress);

        thread::spawn(move || {
            let fetched =
                provider::fetch_radio_tracks(seed.as_deref(), source, &exclude, 8, rng_val);
            if let Ok((_used_seed, mut tracks)) = fetched
                && let Ok(mut core) = core_clone.lock()
                && core.queue.radio.enabled
                && !tracks.is_empty()
            {
                core.queue.shuffle_slice(&mut tracks);
                core.queue.add_tracks(tracks, false);
                core.save_state();
            }
            flag.store(false, Ordering::SeqCst);
        });
    }
}

fn spawn_mpv_event_listener(
    mpv_sock: std::path::PathBuf,
    core_arc: Arc<Mutex<DaemonCore>>,
    shutdown_flag: Arc<AtomicBool>,
) {
    thread::spawn(move || {
        let Ok(stream) = UnixStream::connect(&mpv_sock) else {
            return;
        };
        let mut reader = BufReader::new(stream);
        let mut line = String::new();
        while !shutdown_flag.load(Ordering::Relaxed) {
            line.clear();
            match reader.read_line(&mut line) {
                Ok(0) | Err(_) => break,
                Ok(_) => {
                    let Ok(v) = serde_json::from_str::<Value>(&line) else {
                        continue;
                    };
                    let Some(event) = v.get("event").and_then(Value::as_str) else {
                        continue;
                    };
                    match event {
                        "file-loaded" | "playback-restart" => {
                            if let Ok(mut core) = core_arc.lock() {
                                core.loading = false;
                                core.consecutive_errors = 0;
                            }
                        }
                        "end-file" => {
                            let reason = v.get("reason").and_then(Value::as_str).unwrap_or("");
                            if (reason == "eof" || reason == "error")
                                && let Ok(mut core) = core_arc.lock()
                            {
                                core.loading = false;
                                if reason == "error" {
                                    core.consecutive_errors += 1;
                                    if core.consecutive_errors >= 3 {
                                        core.save_state();
                                        continue;
                                    }
                                } else {
                                    core.consecutive_errors = 0;
                                }
                                let next_idx = core.queue.advance_next(true);
                                if next_idx.is_some() {
                                    let _ = core.play_current(&core_arc);
                                    core.maybe_trigger_radio_refill(&core_arc);
                                } else {
                                    core.save_state();
                                }
                            }
                        }
                        _ => {}
                    }
                }
            }
        }
    });
}

pub fn run_daemon(paths: AppPaths) -> Result<(), String> {
    paths.ensure_dirs()?;
    let sock_path = paths.daemon_socket();

    // If an active daemon is already listening, do not start a second one
    if sock_path.exists() {
        if UnixStream::connect(&sock_path).is_ok() {
            return Ok(());
        }
        let _ = fs::remove_file(&sock_path);
    }

    let listener = UnixListener::bind(&sock_path)
        .map_err(|e| format!("failed to bind daemon socket {:?}: {e}", sock_path))?;
    let _ = listener.set_nonblocking(true);

    let pid_file = paths.daemon_pid_file();
    let _ = fs::write(&pid_file, std::process::id().to_string());

    let core = Arc::new(Mutex::new(DaemonCore::load(paths.clone())));
    let shutdown_flag = {
        let g = core.lock().map_err(|e| e.to_string())?;
        Arc::clone(&g.shutdown_flag)
    };

    while !shutdown_flag.load(Ordering::Relaxed) {
        match listener.accept() {
            Ok((stream, _)) => {
                let core_clone = Arc::clone(&core);
                thread::spawn(move || handle_client(stream, core_clone));
            }
            Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                thread::sleep(Duration::from_millis(20));
            }
            Err(_) => {
                thread::sleep(Duration::from_millis(50));
            }
        }
    }

    // Clean teardown
    if let Ok(mut g) = core.lock() {
        if let Some(mut mpv) = g.mpv.take() {
            mpv.shutdown();
        }
        g.save_state();
    }
    let _ = fs::remove_file(&sock_path);
    let _ = fs::remove_file(&pid_file);
    Ok(())
}

fn handle_client(mut stream: UnixStream, core_arc: Arc<Mutex<DaemonCore>>) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(10)));

    let mut line = String::new();
    let read_res = {
        let mut reader = BufReader::new(&stream);
        reader.read_line(&mut line)
    };

    let response = match read_res {
        Ok(0) => return,
        Ok(_) => match serde_json::from_str::<DaemonRequest>(&line) {
            Ok(req) => dispatch_request(req, &core_arc),
            Err(e) => DaemonResponse::err(format!("invalid request: {e}")),
        },
        Err(e) => DaemonResponse::err(format!("failed to read request: {e}")),
    };

    if let Ok(mut out) = serde_json::to_string(&response) {
        out.push('\n');
        let _ = stream.write_all(out.as_bytes());
        let _ = stream.flush();
    }
}

fn dispatch_request(req: DaemonRequest, core_arc: &Arc<Mutex<DaemonCore>>) -> DaemonResponse {
    let Ok(mut core) = core_arc.lock() else {
        return DaemonResponse::err("daemon state lock poisoned");
    };

    match req {
        DaemonRequest::Ping => DaemonResponse::ok_message("pong"),
        DaemonRequest::Status => {
            let snap = core.snapshot();
            DaemonResponse::ok_status(snap, "status")
        }
        DaemonRequest::Play { track, index } => {
            core.consecutive_errors = 0;
            if let Some(t) = track {
                core.queue.insert_and_select(t);
                match core.play_current(core_arc) {
                    Ok(playing) => {
                        core.maybe_trigger_radio_refill(core_arc);
                        let snap = core.snapshot();
                        DaemonResponse::ok_status(snap, format!("playing: {}", playing.title))
                    }
                    Err(e) => DaemonResponse::err(e),
                }
            } else if let Some(idx) = index {
                if let Err(e) = core.queue.select_index(idx) {
                    return DaemonResponse::err(e);
                }
                match core.play_current(core_arc) {
                    Ok(playing) => {
                        core.maybe_trigger_radio_refill(core_arc);
                        let snap = core.snapshot();
                        DaemonResponse::ok_status(snap, format!("playing: {}", playing.title))
                    }
                    Err(e) => DaemonResponse::err(e),
                }
            } else {
                // Resume if paused in mpv, else play current or first track
                if let Some(mpv) = core.mpv.as_mut()
                    && mpv.is_alive()
                    && !mpv.get_idle_active().unwrap_or(true)
                {
                    if let Err(e) = mpv.set_pause(false) {
                        return DaemonResponse::err(e);
                    }
                    let snap = core.snapshot();
                    return DaemonResponse::ok_status(snap, "resumed");
                }
                if core.queue.current_index.is_none() && !core.queue.tracks.is_empty() {
                    let _ = core.queue.select_index(0);
                }
                match core.play_current(core_arc) {
                    Ok(playing) => {
                        let snap = core.snapshot();
                        DaemonResponse::ok_status(snap, format!("playing: {}", playing.title))
                    }
                    Err(e) => DaemonResponse::err(e),
                }
            }
        }
        DaemonRequest::Add { tracks, play_next } => {
            if tracks.is_empty() {
                return DaemonResponse::err("no tracks to add");
            }
            let count = core.queue.add_tracks(tracks, play_next);
            core.save_state();
            let snap = core.snapshot();
            let msg = if play_next {
                format!("inserted {count} track(s) next in queue")
            } else {
                format!("added {count} track(s) to queue")
            };
            DaemonResponse::ok_status(snap, msg)
        }
        DaemonRequest::Pause => {
            let Some(mpv) = core.mpv.as_mut() else {
                return DaemonResponse::err("nothing is playing");
            };
            if let Err(e) = mpv.set_pause(true) {
                return DaemonResponse::err(e);
            }
            let snap = core.snapshot();
            DaemonResponse::ok_status(snap, "paused")
        }
        DaemonRequest::Resume => {
            let Some(mpv) = core.mpv.as_mut() else {
                return DaemonResponse::err("nothing is playing");
            };
            if let Err(e) = mpv.set_pause(false) {
                return DaemonResponse::err(e);
            }
            let snap = core.snapshot();
            DaemonResponse::ok_status(snap, "resumed")
        }
        DaemonRequest::Toggle => {
            if let Some(mpv) = core.mpv.as_mut()
                && mpv.is_alive()
                && !mpv.get_idle_active().unwrap_or(true)
            {
                let paused = mpv.get_pause().unwrap_or(false);
                if let Err(e) = mpv.set_pause(!paused) {
                    return DaemonResponse::err(e);
                }
                let snap = core.snapshot();
                let msg = if !paused { "paused" } else { "resumed" };
                return DaemonResponse::ok_status(snap, msg);
            }
            if core.queue.current_index.is_none() && !core.queue.tracks.is_empty() {
                let _ = core.queue.select_index(0);
            }
            match core.play_current(core_arc) {
                Ok(playing) => {
                    let snap = core.snapshot();
                    DaemonResponse::ok_status(snap, format!("playing: {}", playing.title))
                }
                Err(e) => DaemonResponse::err(e),
            }
        }
        DaemonRequest::Stop => {
            core.loading = false;
            if let Some(mpv) = core.mpv.as_mut() {
                let _ = mpv.stop();
            }
            let snap = core.snapshot();
            DaemonResponse::ok_status(snap, "stopped")
        }
        DaemonRequest::Next => {
            core.consecutive_errors = 0;
            if core.queue.advance_next(false).is_none() {
                return DaemonResponse::err("end of queue reached");
            }
            match core.play_current(core_arc) {
                Ok(playing) => {
                    core.maybe_trigger_radio_refill(core_arc);
                    let snap = core.snapshot();
                    DaemonResponse::ok_status(snap, format!("next: {}", playing.title))
                }
                Err(e) => DaemonResponse::err(e),
            }
        }
        DaemonRequest::Prev => {
            core.consecutive_errors = 0;
            if core.queue.step_prev().is_none() {
                return DaemonResponse::err("queue is empty");
            }
            match core.play_current(core_arc) {
                Ok(playing) => {
                    let snap = core.snapshot();
                    DaemonResponse::ok_status(snap, format!("prev: {}", playing.title))
                }
                Err(e) => DaemonResponse::err(e),
            }
        }
        DaemonRequest::Seek { target, relative } => {
            let Some(mpv) = core.mpv.as_mut() else {
                return DaemonResponse::err("nothing is playing");
            };
            if let Err(e) = mpv.seek(target, relative) {
                return DaemonResponse::err(e);
            }
            let snap = core.snapshot();
            DaemonResponse::ok_status(snap, "seeked")
        }
        DaemonRequest::Volume { value, relative } => {
            if let Some(v) = value {
                let new_vol = if relative {
                    (core.queue.volume as i32 + v).clamp(0, 150) as u32
                } else {
                    v.clamp(0, 150) as u32
                };
                core.queue.volume = new_vol;
                if let Some(mpv) = core.mpv.as_mut() {
                    let _ = mpv.set_volume(new_vol);
                }
                core.save_state();
            }
            let vol = core.queue.volume;
            let snap = core.snapshot();
            DaemonResponse::ok_status(snap, format!("volume: {vol}%"))
        }
        DaemonRequest::Mode { mode } => {
            if let Some(m) = mode {
                core.queue.mode = m;
                core.save_state();
            }
            let m = core.queue.mode;
            let snap = core.snapshot();
            DaemonResponse::ok_status(snap, format!("mode: {m}"))
        }
        DaemonRequest::QueueList => {
            let snap = core.snapshot();
            DaemonResponse {
                ok: true,
                message: Some(format!("{} track(s) in queue", core.queue.tracks.len())),
                error: None,
                status: Some(snap),
                queue: Some(core.queue.tracks.clone()),
                current_index: core.queue.current_index,
            }
        }
        DaemonRequest::QueueRemove { index } => match core.queue.remove_index(index) {
            Ok((removed, was_current)) => {
                if was_current {
                    if core.queue.current_index.is_some() {
                        let _ = core.play_current(core_arc);
                    } else if let Some(mpv) = core.mpv.as_mut() {
                        let _ = mpv.stop();
                    }
                }
                core.save_state();
                let snap = core.snapshot();
                DaemonResponse::ok_status(snap, format!("removed: {}", removed.title))
            }
            Err(e) => DaemonResponse::err(e),
        },
        DaemonRequest::QueueMove { from, to } => match core.queue.move_track(from, to) {
            Ok(()) => {
                core.save_state();
                let snap = core.snapshot();
                DaemonResponse::ok_status(snap, format!("moved track {} to {}", from + 1, to + 1))
            }
            Err(e) => DaemonResponse::err(e),
        },
        DaemonRequest::QueueClear => {
            core.queue.clear();
            core.loading = false;
            if let Some(mpv) = core.mpv.as_mut() {
                let _ = mpv.stop();
            }
            core.save_state();
            let snap = core.snapshot();
            DaemonResponse::ok_status(snap, "queue cleared")
        }
        DaemonRequest::RadioStart {
            seed,
            source,
            mut tracks,
        } => {
            if tracks.is_empty() {
                return DaemonResponse::err("radio found no tracks to play");
            }
            core.queue.shuffle_slice(&mut tracks);
            core.queue.clear();
            core.queue.radio = RadioState {
                enabled: true,
                seed: seed.clone(),
                source: Some(source),
            };
            // In radio mode, keep sequential over our shuffled pool (auto-refill appends more)
            // unless user explicitly switches mode later.
            core.queue.mode = PlayMode::Sequential;
            core.queue.add_tracks(tracks, false);
            let _ = core.queue.select_index(0);
            match core.play_current(core_arc) {
                Ok(playing) => {
                    core.maybe_trigger_radio_refill(core_arc);
                    let snap = core.snapshot();
                    DaemonResponse::ok_status(snap, format!("radio started: {}", playing.title))
                }
                Err(e) => DaemonResponse::err(e),
            }
        }
        DaemonRequest::RadioStop => {
            core.queue.radio.enabled = false;
            core.save_state();
            let snap = core.snapshot();
            DaemonResponse::ok_status(snap, "radio auto-refill disabled")
        }
        DaemonRequest::Shutdown => {
            core.shutdown_flag.store(true, Ordering::SeqCst);
            DaemonResponse::ok_message("daemon shutting down")
        }
    }
}
