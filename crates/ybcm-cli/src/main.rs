mod daemon;
mod guide;
mod mpv;
mod provider;
mod queue;

use serde_json::json;
use std::collections::HashSet;
use std::env;
use std::fs;
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Command, ExitCode, Stdio};
use std::str::FromStr;
use std::time::{SystemTime, UNIX_EPOCH};
use ybcm_core::client;
use ybcm_core::model::{
    DaemonRequest, DaemonResponse, PlayMode, SearchSource, StatusSnapshot, Track, format_seconds,
};
use ybcm_core::paths::AppPaths;

unsafe extern "C" {
    fn setsid() -> i32;
}

const VERSION: &str = env!("CARGO_PKG_VERSION");

const HELP_TEXT: &str = r#"ybcm — Fast CLI music player for AI Agents (YouTube & Bilibili)

USAGE:
  ybcm <command> [options]

COMMANDS:
  guide                         Print built-in AI Agent skill guide (also: --guide)
  ui | gui                      Launch the Vinyl Record-Radio Wayland GUI (ybcm-gui)
  search <query>                Search YouTube and/or Bilibili [--source yt|bili|all] [--limit N]
  play [query|url|bvid]         Play/resume [--source yt|bili] [--index N] [--from-search N]
  add <query|url|bvid>          Add to queue [--source yt|bili] [--next] [--from-search N[,M]]
  pause | resume | toggle       Control playback
  stop                          Stop playback (keeps queue)
  next | prev                   Skip to next or previous track
  seek <sec|+N|-N>              Seek to absolute or relative position
  volume [0-150|+N|-N]          Get or set volume
  status                        Show current playback status
  queue [list|remove|move|clear] Manage candidate playlist
  mode [sequential|loop|single|shuffle] Get or set play mode
  radio [start [query]|stop|status] Start/stop continuous random radio [--source yt|bili|all]
  daemon [status|start|stop|restart] Manage background daemon

GLOBAL OPTIONS:
  --json                        Output structured JSON
  --guide                       Print built-in AI Agent skill guide
  -h, --help                    Show this help message
  -V, --version                 Show version
"#;

fn main() -> ExitCode {
    let raw_args: Vec<String> = env::args().skip(1).collect();

    if raw_args.first().map(String::as_str) == Some("__daemon") {
        return match AppPaths::resolve().and_then(daemon::run_daemon) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("ybcm daemon error: {e}");
                ExitCode::FAILURE
            }
        };
    }

    let mut json_mode = false;
    let mut args = Vec::with_capacity(raw_args.len());
    for a in raw_args {
        if a == "--json" {
            json_mode = true;
        } else {
            args.push(a);
        }
    }

    if args.is_empty() || matches!(args[0].as_str(), "-h" | "--help" | "help") {
        print!("{HELP_TEXT}");
        return ExitCode::SUCCESS;
    }

    if matches!(args[0].as_str(), "-V" | "--version") {
        if json_mode {
            println!("{}", json!({ "ok": true, "version": VERSION }));
        } else {
            println!("ybcm {VERSION}");
        }
        return ExitCode::SUCCESS;
    }

    if matches!(args[0].as_str(), "guide" | "--guide") {
        if json_mode {
            println!(
                "{}",
                json!({
                    "ok": true,
                    "version": VERSION,
                    "guide": guide::AGENT_GUIDE,
                })
            );
        } else {
            print!("{}", guide::AGENT_GUIDE);
        }
        return ExitCode::SUCCESS;
    }

    let paths = match AppPaths::resolve() {
        Ok(p) => p,
        Err(e) => {
            emit_error(&e, json_mode);
            return ExitCode::FAILURE;
        }
    };

    match run_command(&paths, &args, json_mode) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            emit_error(&e, json_mode);
            ExitCode::FAILURE
        }
    }
}

