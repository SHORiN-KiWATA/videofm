//! 后台进程：启动、监听连接、停止。

use std::fs::{self, File, TryLockError};
use std::io;
use std::os::unix::fs::DirBuilderExt;
use std::os::unix::process::CommandExt;
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use ybfm_core::protocol::{Request, Response};
use ybfm_daemon::{Engine, Handle, Store};
use ybfm_ipc::Connection;
use ybfm_player::Output;
use ybfm_source::Sources;

use crate::paths::Paths;

const START_TIMEOUT: Duration = Duration::from_secs(5);

/// 设为 `null` 时不出声，供测试使用。
const OUTPUT: &str = "YBFM_OUTPUT";

/// 在当前进程里运行后台，直到收到停止请求。已经有一个在运行时直接返回。
pub fn run(paths: &Paths) -> io::Result<()> {
    make_runtime_dir(paths)?;
    let lock = File::create(paths.lock())?;
    match lock.try_lock() {
        Ok(()) => {}
        Err(TryLockError::WouldBlock) => return Ok(()),
        Err(TryLockError::Error(e)) => return Err(e),
    }
    fs::write(paths.build(), paths.stamp.to_string())?;
    let output = match std::env::var(OUTPUT).as_deref() {
        Ok("null") => Output::Null,
        _ => Output::Default,
    };
    let store = Store::new(&paths.config, &paths.data);
    let (engine, handle) = Engine::new(Arc::new(Sources::default()), store, output)?;
    let listener = ybfm_ipc::listen(&paths.socket())?;
    thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let handle = handle.clone();
            thread::spawn(move || {
                if let Ok(connection) = Connection::new(stream) {
                    let _ = serve(connection, &handle);
                }
            });
        }
    });
    engine.run();
    fs::remove_file(paths.socket())
}

fn serve(mut connection: Connection, handle: &Handle) -> io::Result<()> {
    loop {
        let request = match connection.receive() {
            Ok(Some(request)) => request,
            Ok(None) => return Ok(()),
            Err(e) if e.kind() == io::ErrorKind::InvalidData => {
                connection.send(&Response::Error(format!("无法识别的请求：{e}")))?;
                continue;
            }
            Err(e) => return Err(e),
        };
        if let Request::Watch { spectrum } = request {
            for push in handle.watch(spectrum) {
                connection.send(&push)?;
            }
            return Ok(());
        }
        connection.send(&handle.request(request))?;
    }
}

/// 连接后台，没有运行就先启动，比当前程序旧就先换掉。
pub fn connect(paths: &Paths) -> io::Result<Connection> {
    if let Ok(mut connection) = Connection::open(&paths.socket()) {
        if !outdated(paths) {
            return Ok(connection);
        }
        connection.request(&Request::Shutdown)?;
        wait_for_exit(paths)?;
    }
    make_runtime_dir(paths)?;
    let log = File::create(paths.log())?;
    let mut child = Command::new(std::env::current_exe()?)
        .arg("daemon")
        .current_dir("/")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(log)
        // 关掉终端时不受影响
        .process_group(0)
        .spawn()?;
    let end = Instant::now() + START_TIMEOUT;
    while Instant::now() < end {
        if let Ok(connection) = Connection::open(&paths.socket()) {
            return Ok(connection);
        }
        if child.try_wait()?.is_some_and(|status| !status.success()) {
            break;
        }
        thread::sleep(Duration::from_millis(5));
    }
    let log = fs::read_to_string(paths.log()).unwrap_or_default();
    Err(io::Error::other(format!("后台启动失败：{}", log.trim())))
}

/// 升级后，之前启动的后台仍是旧程序。只换旧的，免得新旧两个前端互相替换。
fn outdated(paths: &Paths) -> bool {
    let running = fs::read_to_string(paths.build())
        .ok()
        .and_then(|text| text.parse::<u128>().ok());
    running.is_none_or(|running| running < paths.stamp)
}

/// 后台退出时才放开锁。
fn wait_for_exit(paths: &Paths) -> io::Result<()> {
    let lock = File::create(paths.lock())?;
    let end = Instant::now() + START_TIMEOUT;
    while Instant::now() < end {
        match lock.try_lock() {
            Ok(()) => return Ok(()),
            Err(TryLockError::WouldBlock) => thread::sleep(Duration::from_millis(5)),
            Err(TryLockError::Error(e)) => return Err(e),
        }
    }
    Err(io::Error::other(
        "旧版后台没有退出，请执行 ybfm quit 后重试",
    ))
}

fn make_runtime_dir(paths: &Paths) -> io::Result<()> {
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&paths.runtime)
}
