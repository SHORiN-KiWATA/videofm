//! 把视频保存成文件。

use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use ureq::Agent;

use crate::Error;

/// 汇报进度，0 到 1；返回 `false` 表示取消。
pub type Progress<'a> = &'a dyn Fn(f32) -> bool;

/// 没下载完时用的文件名，和目标在同一个目录，完成后再改名。
pub(crate) fn partial(path: &Path) -> PathBuf {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    path.with_file_name(format!(".{name}.part.mp4"))
}

/// 每次取这么多，断开时只需要重取这一段。
pub(crate) const CHUNK: u64 = 4 * 1024 * 1024;
const RETRIES: u32 = 8;
/// 取一段最多等多久，超过就换线路。都慢时逐轮加倍。
const PATIENCE: Duration = Duration::from_secs(10);
const MAX_PATIENCE: Duration = Duration::from_secs(30);
/// 太短的一段测不准速度。
const MEASURABLE: u64 = 1024 * 1024;
/// 每秒不到这么多就算慢，去试试别的线路。
const SLOW: f64 = 8.0 * 1024.0 * 1024.0;

/// 画面或声音，有几个内容相同的地址。
pub(crate) struct Part {
    lines: Vec<Line>,
}

/// 一条线路。快慢可能差十倍，所以边下载边测速。
struct Line {
    url: String,
    /// 每秒多少字节，以位的形式存放。还没用过时当作 [`SLOW`]。
    speed: AtomicU64,
}

impl Line {
    fn speed(&self) -> f64 {
        f64::from_bits(self.speed.load(Ordering::Relaxed))
    }

    fn set_speed(&self, speed: f64) {
        self.speed.store(speed.to_bits(), Ordering::Relaxed);
    }
}

impl Part {
    pub fn new(urls: impl IntoIterator<Item = String>) -> Self {
        let line = |url| Line {
            url,
            speed: AtomicU64::new(SLOW.to_bits()),
        };
        Self {
            lines: urls.into_iter().map(line).collect(),
        }
    }

    /// 目前最快的。都慢的时候先试没用过的。
    fn pick(&self) -> Option<&Line> {
        // 一样快时取前面的
        (self.lines.iter().rev()).max_by(|a, b| a.speed().total_cmp(&b.speed()))
    }
}

/// 分别下载画面和声音，再用 ffmpeg 合并，不重新编码。
pub(crate) fn merge(
    parts: &[Part],
    headers: &[(String, String)],
    path: &Path,
    progress: Progress<'_>,
) -> Result<(), Error> {
    let target = partial(path);
    let files: Vec<PathBuf> = (0..parts.len())
        .map(|i| target.with_extension(format!("{i}")))
        .collect();
    let result = fetch_all(parts, &files, headers, progress).and_then(|()| {
        let mut command = Command::new("ffmpeg");
        command.args(["-y", "-nostdin", "-v", "error"]);
        for file in &files {
            command.arg("-i").arg(file);
        }
        command.args(["-map", "0:v:0"]);
        if files.len() > 1 {
            command.args(["-map", "1:a:0"]);
        }
        // 无损声音也能放进 MP4
        command.args(["-c", "copy", "-strict", "-2"]);
        command.args(["-movflags", "+faststart", "-f", "mp4"]);
        command.arg(&target);
        run(command, "ffmpeg", &target, path, |_| None)
    });
    for file in files {
        let _ = fs::remove_file(file);
    }
    result
}

fn fetch_all(
    parts: &[Part],
    files: &[PathBuf],
    headers: &[(String, String)],
    progress: Progress<'_>,
) -> Result<(), Error> {
    let agent: Agent = Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(30)))
        .timeout_connect(Some(Duration::from_secs(10)))
        .build()
        .into();
    // 先各取开头一段，知道总共有多大
    let mut heads = Vec::new();
    for part in parts {
        heads.push(fetch(
            &agent,
            part,
            headers,
            0,
            (CHUNK, PATIENCE),
            progress,
            0.0,
        )?);
    }
    let total: u64 = heads.iter().map(|(_, size)| size).sum();
    let mut done = 0;
    for ((part, file), (head, size)) in parts.iter().zip(files).zip(heads) {
        let failed = |e: std::io::Error| Error(format!("无法保存文件：{e}"));
        let mut output = fs::File::create(file).map_err(failed)?;
        let (mut data, mut at) = (head, 0);
        loop {
            output.write_all(&data).map_err(failed)?;
            at += data.len() as u64;
            done += data.len() as u64;
            let ratio = (done as f32 / total.max(1) as f32).min(0.99);
            if !progress(ratio) {
                return Err(cancelled());
            }
            if at >= size {
                break;
            }
            data = fetch(
                &agent,
                part,
                headers,
                at,
                (CHUNK, PATIENCE),
                progress,
                ratio,
            )?
            .0;
        }
    }
    Ok(())
}

/// 取从 `at` 开始的最多 `length` 字节，返回内容和整个文件的大小。
pub(crate) fn fetch(
    agent: &Agent,
    part: &Part,
    headers: &[(String, String)],
    at: u64,
    (length, patience): (u64, Duration),
    progress: Progress<'_>,
    ratio: f32,
) -> Result<(Vec<u8>, u64), Error> {
    let mut reason = String::from("没有可用的地址");
    for attempt in 0..RETRIES {
        // 先马上换线路，都试过了再等
        let round = attempt / (part.lines.len() as u32).max(1);
        if round > 0 {
            thread::sleep(Duration::from_millis(u64::from(round) * 300));
        }
        if !progress(ratio) {
            return Err(cancelled());
        }
        let Some(line) = part.pick() else {
            break;
        };
        let limit = (patience * 2u32.pow(round)).min(MAX_PATIENCE);
        let begin = Instant::now();
        match fetch_once(agent, &line.url, headers, at, (length, limit)) {
            Ok(result) => {
                let speed = result.0.len() as f64 / begin.elapsed().as_secs_f64().max(0.001);
                if result.0.len() as u64 >= MEASURABLE {
                    line.set_speed(speed);
                }
                return Ok(result);
            }
            Err(e) => {
                // 出错的排到后面，都出错时轮流重试
                line.set_speed(line.speed() / 16.0);
                reason = e;
            }
        }
    }
    Err(Error(format!("下载失败：{reason}")))
}