fn run_command(paths: &AppPaths, args: &[String], json_mode: bool) -> Result<(), String> {
    let cmd = args[0].as_str();
    let rest = &args[1..];

    match cmd {
        "ui" | "gui" => cmd_ui(json_mode),
        "search" => cmd_search(paths, rest, json_mode),
        "play" => cmd_play(paths, rest, json_mode),
        "add" => cmd_add(paths, rest, json_mode),
        "pause" => send_and_print(paths, DaemonRequest::Pause, false, json_mode),
        "resume" => send_and_print(paths, DaemonRequest::Resume, false, json_mode),
        "toggle" => send_and_print(paths, DaemonRequest::Toggle, true, json_mode),
        "stop" => send_and_print(paths, DaemonRequest::Stop, false, json_mode),
        "next" => send_and_print(paths, DaemonRequest::Next, false, json_mode),
        "prev" => send_and_print(paths, DaemonRequest::Prev, false, json_mode),
        "seek" => cmd_seek(paths, rest, json_mode),
        "volume" | "vol" => cmd_volume(paths, rest, json_mode),
        "status" => cmd_status(paths, json_mode),
        "queue" | "q" => cmd_queue(paths, rest, json_mode),
        "mode" => cmd_mode(paths, rest, json_mode),
        "radio" => cmd_radio(paths, rest, json_mode),
        "daemon" => cmd_daemon(paths, rest, json_mode),
        _ => Err(format!(
            "unknown command '{cmd}'. Run `ybcm --help` or `ybcm guide`."
        )),
    }
}

fn cmd_ui(json_mode: bool) -> Result<(), String> {
    let gui_bin = env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.join("ybcm-gui")))
        .filter(|p| p.exists())
        .unwrap_or_else(|| PathBuf::from("ybcm-gui"));

    let mut cmd = Command::new(&gui_bin);
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    unsafe {
        cmd.pre_exec(|| {
            let _ = setsid();
            Ok(())
        });
    }
    let child = cmd
        .spawn()
        .map_err(|e| format!("failed to launch ybcm-gui ({:?}): {e}", gui_bin))?;

    if json_mode {
        println!(
            "{}",
            json!({ "ok": true, "message": "ybcm-gui launched", "pid": child.id() })
        );
    } else {
        println!("Launched ybcm-gui (pid {}).", child.id());
    }
    Ok(())
}

fn cmd_search(paths: &AppPaths, args: &[String], json_mode: bool) -> Result<(), String> {
    let mut source = SearchSource::All;
    let mut limit: usize = 8;
    let mut query_parts = Vec::new();
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--source" | "-s" => {
                i += 1;
                let val = args
                    .get(i)
                    .ok_or_else(|| "--source requires a value (yt|bili|all)".to_string())?;
                source = SearchSource::from_str(val)?;
            }
            "--limit" | "-n" => {
                i += 1;
                let val = args
                    .get(i)
                    .ok_or_else(|| "--limit requires a number".to_string())?;
                limit = val
                    .parse::<usize>()
                    .map_err(|_| format!("invalid --limit '{val}'"))?;
            }
            other if other.starts_with('-') => {
                return Err(format!("unknown option '{other}' for search"));
            }
            other => query_parts.push(other.to_string()),
        }
        i += 1;
    }

    let query = query_parts.join(" ");
    if query.trim().is_empty() {
        return Err("usage: ybcm search <query> [--source yt|bili|all] [--limit N]".to_string());
    }

    let tracks = provider::search(&query, source, limit)?;
    save_search_cache(paths, &tracks);

    if json_mode {
        println!(
            "{}",
            json!({
                "ok": true,
                "query": query,
                "source": source.to_string(),
                "results": tracks,
            })
        );
    } else if tracks.is_empty() {
        println!("No results found for \"{query}\".");
    } else {
        for (idx, t) in tracks.iter().enumerate() {
            println!(
                "{:>2}. [{}] {} — {} ({})",
                idx + 1,
                t.source,
                t.title,
                t.artist,
                t.format_duration()
            );
            println!("    {}", t.url);
        }
    }
    Ok(())
}

fn cmd_play(paths: &AppPaths, args: &[String], json_mode: bool) -> Result<(), String> {
    let mut source = SearchSource::All;
    let mut index: Option<usize> = None;
    let mut from_search: Option<usize> = None;
    let mut query_parts = Vec::new();
    let mut i = 0;

    while i < args.len() {
        match args[i].as_str() {
            "--source" | "-s" => {
                i += 1;
                let val = args
                    .get(i)
                    .ok_or_else(|| "--source requires yt|bili|all".to_string())?;
                source = SearchSource::from_str(val)?;
            }
            "--index" | "-i" => {
                i += 1;
                let val = args
                    .get(i)
                    .ok_or_else(|| "--index requires a 1-based number".to_string())?;
                let n = parse_1based_index(val)?;
                index = Some(n);
            }
            "--from-search" | "-f" => {
                i += 1;
                let val = args
                    .get(i)
                    .ok_or_else(|| "--from-search requires a 1-based number".to_string())?;
                from_search = Some(parse_1based_index(val)?);
            }
            other if other.starts_with('-') => {
                return Err(format!("unknown option '{other}' for play"));
            }
            other => query_parts.push(other.to_string()),
        }
        i += 1;
    }

    let track = if let Some(sidx) = from_search {
        let cached = load_search_cache(paths)?;
        let t = cached.get(sidx).cloned().ok_or_else(|| {
            format!(
                "search index {} out of range (last search has {} items)",
                sidx + 1,
                cached.len()
            )
        })?;
        Some(t)
    } else if !query_parts.is_empty() {
        let query = query_parts.join(" ");
        Some(provider::resolve_input(&query, source)?)
    } else {
        None
    };

    send_and_print(paths, DaemonRequest::Play { track, index }, true, json_mode)
}

