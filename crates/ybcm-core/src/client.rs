use crate::model::{DaemonRequest, DaemonResponse};
use crate::paths::AppPaths;
use std::env;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

unsafe extern "C" {
    fn setsid() -> i32;
}

pub fn is_daemon_running(paths: &AppPaths) -> bool {
    send_once(paths, &DaemonRequest::Ping).is_ok_and(|r| r.ok)
}

pub fn send_request(
    paths: &AppPaths,
    req: &DaemonRequest,
    auto_start: bool,
) -> Result<DaemonResponse, String> {
    if let Ok(resp) = send_once(paths, req) {
        return Ok(resp);
    }

    if !auto_start {
        return Err("daemon is not running".to_string());
    }

    spawn_daemon(paths)?;
    send_once(paths, req)
}

fn find_ybcm_binary() -> Result<PathBuf, String> {
    let exe = env::current_exe().map_err(|e| format!("failed to locate current exe: {e}"))?;
    if exe.file_name().and_then(|s| s.to_str()) == Some("ybcm") {
        return Ok(exe);
    }
    if let Some(dir) = exe.parent() {
        let sibling = dir.join("ybcm");
        if sibling.exists() {
            return Ok(sibling);
        }
    }
    Ok(PathBuf::from("ybcm"))
}

pub fn spawn_daemon(paths: &AppPaths) -> Result<(), String> {
    paths.ensure_dirs()?;
    let exe = find_ybcm_binary()?;

    let mut cmd = Command::new(exe);
    cmd.arg("__daemon")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());

    unsafe {
        cmd.pre_exec(|| {
            let _ = setsid();
            Ok(())
        });
    }

    cmd.spawn()
        .map_err(|e| format!("failed to spawn ybcm daemon: {e}"))?;

    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline {
        if is_daemon_running(paths) {
            return Ok(());
        }
        thread::sleep(Duration::from_millis(20));
    }

    Err("timed out waiting for ybcm daemon to start".to_string())
}

pub fn send_once(paths: &AppPaths, req: &DaemonRequest) -> Result<DaemonResponse, String> {
    let mut stream = UnixStream::connect(paths.daemon_socket())
        .map_err(|e| format!("cannot connect to daemon: {e}"))?;
    let _ = stream.set_read_timeout(Some(Duration::from_secs(15)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));

    let mut payload = serde_json::to_string(req).map_err(|e| e.to_string())?;
    payload.push('\n');
    stream
        .write_all(payload.as_bytes())
        .map_err(|e| format!("daemon write failed: {e}"))?;
    stream
        .flush()
        .map_err(|e| format!("daemon flush failed: {e}"))?;

    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    let n = reader
        .read_line(&mut line)
        .map_err(|e| format!("daemon read failed: {e}"))?;
    if n == 0 {
        return Err("daemon closed connection without response".to_string());
    }

    serde_json::from_str::<DaemonResponse>(&line)
        .map_err(|e| format!("invalid daemon response: {e}"))
}
