//! 前端和后台的本机通信：每行一个 JSON。

mod transport;

use std::io::{self, BufRead, BufReader, Write};
use std::path::Path;
use std::time::Duration;

use serde::{Serialize, de::DeserializeOwned};
use ybfm_core::protocol::{Push, Request, Response};

pub use transport::{Listener, listen};

/// 取简介可能要等网络，所以给得宽一些。
const TIMEOUT: Duration = Duration::from_secs(40);

pub struct Connection {
    reader: BufReader<transport::Stream>,
    writer: transport::Stream,
}

impl Connection {
    pub fn open(path: &Path) -> io::Result<Self> {
        Self::new(transport::connect(path)?)
    }

    pub fn new(stream: transport::Stream) -> io::Result<Self> {
        Ok(Self {
            reader: BufReader::new(stream.try_clone()?),
            writer: stream,
        })
    }

    pub fn send<T: Serialize>(&mut self, value: &T) -> io::Result<()> {
        let mut line = serde_json::to_vec(value)?;
        line.push(b'\n');
        self.writer.write_all(&line)
    }

    /// 对方关闭连接时返回 `None`。
    pub fn receive<T: DeserializeOwned>(&mut self) -> io::Result<Option<T>> {
        let mut line = String::new();
        if self.reader.read_line(&mut line)? == 0 {
            return Ok(None);
        }
        Ok(Some(serde_json::from_str(&line)?))
    }

    pub fn request(&mut self, request: &Request) -> io::Result<Response> {
        self.writer.set_read_timeout(Some(TIMEOUT))?;
        self.send(request)?;
        self.receive()?
            .ok_or_else(|| io::ErrorKind::UnexpectedEof.into())
    }

    /// 改为持续接收状态。
    pub fn watch(mut self, spectrum: bool) -> io::Result<impl Iterator<Item = Push>> {
        self.send(&Request::Watch { spectrum })?;
        self.writer.set_read_timeout(None)?;
        Ok(std::iter::from_fn(move || self.receive().ok().flatten()))
    }
}