fn cmd_add(paths: &AppPaths, args: &[String], json_mode: bool) -> Result<(), String> {
    let mut source = SearchSource::All;
    let mut play_next = false;
    let mut from_search_indices: Vec<usize> = Vec::new();
    let mut query_parts = Vec::new();
    let mut i = 0;

    while i < args.len() {
        match args[i].as_str() {
            "--source" | "-s" => {
                i += 1;
                let val = args
                    .get(i)
                    .ok_or_else(|| "--source requires yt|bili|all".to_string())?;
                source = SearchSource::from_str(val)?;
            }
            "--next" => play_next = true,
            "--from-search" | "-f" => {
                i += 1;
                let val = args.get(i).ok_or_else(|| {
                    "--from-search requires index list (e.g. 1 or 1,3)".to_string()
                })?;
                for part in val.split(',') {
                    from_search_indices.push(parse_1based_index(part.trim())?);
                }
            }
            other if other.starts_with('-') => {
                return Err(format!("unknown option '{other}' for add"));
            }
            other => query_parts.push(other.to_string()),
        }
        i += 1;
    }

    let tracks = if !from_search_indices.is_empty() {
        let cached = load_search_cache(paths)?;
        let mut selected = Vec::new();
        for idx in from_search_indices {
            let t = cached.get(idx).cloned().ok_or_else(|| {
                format!(
                    "search index {} out of range (last search has {} items)",
                    idx + 1,
                    cached.len()
                )
            })?;
            selected.push(t);
        }
        selected
    } else if !query_parts.is_empty() {
        let query = query_parts.join(" ");
        vec![provider::resolve_input(&query, source)?]
    } else {
        return Err(
            "usage: ybcm add <query|url|bvid> [--next] | ybcm add --from-search 1,2".to_string(),
        );
    };

    send_and_print(
        paths,
        DaemonRequest::Add { tracks, play_next },
        true,
        json_mode,
    )
}

fn cmd_seek(paths: &AppPaths, args: &[String], json_mode: bool) -> Result<(), String> {
    let raw = args
        .first()
        .ok_or_else(|| "usage: ybcm seek <seconds|+N|-N>".to_string())?;
    let relative = raw.starts_with('+') || raw.starts_with('-');
    let target = raw
        .parse::<f64>()
        .map_err(|_| format!("invalid seek value '{raw}'"))?;
    send_and_print(
        paths,
        DaemonRequest::Seek { target, relative },
        false,
        json_mode,
    )
}

fn cmd_volume(paths: &AppPaths, args: &[String], json_mode: bool) -> Result<(), String> {
    let (value, relative) = match args.first() {
        None => (None, false),
        Some(raw) => {
            let rel = raw.starts_with('+') || raw.starts_with('-');
            let v = raw
                .parse::<i32>()
                .map_err(|_| format!("invalid volume '{raw}'; expected 0-150 or +N/-N"))?;
            (Some(v), rel)
        }
    };
    send_and_print(
        paths,
        DaemonRequest::Volume { value, relative },
        true,
        json_mode,
    )
}

fn cmd_status(paths: &AppPaths, json_mode: bool) -> Result<(), String> {
    if !client::is_daemon_running(paths) {
        if json_mode {
            println!(
                "{}",
                json!({
                    "ok": true,
                    "message": "daemon not running",
                    "status": {
                        "state": "stopped",
                        "daemon_running": false
                    }
                })
            );
        } else {
            println!("State: stopped (daemon not running)");
        }
        return Ok(());
    }
    send_and_print(paths, DaemonRequest::Status, false, json_mode)
}

