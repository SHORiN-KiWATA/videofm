use serde_json::{Value, json};
use std::env;
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;
use std::time::{Duration, Instant};

pub struct MpvProcess {
    child: Child,
    socket_path: PathBuf,
    req_id: AtomicU64,
    stream: Option<UnixStream>,
}

impl MpvProcess {
    pub fn spawn(
        socket_path: &Path,
        cookies_from_browser: Option<&str>,
        initial_volume: u32,
    ) -> Result<Self, String> {
        let _ = fs::remove_file(socket_path);

        let mut cmd = Command::new("mpv");
        cmd.args([
            "--no-video",
            "--idle=yes",
            "--force-window=no",
            "--no-terminal",
            "--ytdl=yes",
            "--ytdl-format=bestaudio[acodec=opus]/bestaudio/best",
            "--cache=yes",
            "--cache-on-disk=no",
            "--demuxer-max-bytes=32MiB",
            "--demuxer-max-back-bytes=8MiB",
            "--audio-pitch-correction=yes",
            "--replaygain=no",
            &format!("--volume={}", initial_volume.clamp(0, 150)),
            &format!("--input-ipc-server={}", socket_path.display()),
        ]);

        if let Some(browser) = cookies_from_browser
            && !browser.trim().is_empty()
        {
            cmd.arg(format!(
                "--ytdl-raw-options=cookies-from-browser={}",
                browser.trim()
            ));
        }

        if let Ok(ao) = env::var("YBCM_MPV_AO")
            && !ao.trim().is_empty()
        {
            cmd.arg(format!("--ao={}", ao.trim()));
        }

        cmd.stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());

        let child = cmd
            .spawn()
            .map_err(|e| format!("failed to spawn mpv (is mpv installed?): {e}"))?;

        let deadline = Instant::now() + Duration::from_secs(5);
        let mut connected = None;
        while Instant::now() < deadline {
            if let Ok(s) = UnixStream::connect(socket_path) {
                let _ = s.set_read_timeout(Some(Duration::from_secs(3)));
                let _ = s.set_write_timeout(Some(Duration::from_secs(3)));
                connected = Some(s);
                break;
            }
            thread::sleep(Duration::from_millis(25));
        }

        let stream = connected.ok_or_else(|| "timed out waiting for mpv IPC socket".to_string())?;

        Ok(Self {
            child,
            socket_path: socket_path.to_path_buf(),
            req_id: AtomicU64::new(1),
            stream: Some(stream),
        })
    }

    pub fn pid(&self) -> u32 {
        self.child.id()
    }

    pub fn is_alive(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(None))
    }

    pub fn socket_path(&self) -> &Path {
        &self.socket_path
    }

    fn send_command(&mut self, args: Value) -> Result<Value, String> {
        let id = self.req_id.fetch_add(1, Ordering::Relaxed);
        let payload = json!({
            "command": args,
            "request_id": id,
        });
        let mut line = serde_json::to_string(&payload).map_err(|e| e.to_string())?;
        line.push('\n');

        let stream = self
            .stream
            .as_mut()
            .ok_or_else(|| "mpv IPC not connected".to_string())?;

        stream
            .write_all(line.as_bytes())
            .map_err(|e| format!("mpv IPC write failed: {e}"))?;

        let mut reader = BufReader::new(stream.try_clone().map_err(|e| e.to_string())?);
        let mut buf = String::new();
        loop {
            buf.clear();
            let n = reader
                .read_line(&mut buf)
                .map_err(|e| format!("mpv IPC read failed: {e}"))?;
            if n == 0 {
                return Err("mpv IPC connection closed".to_string());
            }
            if let Ok(v) = serde_json::from_str::<Value>(&buf)
                && v.get("request_id").and_then(Value::as_u64) == Some(id)
            {
                let err = v.get("error").and_then(Value::as_str).unwrap_or("unknown");
                if err == "success" {
                    return Ok(v.get("data").cloned().unwrap_or(Value::Null));
                } else {
                    return Err(format!("mpv error: {err}"));
                }
            }
        }
    }

    pub fn load_url(&mut self, url: &str, headers: &[String]) -> Result<(), String> {
        let _ = self.set_pause(false);
        let mut referrer = "";
        let mut user_agent = "";
        let mut extra_headers: Vec<&str> = Vec::new();
        for h in headers {
            if let Some(v) = h
                .strip_prefix("Referer:")
                .or_else(|| h.strip_prefix("referer:"))
            {
                referrer = v.trim();
            } else if let Some(v) = h
                .strip_prefix("User-Agent:")
                .or_else(|| h.strip_prefix("user-agent:"))
            {
                user_agent = v.trim();
            } else {
                extra_headers.push(h.as_str());
            }
        }
        let _ = self.send_command(json!(["set_property", "referrer", referrer]));
        if !user_agent.is_empty() {
            let _ = self.send_command(json!(["set_property", "user-agent", user_agent]));
        }
        if !extra_headers.is_empty() {
            let _ = self.send_command(json!(["set_property", "http-header-fields", extra_headers]));
        }
        self.send_command(json!(["loadfile", url, "replace"]))?;
        Ok(())
    }

    pub fn set_pause(&mut self, paused: bool) -> Result<(), String> {
        self.send_command(json!(["set_property", "pause", paused]))?;
        Ok(())
    }

    pub fn get_pause(&mut self) -> Result<bool, String> {
        let v = self.send_command(json!(["get_property", "pause"]))?;
        Ok(v.as_bool().unwrap_or(false))
    }

    pub fn get_idle_active(&mut self) -> Result<bool, String> {
        let v = self.send_command(json!(["get_property", "idle-active"]))?;
        Ok(v.as_bool().unwrap_or(true))
    }

    pub fn get_time_pos(&mut self) -> Option<f64> {
        self.send_command(json!(["get_property", "time-pos"]))
            .ok()
            .and_then(|v| v.as_f64())
    }

    pub fn get_duration(&mut self) -> Option<f64> {
        self.send_command(json!(["get_property", "duration"]))
            .ok()
            .and_then(|v| v.as_f64())
    }

    pub fn set_volume(&mut self, vol: u32) -> Result<(), String> {
        self.send_command(json!(["set_property", "volume", vol.clamp(0, 150)]))?;
        Ok(())
    }

    pub fn seek(&mut self, target: f64, relative: bool) -> Result<(), String> {
        let mode = if relative { "relative" } else { "absolute" };
        self.send_command(json!(["seek", target, mode]))?;
        Ok(())
    }

    pub fn stop(&mut self) -> Result<(), String> {
        self.send_command(json!(["stop"]))?;
        Ok(())
    }

    pub fn shutdown(&mut self) {
        let _ = self.send_command(json!(["quit"]));
        self.stream = None;
        let deadline = Instant::now() + Duration::from_millis(800);
        while Instant::now() < deadline {
            if let Ok(Some(_)) = self.child.try_wait() {
                break;
            }
            thread::sleep(Duration::from_millis(25));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = fs::remove_file(&self.socket_path);
    }
}

impl Drop for MpvProcess {
    fn drop(&mut self) {
        self.shutdown();
    }
}
