//! 后台进程：启动、监听连接、停止。

use std::fs::{self, File, TryLockError};
use std::io;
use std::os::unix::fs::DirBuilderExt;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use videofm_core::protocol::{Request, Response};
use videofm_daemon::{Engine, Handle, Store};
use videofm_ipc::Connection;
use videofm_player::Output;
use videofm_source::Sources;

use crate::paths::Paths;

/// 退出时最多等窗口这么久，让它们收到通知。
const FAREWELL: Duration = Duration::from_secs(1);
const START_TIMEOUT: Duration = Duration::from_secs(5);

/// 设为 `null` 时不出声，供测试使用。
const OUTPUT: &str = "VIDEOFM_OUTPUT";

/// 在当前进程里运行后台，直到收到停止请求。已经有一个在运行时直接返回。
pub fn run(paths: &Paths) -> io::Result<()> {
    migrate(paths)?;
    make_runtime_dir(paths)?;
    let lock = File::create(paths.lock())?;
    let end = Instant::now() + START_TIMEOUT;
    loop {
        match lock.try_lock() {
            Ok(()) => break,
            // 占着锁却连不上，是正在退出，等它让出来
            Err(TryLockError::WouldBlock) => {
                if Connection::open(&paths.socket()).is_ok() || Instant::now() >= end {
                    return Ok(());
                }
                thread::sleep(Duration::from_millis(5));
            }
            Err(TryLockError::Error(e)) => return Err(e),
        }
    }
    fs::write(paths.build(), paths.stamp.to_string())?;
    let output = match std::env::var(OUTPUT).as_deref() {
        Ok("null") => Output::Null,
        _ => Output::Default,
    };
    let store = Store::new(&paths.config, &paths.data);
    let (engine, handle) = Engine::new(Arc::new(Sources::default()), store, output)?;
    let listener = videofm_ipc::listen(&paths.socket())?;
    #[cfg(target_os = "linux")]
    {
        crate::tray::show(handle.clone(), paths.exe.clone());
        crate::mpris::show(handle.clone(), paths.exe.clone(), paths.runtime.clone());
    }
    let watching = Arc::new(AtomicUsize::new(0));
    let count = watching.clone();
    thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let (handle, count) = (handle.clone(), count.clone());
            thread::spawn(move || {
                if let Ok(connection) = Connection::new(stream) {
                    let _ = serve(connection, &handle, &count);
                }
            });
        }
    });
    engine.run();
    let end = Instant::now() + FAREWELL;
    while watching.load(Ordering::Acquire) > 0 && Instant::now() < end {
        thread::sleep(Duration::from_millis(5));
    }
    fs::remove_file(paths.socket())
}

fn serve(mut connection: Connection, handle: &Handle, watching: &AtomicUsize) -> io::Result<()> {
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
            watching.fetch_add(1, Ordering::AcqRel);
            let mut pushes = handle.watch(spectrum).into_iter();
            let result = pushes.try_for_each(|push| connection.send(&push));
            watching.fetch_sub(1, Ordering::AcqRel);
            return result;
        }
        connection.send(&handle.request(request))?;
    }
}

/// 打开窗口，已经开着就叫到前面。`token` 是桌面给的激活凭据。
#[cfg(target_os = "linux")]
pub fn open_window(exe: &Path, token: Option<String>) {
    let mut command = Command::new(exe);
    command
        .arg("gui")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .env_remove("DESKTOP_STARTUP_ID")
        .env_remove("XDG_ACTIVATION_TOKEN")
        .process_group(0);
    if let Some(token) = token {
        command.env("XDG_ACTIVATION_TOKEN", token);
    }
    match command.spawn() {
        Ok(mut window) => {
            thread::spawn(move || window.wait());
        }
        Err(e) => eprintln!("无法打开窗口：{e}"),
    }
}

/// 连接后台，没有运行就先启动，比当前程序旧就先换掉。
pub fn connect(paths: &Paths) -> io::Result<Connection> {
    migrate(paths)?;
    if let Ok(connection) = Connection::open(&paths.socket()) {
        if !outdated(paths) {
            return Ok(connection);
        }
        connection.shut_down()?;
        wait_for_exit(&paths.lock())?;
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

/// 退出后台和窗口。等后台真正退出才返回，免得紧接着的命令连到它。
pub fn quit(paths: &Paths) -> io::Result<()> {
    migrate(paths)?;
    if let Ok(connection) = Connection::open(&paths.socket()) {
        connection.quit()?;
        wait_for_exit(&paths.lock())?;
    }
    Ok(())
}

/// 软件原名 ybfm。把那时的设置、收藏、历史和登录搬过来，新目录已经存在时不动。
pub fn migrate(paths: &Paths) -> io::Result<()> {
    let [config, data, runtime] = &paths.old;
    let moves = [(config, &paths.config), (data, &paths.data)];
    let moves = moves.map(|(old, new)| (old, new, old.exists() && !new.exists()));
    if moves.iter().all(|(.., needed)| !needed) {
        return Ok(());
    }
    // 旧后台退出时还会存一次，等它写完再搬
    if let Ok(connection) = Connection::open(&runtime.join("daemon.sock")) {
        connection.shut_down()?;
        wait_for_exit(&runtime.join("daemon.lock"))?;
    }
    for (old, new, needed) in moves {
        if needed {
            match fs::rename(old, new) {
                // 同时启动的另一个进程已经搬完
                Err(e) if !new.exists() => return Err(e),
                _ => {}
            }
        }
    }
    Ok(())
}

/// 升级后，之前启动的后台仍是旧程序。只换旧的，免得新旧两个前端互相替换。
fn outdated(paths: &Paths) -> bool {
    let running = fs::read_to_string(paths.build())
        .ok()
        .and_then(|text| text.parse::<u128>().ok());
    running.is_none_or(|running| running < paths.stamp)
}

/// 后台退出时才放开锁。
fn wait_for_exit(lock: &Path) -> io::Result<()> {
    let lock = File::create(lock)?;
    let end = Instant::now() + START_TIMEOUT;
    while Instant::now() < end {
        match lock.try_lock() {
            Ok(()) => return Ok(()),
            Err(TryLockError::WouldBlock) => thread::sleep(Duration::from_millis(5)),
            Err(TryLockError::Error(e)) => return Err(e),
        }
    }
    Err(io::Error::other(
        "旧版后台没有退出，请执行 videofm quit 后重试",
    ))
}

fn make_runtime_dir(paths: &Paths) -> io::Result<()> {
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&paths.runtime)
}
