//! 取数据：网络地址按范围下载，本地路径直接读文件。

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::ops::Range;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;
use std::time::Duration;

use ureq::Agent;

const TIMEOUT: Duration = Duration::from_secs(15);
/// 第一次只等这么久，线路卡住时早点重来。
const FIRST_TIMEOUT: Duration = Duration::from_secs(3);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(4);
/// 这么久还没有答复就当作断了。
const RESPONSE_TIMEOUT: Duration = Duration::from_secs(5);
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
    /// 内容相同的几个地址。
    urls: Arc<[String]>,
    /// 出错一次加一，用来换地址。
    failures: Arc<AtomicUsize>,
    headers: Vec<(String, String)>,
}

enum Failure {
    /// 再试也没有用，例如地址过期。
    Final(String),
    Temporary(String),
}

impl Client {
    pub fn new(urls: &[String], headers: &[(String, String)]) -> Self {
        let config = Agent::config_builder()
            .timeout_global(Some(TIMEOUT))
            .timeout_connect(Some(CONNECT_TIMEOUT))
            .timeout_recv_response(Some(RESPONSE_TIMEOUT))
            .build();
        Self {
            agent: config.into(),
            urls: urls.into(),
            failures: Arc::default(),
            headers: headers.to_vec(),
        }
    }

    /// 首选的地址。
    pub fn main(&self) -> &str {
        self.urls.first().map_or("", String::as_str)
    }

    /// 取 `url` 的全部或一部分，为空时取音频本身。`alive` 返回假时放弃。
    pub fn get(
        &self,
        url: Option<&str>,
        range: Option<Range<u64>>,
        alive: impl Fn() -> bool,
    ) -> Result<Vec<u8>, String> {
        let mut waits = RETRIES.iter();
        let mut others = match url {
            Some(_) => 0,
            None => self.urls.len().saturating_sub(1),
        };
        let mut timeout = FIRST_TIMEOUT;
        loop {
            let used = self.failures.load(Ordering::Relaxed);
            let address =
                url.or_else(|| self.urls.get(used % self.urls.len().max(1)).map(|u| &**u));
            let failure = match self.attempt(address.unwrap_or_default(), range.clone(), timeout) {
                Ok(data) => return Ok(data),
                Err(failure) => failure,
            };
            self.failures.fetch_add(1, Ordering::Relaxed);
            // 先马上换地址，都试过了再等
            if others > 0 && alive() {
                others -= 1;
                continue;
            }
            timeout = TIMEOUT;
            match failure {
                Failure::Final(e) => return Err(e),
                Failure::Temporary(e) => match waits.next() {
                    Some(wait) if alive() => thread::sleep(*wait),
                    _ => return Err(e),
                },
            }
        }
    }

    fn attempt(
        &self,
        url: &str,
        range: Option<Range<u64>>,
        timeout: Duration,
    ) -> Result<Vec<u8>, Failure> {
        if !url.starts_with("http") {
            return read_file(url, range).map_err(|e| Failure::Final(format!("读取失败：{e}")));
        }
        let request = self.agent.get(url).config().timeout_global(Some(timeout));
        let mut request = request.build();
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
