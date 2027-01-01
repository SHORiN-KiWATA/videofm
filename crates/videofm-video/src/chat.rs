//! 直播的弹幕：边收边排，逐帧画在 mpv 的画面上。

use std::collections::VecDeque;
use std::sync::{Mutex, MutexGuard};
use std::time::Instant;

use serde_json::{Value, json};
use videofm_core::Danmaku;
use videofm_source::{Comment, Rules};

use crate::danmaku::{HEIGHT, Layout, Placed};

/// 往回看时要重现之前的弹幕，最多留这么多条。
const KEEP: usize = 3000;
const OVERLAY: u32 = 61;

/// 接收弹幕的线程和显示画面的线程共用。
pub struct Chat(Mutex<Board>);

struct Board {
    style: Danmaku,
    rules: Rules,
    ratio: f64,
    layout: Layout,
    comments: VecDeque<Comment>,
    placed: VecDeque<Placed>,
    /// 画面放到第几秒。
    now: f64,
    /// 一直没有暂停或往回看时，画面的第 0 秒是什么时候。
    origin: Option<Instant>,
    /// 画面上有没有弹幕。
    shown: bool,
}

impl Chat {
    pub fn new(style: &Danmaku) -> Self {
        let ratio = 16.0 / 9.0;
        Self(Mutex::new(Board {
            style: style.clone(),
            rules: Rules::default(),
            ratio,
            layout: Layout::new(style, ratio),
            comments: VecDeque::new(),
            placed: VecDeque::new(),
            now: 0.0,
            origin: None,
            shown: false,
        }))
    }

    fn lock(&self) -> MutexGuard<'_, Board> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn set_rules(&self, rules: Rules) {
        let mut board = self.lock();
        board.rules = rules;
        board.arrange();
    }

    pub fn push(&self, comment: Comment) {
        self.lock().push(comment, Instant::now());
    }

    /// 换了一条流，时间从头算起。
    pub(crate) fn restart(&self) {
        let mut board = self.lock();
        board.comments.clear();
        board.origin = None;
        board.shown = false;
        board.arrange();
    }

    /// 以下各个返回要发给 mpv 的命令。
    pub(crate) fn set_style(&self, style: &Danmaku) -> Option<Value> {
        let mut board = self.lock();
        board.style = style.clone();
        board.arrange();
        board.draw()
    }

    pub(crate) fn resize(&self, ratio: f64) -> Option<Value> {
        let mut board = self.lock();
        if !(0.1..10.0).contains(&ratio) || (board.ratio - ratio).abs() < 0.01 {
            return None;
        }
        board.ratio = ratio;
        board.arrange();
        board.draw()
    }

    pub(crate) fn advance(&self, now: f64) -> Option<Value> {
        let mut board = self.lock();
        board.advance(now, Instant::now());
        board.draw()
    }
}

impl Board {
    fn advance(&mut self, now: f64, clock: Instant) {
        self.now = now;
        // 取最早的：暂停和往回看只会让画面落后
        if let Ok(passed) = std::time::Duration::try_from_secs_f64(now)
            && let Some(origin) = clock.checked_sub(passed)
        {
            self.origin = Some(self.origin.map_or(origin, |old| old.min(origin)));
        }
    }

    /// 暂停或往回看时，新来的弹幕要等画面追上才出现。
    fn push(&mut self, mut comment: Comment, clock: Instant) {
        let Some(origin) = self.origin else { return };
        let last = self.comments.back().map_or(0.0, |c| c.at);
        comment.at = clock.duration_since(origin).as_secs_f64().max(last);
        self.placed.extend(self.layout.place(&comment, &self.rules));
        self.comments.push_back(comment);
        if self.comments.len() > KEEP {
            self.comments.pop_front();
        }
        if self.placed.len() > KEEP {
            self.placed.pop_front();
        }
    }

    fn arrange(&mut self) {
        self.layout = Layout::new(&self.style, self.ratio);
        let all = self.comments.iter();
        self.placed = all
            .filter_map(|c| self.layout.place(c, &self.rules))
            .collect();
    }

    fn draw(&mut self) -> Option<Value> {
        let text = match self.style.on {
            true => self.layout.frame(self.now, self.placed.iter()),
            false => String::new(),
        };
        if text.is_empty() && !self.shown {
            return None;
        }
        self.shown = !text.is_empty();
        let format = if self.shown { "ass-events" } else { "none" };
        // 宽填 0 会按窗口的比例算
        Some(json!({
            "name": "osd-overlay", "id": OVERLAY, "format": format, "data": text,
            "res_x": 0, "res_y": HEIGHT as u32, "z": 0,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;
    use videofm_source::Kind;

    fn comment(text: &str) -> Comment {
        Comment {
            at: 0.0,
            kind: Kind::Scroll,
            size: 25,
            color: 0xff_ffff,
            colorful: false,
            user: "a".into(),
            text: text.into(),
            weight: 0,
        }
    }

    #[test]
    fn comments_follow_the_picture() {
        let chat = Chat::new(&Danmaku::default());
        let mut board = chat.lock();
        let start = Instant::now() + Duration::from_secs(100);
        let clock = |s: u64| start + Duration::from_secs(s);
        board.push(comment("太早"), clock(0));
        assert!(board.comments.is_empty(), "还没有画面");

        let shows = |board: &mut Board, now: f64, text: &str| {
            board.now = now;
            board
                .draw()
                .is_some_and(|v| v["data"].as_str().unwrap().contains(text))
        };
        board.advance(5.0, clock(5));
        board.push(comment("马上"), clock(5));
        assert!(shows(&mut board, 5.5, "马上"));
        assert!(!shows(&mut board, 15.0, "马上"), "移出画面了");

        // 停了 20 秒：等画面追上再出现
        board.advance(6.0, clock(6));
        board.advance(6.0, clock(26));
        board.push(comment("停的时候"), clock(26));
        assert!(!shows(&mut board, 6.5, "停的时候"));
        assert!(shows(&mut board, 26.5, "停的时候"));
        // 往回看时之前的还在
        assert!(shows(&mut board, 6.0, "马上"));

        board.style.on = false;
        assert_eq!(board.draw().unwrap()["format"], "none");
        assert!(board.draw().is_none(), "清掉之后不再发");
        board.style.on = true;
        for i in 0..KEEP * 2 {
            board.push(comment("多"), clock(30 + i as u64));
        }
        assert_eq!(board.comments.len(), KEEP);
        assert!(board.placed.len() <= KEEP);
        drop(board);

        chat.set_rules(Rules::new(["多"], [], []));
        assert!(
            chat.lock().placed.iter().all(|p| p.at < 30.0),
            "屏蔽马上生效"
        );
        chat.restart();
        assert!(chat.lock().comments.is_empty());
    }
}
