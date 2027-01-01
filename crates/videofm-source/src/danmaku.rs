//! 弹幕和屏蔽规则。网站用 protobuf 传弹幕，用到的字段很少，这里直接解析。

use std::collections::HashSet;

use regex::{Regex, RegexBuilder};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Scroll,
    Top,
    Bottom,
}

#[derive(Debug, Clone)]
pub struct Comment {
    /// 第几秒出现。
    pub at: f64,
    pub kind: Kind,
    /// 网站的字号，标准是 25。
    pub size: u32,
    pub color: u32,
    /// 大会员的渐变彩色弹幕。
    pub colorful: bool,
    /// 发送者的标识。
    pub user: String,
    pub text: String,
    /// 网站给的质量分，1 到 11，0 是没有。
    pub weight: i32,
}

#[derive(Debug, Clone, Default)]
pub struct Comments {
    /// 按出现的时间排列。
    pub list: Vec<Comment>,
    pub rules: Rules,
}

/// 用户在网页上设置的屏蔽规则。
#[derive(Debug, Clone)]
pub struct Rules {
    words: Vec<String>,
    patterns: Vec<Regex>,
    users: HashSet<String>,
    /// 智能屏蔽：质量分低于它的不显示，0 是关闭。
    pub level: i32,
    pub color: bool,
    pub scroll: bool,
}

/// 网页上智能屏蔽的默认等级。
pub const LEVEL: i32 = 3;

impl Default for Rules {
    fn default() -> Self {
        Self {
            words: Vec::new(),
            patterns: Vec::new(),
            users: HashSet::new(),
            level: LEVEL,
            color: true,
            scroll: true,
        }
    }
}

impl Rules {
    pub fn new<'a>(
        words: impl IntoIterator<Item = &'a str>,
        patterns: impl IntoIterator<Item = &'a str>,
        users: impl IntoIterator<Item = &'a str>,
    ) -> Self {
        let filled = |s: &&str| !s.is_empty();
        Self {
            words: (words.into_iter().filter(filled))
                .map(str::to_lowercase)
                .collect(),
            // 写错的规则网页也会忽略
            patterns: patterns.into_iter().filter_map(pattern).collect(),
            users: (users.into_iter().filter(filled))
                .map(str::to_owned)
                .collect(),
            ..Self::default()
        }
    }

    /// 再加上直播间单独设置的屏蔽词和用户。
    pub(crate) fn extend<'a>(
        &mut self,
        words: impl IntoIterator<Item = &'a str>,
        users: impl IntoIterator<Item = u64>,
    ) {
        let words = words.into_iter().filter(|w| !w.is_empty());
        self.words.extend(words.map(str::to_lowercase));
        self.users.extend(users.into_iter().map(user_hash));
    }

    pub fn allow(&self, comment: &Comment) -> bool {
        let plain = comment.color == 0xff_ffff && !comment.colorful;
        if comment.weight != 0 && comment.weight.abs() < self.level
            || !self.color && !plain
            || !self.scroll && comment.kind == Kind::Scroll
            || self.users.contains(&comment.user)
        {
            return false;
        }
        let lower = comment.text.to_lowercase();
        !self.words.iter().any(|w| lower.contains(w))
            && !self.patterns.iter().any(|p| p.is_match(&comment.text))
    }
}

/// 弹幕里用户编号的写法：CRC32。
pub(crate) fn user_hash(id: u64) -> String {
    let crc = id.to_string().bytes().fold(u32::MAX, |crc, byte| {
        (0..8).fold(crc ^ u32::from(byte), |c, _| {
            (c >> 1) ^ (0xedb8_8320 & (c & 1).wrapping_neg())
        })
    });
    format!("{:x}", !crc)
}

/// 可以写成 `/规则/i`，也可以直接写规则。
fn pattern(text: &str) -> Option<Regex> {
    let wrapped = text.strip_prefix('/').and_then(|t| t.rsplit_once('/'));
    let (body, flags) = match wrapped {
        Some((body, flags)) if flags.chars().all(|c| "img".contains(c)) => (body, flags),
        _ => (text, ""),
    };
    if body.is_empty() {
        return None;
    }
    RegexBuilder::new(body)
        .case_insensitive(flags.contains('i'))
        .multi_line(flags.contains('m'))
        .build()
        .ok()
}

pub(crate) fn parse_segment(data: &[u8]) -> Vec<Comment> {
    (Fields(data))
        .filter_map(|(field, value)| match (field, value) {
            (1, Field::Bytes(data)) => parse_comment(data),
            _ => None,
        })
        .collect()
}

