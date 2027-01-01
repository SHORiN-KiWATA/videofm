//! 调用系统功能。平台差异放在这里。

use std::process::{Command, Stdio};
use std::thread;

/// 用默认浏览器打开网址。
pub fn open_url(url: &str) -> std::io::Result<()> {
    let mut child = Command::new("xdg-open")
        .arg(url)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    thread::spawn(move || child.wait());
    Ok(())
}
