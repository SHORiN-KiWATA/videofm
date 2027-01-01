//! 本机连接。平台差异只在这个文件里。

use std::io;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::Path;

pub type Stream = UnixStream;
pub type Listener = UnixListener;

pub fn connect(path: &Path) -> io::Result<Stream> {
    UnixStream::connect(path)
}

/// 调用者要先确认没有别的后台在用这个地址。
pub fn listen(path: &Path) -> io::Result<Listener> {
    match std::fs::remove_file(path) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
        _ => {}
    }
    UnixListener::bind(path)
}
