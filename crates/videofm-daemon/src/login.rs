//! 登录，在单独的线程里进行。Bilibili 是取二维码，再反复查询结果；
//! YouTube 是核对浏览器里有没有登录。

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::Duration;

use videofm_core::protocol::LoginPhase;
use videofm_source::Poll;

use crate::Backend;
use crate::store::Account;

const INTERVAL: Duration = Duration::from_secs(1);
/// 连续这么多次查询失败就放弃。
const MAX_ERRORS: u32 = 10;

pub enum Update {
    /// 取到了二维码。
    Code(String),
    Phase(LoginPhase),
    Done(Account),
    /// 这个浏览器里有 YouTube 登录。
    Browser(String),
}

/// 丢弃时停止。
pub struct Attempt(Arc<AtomicBool>);

impl Attempt {
    pub fn start(
        backend: Arc<dyn Backend>,
        browser: Option<String>,
        send: impl Fn(&Arc<AtomicBool>, Update) + Send + 'static,
    ) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = stop.clone();
        thread::spawn(move || {
            let last = match browser {
                Some(browser) => Some(check(&*backend, browser)),
                None => scan(&*backend, &stopped, |update| send(&stopped, update)),
            };
            if let Some(last) = last {
                send(&stopped, last);
            }
        });
        Self(stop)
    }

    /// 消息是不是这一次登录发出的。
    pub fn owns(&self, stop: &Arc<AtomicBool>) -> bool {
        Arc::ptr_eq(&self.0, stop)
    }
}

impl Drop for Attempt {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

fn check(backend: &dyn Backend, browser: String) -> Update {
    Update::Phase(LoginPhase::Failed(
        match backend.browser_logged_in(&browser) {
            Ok(true) => return Update::Browser(browser),
            Ok(false) => format!("未在 {browser} 中找到 YouTube 登录"),
            Err(e) => e.0,
        },
    ))
}

fn scan(backend: &dyn Backend, stop: &AtomicBool, send: impl Fn(Update)) -> Option<Update> {
    let failed = |reason: String| Some(Update::Phase(LoginPhase::Failed(reason)));
    let ticket = match backend.login_start() {
        Ok(ticket) => ticket,
        Err(e) => return failed(e.0),
    };
    send(Update::Code(ticket.url.clone()));
    let mut errors = 0;
    let mut before = Poll::Waiting;
    loop {
        thread::sleep(INTERVAL);
        if stop.load(Ordering::Relaxed) {
            return None;
        }
        let poll = match backend.login_poll(&ticket) {
            Ok(poll) => poll,
            Err(e) => {
                errors += 1;
                if errors >= MAX_ERRORS {
                    return failed(e.0);
                }
                continue;
            }
        };
        errors = 0;
        match &poll {
            Poll::Done(cookie) => {
                return match backend.account(cookie) {
                    Ok(None) => failed("登录未生效，请重试".into()),
                    // 账号名查不到不影响登录
                    name => Some(Update::Done(Account {
                        name: name.ok().flatten().unwrap_or_default(),
                        cookie: cookie.clone(),
                    })),
                };
            }
            Poll::Expired => return Some(Update::Phase(LoginPhase::Expired)),
            Poll::Scanned if before != poll => send(Update::Phase(LoginPhase::Scanned)),
            Poll::Waiting if before != poll => send(Update::Phase(LoginPhase::Waiting)),
            _ => {}
        }
        before = poll;
    }
}
