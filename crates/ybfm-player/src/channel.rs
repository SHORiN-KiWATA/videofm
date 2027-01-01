//! 启动 mpv 并接上控制通道。平台差异只在这个文件里。

use std::io;
use std::os::fd::OwnedFd;
use std::os::unix::net::UnixStream;
use std::process::{Child, Command, Stdio};

pub type Stream = UnixStream;

/// 控制通道接在 mpv 的标准输入上。通道一断 mpv 就自己退出，所以本进程崩溃也不会留下它。
pub fn spawn(command: &mut Command) -> io::Result<(Child, Stream)> {
    let (ours, theirs) = UnixStream::pair()?;
    let child = command
        .arg("--input-ipc-client=fd://0")
        .stdin(Stdio::from(OwnedFd::from(theirs)))
        .spawn()?;
    Ok((child, ours))
}