fn cmd_queue(paths: &AppPaths, args: &[String], json_mode: bool) -> Result<(), String> {
    let sub = args.first().map(String::as_str).unwrap_or("list");
    match sub {
        "list" | "ls" => {
            let resp = client::send_request(paths, &DaemonRequest::QueueList, true)?;
            if !resp.ok {
                return Err(resp
                    .error
                    .unwrap_or_else(|| "queue list failed".to_string()));
            }
            if json_mode {
                println!(
                    "{}",
                    serde_json::to_string(&resp).map_err(|e| e.to_string())?
                );
            } else {
                let tracks = resp.queue.unwrap_or_default();
                let cur = resp.current_index;
                if tracks.is_empty() {
                    println!("Queue is empty.");
                } else {
                    for (idx, t) in tracks.iter().enumerate() {
                        let marker = if cur == Some(idx) { ">" } else { " " };
                        println!(
                            "{marker} {:>2}. [{}] {} — {} ({})",
                            idx + 1,
                            t.source,
                            t.title,
                            t.artist,
                            t.format_duration()
                        );
                    }
                }
            }
            Ok(())
        }
        "remove" | "rm" => {
            let raw = args
                .get(1)
                .ok_or_else(|| "usage: ybcm queue remove <index>".to_string())?;
            let index = parse_1based_index(raw)?;
            send_and_print(paths, DaemonRequest::QueueRemove { index }, true, json_mode)
        }
        "move" | "mv" => {
            let raw_from = args
                .get(1)
                .ok_or_else(|| "usage: ybcm queue move <from> <to>".to_string())?;
            let raw_to = args
                .get(2)
                .ok_or_else(|| "usage: ybcm queue move <from> <to>".to_string())?;
            let from = parse_1based_index(raw_from)?;
            let to = parse_1based_index(raw_to)?;
            send_and_print(
                paths,
                DaemonRequest::QueueMove { from, to },
                true,
                json_mode,
            )
        }
        "clear" => send_and_print(paths, DaemonRequest::QueueClear, true, json_mode),
        other => Err(format!(
            "unknown queue subcommand '{other}'; expected list, remove, move, or clear"
        )),
    }
}

fn cmd_mode(paths: &AppPaths, args: &[String], json_mode: bool) -> Result<(), String> {
    let mode = match args.first() {
        None => None,
        Some(raw) => Some(PlayMode::from_str(raw)?),
    };
    send_and_print(paths, DaemonRequest::Mode { mode }, true, json_mode)
}

fn cmd_radio(paths: &AppPaths, args: &[String], json_mode: bool) -> Result<(), String> {
    if let Some(first) = args.first().map(String::as_str) {
        if first == "stop" || first == "off" {
            return send_and_print(paths, DaemonRequest::RadioStop, false, json_mode);
        }
        if first == "status" {
            return cmd_status(paths, json_mode);
        }
    }

    let mut source = SearchSource::All;
    let mut query_parts = Vec::new();
    let mut i = if args.first().map(String::as_str) == Some("start") {
        1
    } else {
        0
    };

    while i < args.len() {
        match args[i].as_str() {
            "--source" | "-s" => {
                i += 1;
                let val = args
                    .get(i)
                    .ok_or_else(|| "--source requires yt|bili|all".to_string())?;
                source = SearchSource::from_str(val)?;
            }
            other if other.starts_with('-') => {
                return Err(format!("unknown option '{other}' for radio"));
            }
            other => query_parts.push(other.to_string()),
        }
        i += 1;
    }

    let seed = if query_parts.is_empty() {
        None
    } else {
        Some(query_parts.join(" "))
    };

    let rng_val = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(42);

    let (used_seed, tracks) =
        provider::fetch_radio_tracks(seed.as_deref(), source, &HashSet::new(), 10, rng_val)?;

    send_and_print(
        paths,
        DaemonRequest::RadioStart {
            seed: seed.or(Some(used_seed)),
            source,
            tracks,
        },
        true,
        json_mode,
    )
}