fn fetch_once(
    agent: &Agent,
    url: &str,
    headers: &[(String, String)],
    at: u64,
    (length, timeout): (u64, Duration),
) -> Result<(Vec<u8>, u64), String> {
    let range = format!("bytes={at}-{}", at + length - 1);
    let request = agent.get(url).config().timeout_global(Some(timeout));
    let mut request = request.build().header("Range", range);
    for (name, value) in headers {
        request = request.header(name, value);
    }
    let mut response = request.call().map_err(|e| e.to_string())?;
    let size = (response.headers().get("content-range"))
        .and_then(|v| v.to_str().ok()?.rsplit('/').next()?.parse::<u64>().ok())
        .ok_or("服务器不支持分段下载")?;
    let body = response.body_mut().with_config().limit(length + 1);
    let data = body.read_to_vec().map_err(|e| e.to_string())?;
    if data.len() as u64 != length.min(size.saturating_sub(at)) {
        return Err("连接中断".into());
    }
    Ok((data, size))
}

pub(crate) fn cancelled() -> Error {
    Error("已取消".into())
}

/// 运行到结束。`read` 从一行输出里认出进度，返回 `Some(false)` 时取消。
pub(crate) fn run(
    mut command: Command,
    program: &str,
    part: &Path,
    path: &Path,
    mut read: impl FnMut(&str) -> Option<bool>,
) -> Result<(), Error> {
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| match e.kind() {
            std::io::ErrorKind::NotFound => Error(format!("未找到 {program}，请先安装")),
            _ => Error(format!("无法运行 {program}：{e}")),
        })?;
    let mut errors = child.stderr.take().expect("已设为管道");
    let log = thread::spawn(move || {
        let mut log = Vec::new();
        let _ = errors.read_to_end(&mut log);
        String::from_utf8_lossy(&log).into_owned()
    });
    let mut stopped = false;
    let output = child.stdout.take().expect("已设为管道");
    for line in BufReader::new(output).lines().map_while(Result::ok) {
        if read(&line) == Some(false) {
            stopped = true;
            let _ = child.kill();
            break;
        }
    }
    let ok = child.wait().is_ok_and(|s| s.success());
    let log = log.join().unwrap_or_default();
    let result = if stopped {
        Err(cancelled())
    } else if ok {
        fs::rename(part, path).map_err(|e| Error(format!("无法保存文件：{e}")))
    } else {
        let line = log.lines().rfind(|l| !l.trim().is_empty());
        let reason = line.unwrap_or("未知错误").trim_start_matches("ERROR: ");
        Err(Error(format!("下载失败：{reason}")))
    };
    if result.is_err() {
        clean(part);
    }
    result
}

/// 删掉没下载完的文件。yt-dlp 会在旁边留下好几个，开头都一样。
fn clean(part: &Path) {
    let prefix = part.with_extension("");
    let prefix = prefix.file_name().unwrap_or_default().to_string_lossy();
    let Some(files) = part.parent().and_then(|dir| fs::read_dir(dir).ok()) else {
        return;
    };
    for file in files.flatten() {
        if file.file_name().to_string_lossy().starts_with(&*prefix) {
            let _ = fs::remove_file(file.path());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;
    use std::sync::atomic::{AtomicU32, Ordering};

    /// 每三次请求断开一次，下载的内容也要完整。
    #[test]
    fn survives_dropped_connections() {
        let data: Vec<u8> = (0..CHUNK * 3 + 777).map(|i| (i * 7 % 251) as u8).collect();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/a", listener.local_addr().unwrap());
        let (served, count) = (data.clone(), AtomicU32::new(0));
        thread::spawn(move || {
            for mut stream in listener.incoming().flatten() {
                let mut from = 0;
                for line in BufReader::new(stream.try_clone().unwrap()).lines() {
                    let line = line.unwrap().to_lowercase();
                    if let Some(range) = line.strip_prefix("range: bytes=") {
                        from = range.split('-').next().unwrap().parse().unwrap();
                    }
                    if line.is_empty() {
                        break;
                    }
                }
                let body = &served[from..served.len().min(from + CHUNK as usize)];
                let head = format!(
                    "HTTP/1.1 206 OK\r\nContent-Length: {}\r\n\
                     Content-Range: bytes {from}-{}/{}\r\nConnection: close\r\n\r\n",
                    body.len(),
                    from + body.len() - 1,
                    served.len()
                );
                let _ = stream.write_all(head.as_bytes());
                let half = count.fetch_add(1, Ordering::Relaxed) % 3 == 1;
                let end = if half { body.len() / 2 } else { body.len() };
                let _ = stream.write_all(&body[..end]);
            }
        });
        let file = std::env::temp_dir().join(format!("videofm-dl-{}", std::process::id()));
        let parts = [Part::new(["http://127.0.0.1:1/a".to_owned(), url])];
        fetch_all(&parts, std::slice::from_ref(&file), &[], &|_| true).unwrap();
        assert!(fs::read(&file).unwrap() == data);
        let stopped = fetch_all(&parts, std::slice::from_ref(&file), &[], &|_| false);
        assert_eq!(stopped.unwrap_err().0, "已取消");
        fs::remove_file(file).unwrap();
    }
}
