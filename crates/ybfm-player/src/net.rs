//! 取数据：网络地址按范围下载，本地路径直接读文件。

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::ops::Range;
use std::thread;
use std::time::Duration;

use ureq::Agent;

const TIMEOUT: Duration = Duration::from_secs(15);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
/// 断网后依次等这么久再试。
const RETRIES: [Duration; 4] = [
    Duration::from_millis(300),
    Duration::from_secs(1),
    Duration::from_secs(3),
    Duration::from_secs(6),
];
/// 单次下载的上限，防止异常数据占满内存。
const MAX_SIZE: u64 = 64 << 20;

#[derive(Clone)]
pub struct Client {
    agent: Agent,
    headers: Vec<(String, String)>,
}

enum Failure {
    /// 再试也没有用，例如地址过期。
    Final(String),
    Temporary(String),
}

impl Client {
    pub fn new(headers: &[(String, String)]) -> Self {
        let config = Agent::config_builder()
            .timeout_global(Some(TIMEOUT))
            .timeout_connect(Some(CONNECT_TIMEOUT))
            .build();
        Self {
            agent: config.into(),
            headers: headers.to_vec(),
        }
    }

    /// 取 `url` 的全部或一部分，`alive` 返回假时放弃。
    pub fn get(
        &self,
        url: &str,
        range: Option<Range<u64>>,
        alive: impl Fn() -> bool,
    ) -> Result<Vec<u8>, String> {
        let mut waits = RETRIES.iter();
        loop {
            match self.attempt(url, range.clone()) {
                Ok(data) => return Ok(data),
                Err(Failure::Final(e)) => return Err(e),
                Err(Failure::Temporary(e)) => match waits.next() {
                    Some(wait) if alive() => thread::sleep(*wait),
                    _ => return Err(e),
                },
            }
        }
    }

    fn attempt(&self, url: &str, range: Option<Range<u64>>) -> Result<Vec<u8>, Failure> {
        if !url.starts_with("http") {
            return read_file(url, range).map_err(|e| Failure::Final(format!("读取失败：{e}")));
        }
        let mut request = self.agent.get(url);
        for (name, value) in &self.headers {
            request = request.header(name, value);
        }
        if let Some(range) = &range {
            request = request.header("Range", format!("bytes={}-{}", range.start, range.end - 1));
        }
        let mut response = request.call().map_err(|e| match e {
            ureq::Error::StatusCode(code) if code < 500 => {
                Failure::Final(format!("音频地址已失效（{code}）"))
            }
            e => Failure::Temporary(format!("网络连接失败：{e}")),
        })?;
        // 不支持按范围取的服务器会返回完整内容
        if range.as_ref().is_some_and(|r| r.start > 0) && response.status() != 206 {
            return Err(Failure::Final("音频服务器不支持分段下载".into()));
        }
        response
            .body_mut()
            .with_config()
            .limit(MAX_SIZE)
            .read_to_vec()
            .map_err(|e| Failure::Temporary(format!("网络连接中断：{e}")))
    }
}

fn read_file(path: &str, range: Option<Range<u64>>) -> std::io::Result<Vec<u8>> {
    let mut file = File::open(path)?;
    let mut data = Vec::new();
    match range {
        Some(range) => {
            file.seek(SeekFrom::Start(range.start))?;
            file.take(range.end - range.start).read_to_end(&mut data)?;
        }
        None => {
            file.read_to_end(&mut data)?;
        }
    }
    Ok(data)
}