fn cmd_daemon(paths: &AppPaths, args: &[String], json_mode: bool) -> Result<(), String> {
    let sub = args.first().map(String::as_str).unwrap_or("status");
    match sub {
        "status" => {
            let running = client::is_daemon_running(paths);
            if json_mode {
                println!("{}", json!({ "ok": true, "running": running }));
            } else if running {
                println!("Daemon is running.");
            } else {
                println!("Daemon is not running.");
            }
            Ok(())
        }
        "start" => {
            if !client::is_daemon_running(paths) {
                client::spawn_daemon(paths)?;
            }
            if json_mode {
                println!("{}", json!({ "ok": true, "message": "daemon running" }));
            } else {
                println!("Daemon is running.");
            }
            Ok(())
        }
        "stop" => {
            if !client::is_daemon_running(paths) {
                if json_mode {
                    println!(
                        "{}",
                        json!({ "ok": true, "message": "daemon already stopped" })
                    );
                } else {
                    println!("Daemon is already stopped.");
                }
                return Ok(());
            }
            send_and_print(paths, DaemonRequest::Shutdown, false, json_mode)
        }
        "restart" => {
            if client::is_daemon_running(paths) {
                let _ = client::send_once(paths, &DaemonRequest::Shutdown);
                for _ in 0..30 {
                    if !client::is_daemon_running(paths) {
                        break;
                    }
                    std::thread::sleep(std::time::Duration::from_millis(50));
                }
            }
            client::spawn_daemon(paths)?;
            if json_mode {
                println!("{}", json!({ "ok": true, "message": "daemon restarted" }));
            } else {
                println!("Daemon restarted.");
            }
            Ok(())
        }
        other => Err(format!(
            "unknown daemon subcommand '{other}'; expected status, start, stop, or restart"
        )),
    }
}

fn send_and_print(
    paths: &AppPaths,
    req: DaemonRequest,
    auto_start: bool,
    json_mode: bool,
) -> Result<(), String> {
    let resp = client::send_request(paths, &req, auto_start)?;
    if !resp.ok {
        return Err(resp
            .error
            .unwrap_or_else(|| "daemon command failed".to_string()));
    }
    if json_mode {
        println!(
            "{}",
            serde_json::to_string(&resp).map_err(|e| e.to_string())?
        );
    } else {
        print_human_response(&resp);
    }
    Ok(())
}

fn print_human_response(resp: &DaemonResponse) {
    if let Some(ref msg) = resp.message
        && msg != "status"
    {
        println!("{msg}");
    }
    if let Some(ref st) = resp.status {
        print_status_summary(st);
    }
}

fn print_status_summary(st: &StatusSnapshot) {
    let radio_str = if st.radio.enabled {
        match &st.radio.seed {
            Some(s) => format!("on ({s})"),
            None => "on".to_string(),
        }
    } else {
        "off".to_string()
    };

    if let Some(ref t) = st.current_track {
        let pos = st
            .position_sec
            .map(|p| format_seconds(p.max(0.0) as u64))
            .unwrap_or_else(|| "00:00".to_string());
        let dur = st
            .duration_sec
            .map(|d| format_seconds(d.max(0.0) as u64))
            .unwrap_or_else(|| t.format_duration());
        let idx_str = st
            .current_index
            .map(|i| format!("{}/{}", i + 1, st.queue_len))
            .unwrap_or_else(|| format!("-/{}", st.queue_len));
        let qual = st
            .stream_quality
            .as_deref()
            .or(t.audio_quality.as_deref())
            .unwrap_or("");
        if qual.is_empty() {
            println!(
                "[{}] ({idx_str}) [{}] {} — {} ({pos}/{dur})",
                st.state, t.source, t.title, t.artist
            );
        } else {
            println!(
                "[{}] ({idx_str}) [{} · {qual}] {} — {} ({pos}/{dur})",
                st.state, t.source, t.title, t.artist
            );
        }
    } else {
        println!("[{}] No active track (queue: {})", st.state, st.queue_len);
    }
    println!(
        "Volume: {}% | Mode: {} | Radio: {}",
        st.volume, st.mode, radio_str
    );
}

fn parse_1based_index(s: &str) -> Result<usize, String> {
    let n = s
        .parse::<usize>()
        .map_err(|_| format!("invalid index '{s}'; expected a positive integer"))?;
    if n == 0 {
        return Err("index must be >= 1 (1-based)".to_string());
    }
    Ok(n - 1)
}

fn save_search_cache(paths: &AppPaths, tracks: &[Track]) {
    if paths.ensure_dirs().is_ok()
        && let Ok(json) = serde_json::to_string_pretty(tracks)
    {
        let tmp = paths.search_cache_file().with_extension("json.tmp");
        if fs::write(&tmp, json).is_ok() {
            let _ = fs::rename(&tmp, paths.search_cache_file());
        }
    }
}

fn load_search_cache(paths: &AppPaths) -> Result<Vec<Track>, String> {
    let content = fs::read_to_string(paths.search_cache_file()).map_err(|_| {
        "no cached search results found; run `ybcm search <query>` first".to_string()
    })?;
    serde_json::from_str(&content).map_err(|e| format!("corrupted search cache: {e}"))
}

fn emit_error(msg: &str, json_mode: bool) {
    if json_mode {
        println!("{}", json!({ "ok": false, "error": msg }));
    } else {
        eprintln!("Error: {msg}");
    }
}
