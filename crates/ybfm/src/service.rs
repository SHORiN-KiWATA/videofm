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
use ybfm_source::Sources;

use crate::paths::Paths;

const START_TIMEOUT: Duration = Duration::from_secs(5);

/// 附加的 mpv 参数，空格分隔，例如 `--audio-device=…`。
const MPV_ARGS: &str = "YBFM_MPV_ARGS";

/// 在当前进程里运行后台，直到收到停止请求。已经有一个在运行时直接返回。
pub fn run(paths: &Paths) -> io::Result<()> {
    make_runtime_dir(paths)?;
    let lock = File::create(paths.lock())?;
    match lock.try_lock() {
        Ok(()) => {}
        Err(TryLockError::WouldBlock) => return Ok(()),
        Err(TryLockError::Error(e)) => return Err(e),
    }
    let args = std::env::var(MPV_ARGS).unwrap_or_default();
    let args = args.split_whitespace().map(str::to_owned).collect();
    let store = Store::new(&paths.config, &paths.data);
    let (engine, handle) = Engine::new(Arc::new(Sources::default()), store, args)?;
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

/// 连接后台，没有运行就先启动。
pub fn connect(paths: &Paths) -> io::Result<Connection> {
    if let Ok(connection) = Connection::open(&paths.socket()) {
        return Ok(connection);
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

fn make_runtime_dir(paths: &Paths) -> io::Result<()> {
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&paths.runtime)
}