fn parse_comment(data: &[u8]) -> Option<Comment> {
    let mut comment = Comment {
        at: 0.0,
        kind: Kind::Scroll,
        size: 25,
        color: 0xff_ffff,
        colorful: false,
        user: String::new(),
        text: String::new(),
        weight: 0,
    };
    for (field, value) in Fields(data) {
        match (field, value) {
            (2, Field::Number(n)) => comment.at = n as f64 / 1000.0,
            (3, Field::Number(n)) => {
                comment.kind = match n {
                    1..=3 | 6 => Kind::Scroll,
                    4 => Kind::Bottom,
                    5 => Kind::Top,
                    // 高级弹幕和代码弹幕，显示不了
                    _ => return None,
                }
            }
            (4, Field::Number(n)) => comment.size = n as u32,
            (5, Field::Number(n)) => comment.color = n as u32 & 0xff_ffff,
            (6, Field::Bytes(b)) => comment.user = String::from_utf8_lossy(b).into(),
            (7, Field::Bytes(b)) => comment.text = String::from_utf8_lossy(b).trim().into(),
            (9, Field::Number(n)) => comment.weight = n as i32,
            (24, Field::Number(n)) => comment.colorful = n != 0,
            _ => {}
        }
    }
    (!comment.text.is_empty()).then_some(comment)
}

/// 网页播放器保存在账号里的弹幕设置。
pub(crate) fn apply_settings(data: &[u8], rules: &mut Rules) {
    let Some((_, Field::Bytes(settings))) = Fields(data).find(|(field, _)| *field == 10) else {
        return;
    };
    let on = |wanted| {
        Fields(settings)
            .any(|(field, value)| field == wanted && matches!(value, Field::Number(n) if n != 0))
    };
    rules.level = if on(2) { LEVEL } else { 0 };
    rules.scroll = on(5);
    rules.color = on(7);
}

enum Field<'a> {
    Number(u64),
    Bytes(&'a [u8]),
    Other,
}

/// 依次读出各个字段，数据不完整时提前结束。
struct Fields<'a>(&'a [u8]);

impl<'a> Fields<'a> {
    fn number(&mut self) -> Option<u64> {
        let mut value = 0;
        for shift in (0..64).step_by(7) {
            let (&byte, rest) = self.0.split_first()?;
            self.0 = rest;
            value |= u64::from(byte & 0x7f) << shift;
            if byte < 0x80 {
                return Some(value);
            }
        }
        None
    }

    fn take(&mut self, len: usize) -> Option<&'a [u8]> {
        let (head, rest) = self.0.split_at_checked(len)?;
        self.0 = rest;
        Some(head)
    }
}

impl<'a> Iterator for Fields<'a> {
    type Item = (u64, Field<'a>);

    fn next(&mut self) -> Option<Self::Item> {
        let key = self.number()?;
        let value = match key & 7 {
            0 => Field::Number(self.number()?),
            1 => self.take(8).map(|_| Field::Other)?,
            2 => {
                let len = usize::try_from(self.number()?).ok()?;
                Field::Bytes(self.take(len)?)
            }
            5 => self.take(4).map(|_| Field::Other)?,
            _ => return None,
        };
        Some((key >> 3, value))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_comments() {
        let mut one = vec![0x10, 0xe8, 0x07, 0x18, 5, 0x20, 25, 0x28, 0xff, 0x01];
        one.extend([0x32, 2, b'a', b'b', 0x3a, 3]);
        one.extend("好".bytes());
        one.extend([0x48, 9]);
        let mut data = vec![0x0a, one.len() as u8];
        data.extend(&one);
        let list = parse_segment(&data);
        assert_eq!(list.len(), 1);
        let c = &list[0];
        assert_eq!((c.at, c.kind, c.color), (1.0, Kind::Top, 255));
        assert_eq!(
            (c.user.as_str(), c.text.as_str(), c.weight),
            ("ab", "好", 9)
        );
        for len in 0..data.len() {
            parse_segment(&data[..len]);
        }
    }

    #[test]
    fn understands_both_ways_to_write_a_pattern() {
        assert!(pattern("/ab+/i").unwrap().is_match("xABB"));
        assert!(!pattern("ab+").unwrap().is_match("ABB"));
        assert!(pattern("(").is_none());
        assert!(pattern("//").is_none());
    }
}
