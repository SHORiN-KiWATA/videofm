//! 把弹幕排成 ASS 字幕。

use std::fmt::Write;

use videofm_core::{Danmaku, Level};
use videofm_source::{Comment, Comments, Kind};

/// 画布的高，宽按视频的比例算。
const HEIGHT: f64 = 1080.0;
const FONT: f64 = 42.0;
/// 网站的标准字号。
const SITE_FONT: f64 = 25.0;
/// 顶部和底部的弹幕停留多少秒。
const FIXED: f64 = 4.0;
/// 同一行前后两条至少隔多远，以字号为单位。
const GAP: f64 = 0.6;

/// 一行里最后的那条滚动弹幕。
#[derive(Clone, Copy)]
struct Last {
    at: f64,
    width: f64,
}

/// `size` 是视频的宽高。
pub fn subtitles(comments: &Comments, style: &Danmaku, size: (u32, u32)) -> String {
    let ratio = match size {
        (0, _) | (_, 0) => 16.0 / 9.0,
        (w, h) => f64::from(w) / f64::from(h),
    };
    let width = (HEIGHT * ratio).round();
    // 竖屏的视频窄，字也要小一些
    let scale = (width / HEIGHT).clamp(0.6, 1.0);
    let font = FONT
        * scale
        * match style.size {
            Level::Low => 0.75,
            Level::Normal => 1.0,
            Level::High => 1.35,
        };
    let duration = match style.speed {
        Level::Low => 13.0,
        Level::Normal => 9.0,
        Level::High => 6.0,
    };
    let line = font * 1.25;
    let area = HEIGHT * f64::from(style.area.clamp(25, 100)) / 100.0;
    let rows = ((area / line) as usize).max(1);
    // ASS 里 0 是不透明，FF 是全透明
    let alpha = 255 - (f64::from(style.opacity.min(100)) * 2.55).round() as u32;

    let mut out = format!(
        "[Script Info]\nScriptType: v4.00+\nPlayResX: {width}\nPlayResY: {HEIGHT}\n\
         WrapStyle: 2\nScaledBorderAndShadow: yes\n\n[V4+ Styles]\n\
         Format: Name, Fontname, Fontsize, PrimaryColour, SecondaryColour, OutlineColour, \
         BackColour, Bold, Italic, Underline, StrikeOut, ScaleX, ScaleY, Spacing, Angle, \
         BorderStyle, Outline, Shadow, Alignment, MarginL, MarginR, MarginV, Encoding\n\
         Style: D,sans-serif,{font:.0},&H{alpha:02X}FFFFFF,&H{alpha:02X}FFFFFF,\
         &H{alpha:02X}000000,&HFF000000,1,0,0,0,100,100,0,0,1,{outline:.1},0,7,0,0,0,1\n\n\
         [Events]\nFormat: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, \
         Effect, Text\n",
        outline = font / 24.0,
    );
    let mut scrolling: Vec<Option<Last>> = vec![None; rows];
    let (mut top, mut bottom) = (vec![0.0; rows], vec![0.0; rows]);
    for comment in &comments.list {
        let hidden = match comment.kind {
            Kind::Scroll => false,
            Kind::Top => style.hide_top,
            Kind::Bottom => style.hide_bottom,
        };
        if hidden || style.site_rules && !comments.rules.allow(comment) {
            continue;
        }
        let size = font * (f64::from(comment.size) / SITE_FONT).clamp(0.7, 1.45);
        let wide = measure(&comment.text) * size;
        let at = comment.at;
        // 放不下的就不显示，不叠在一起
        let (end, place) = match comment.kind {
            Kind::Scroll => {
                let gap = GAP * font;
                let free = |last: &Option<Last>| {
                    last.is_none_or(|l| {
                        let entered = l.at + (l.width + gap) / (width + l.width) * duration;
                        // 长的走得快，不能追上前面那条
                        let reaches = at + width / (width + wide) * duration;
                        at >= entered && reaches >= l.at + duration
                    })
                };
                let Some(row) = scrolling.iter().position(free) else {
                    continue;
                };
                scrolling[row] = Some(Last { at, width: wide });
                let y = row as f64 * line + (line - size) / 2.0;
                let place = format!("\\move({width},{y:.0},{:.0},{y:.0})", -wide);
                (at + duration, place)
            }
            Kind::Top | Kind::Bottom => {
                let rows = match comment.kind {
                    Kind::Top => &mut top,
                    _ => &mut bottom,
                };
                let Some(row) = rows.iter().position(|free| *free <= at) else {
                    continue;
                };
                rows[row] = at + FIXED;
                let (x, y) = (width / 2.0, row as f64 * line);
                let place = match comment.kind {
                    Kind::Top => format!("\\an8\\pos({x:.0},{y:.0})"),
                    _ => format!("\\an2\\pos({x:.0},{:.0})", HEIGHT - y),
                };
                (at + FIXED, place)
            }
        };
        let _ = write!(
            out,
            "Dialogue: 0,{},{},D,,0,0,0,,{{{place}",
            time(at),
            time(end)
        );
        if (size - font).abs() > 0.5 {
            let _ = write!(out, "\\fs{size:.0}");
        }
        let _ = writeln!(out, "{}}}{}", color(comment), escape(&comment.text));
    }
    out
}

fn color(comment: &Comment) -> String {
    let [_, r, g, b] = comment.color.to_be_bytes();
    if (r, g, b) == (255, 255, 255) {
        return String::new();
    }
    let light = 0.299 * f64::from(r) + 0.587 * f64::from(g) + 0.114 * f64::from(b);
    // 深色的字用白边，不然看不清
    let border = if light < 50.0 { "\\3c&HFFFFFF&" } else { "" };
    format!("\\c&H{b:02X}{g:02X}{r:02X}&{border}")
}

/// 大约有几个汉字宽。
fn measure(text: &str) -> f64 {
    text.chars()
        .map(|c| if c.is_ascii() { 0.55 } else { 1.0 })
        .sum()
}

/// 大括号和反斜杠在 ASS 里有特殊含义。
fn escape(text: &str) -> String {
    text.chars()
        .map(|c| match c {
            '{' => '｛',
            '}' => '｝',
            '\\' => '＼',
            c if c.is_control() => ' ',
            c => c,
        })
        .collect()
}

fn time(seconds: f64) -> String {
    let total = (seconds.max(0.0) * 100.0).round() as u64;
    let (h, m, s) = (total / 360_000, total / 6000 % 60, total / 100 % 60);
    format!("{h}:{m:02}:{s:02}.{:02}", total % 100)
}

#[cfg(test)]
mod tests {
    use super::*;
    use videofm_source::Rules;

    fn comment(at: f64, kind: Kind, text: &str) -> Comment {
        Comment {
            at,
            kind,
            size: 25,
            color: 0xffffff,
            colorful: false,
            user: "abc".into(),
            text: text.into(),
            weight: 10,
        }
    }

    fn lines(list: Vec<Comment>, style: &Danmaku) -> Vec<String> {
        let rules = Rules::new(["剧透"], ["a+b"], ["bad"]);
        let text = subtitles(&Comments { list, rules }, style, (1920, 1080));
        let lines = text.lines().filter(|l| l.starts_with("Dialogue"));
        lines.map(str::to_owned).collect()
    }

    #[test]
    fn hides_fixed_ones_by_default() {
        let list = || {
            vec![
                comment(1.0, Kind::Top, "上"),
                comment(1.0, Kind::Bottom, "下"),
                comment(1.0, Kind::Scroll, "滚"),
            ]
        };
        let mut style = Danmaku::default();
        assert_eq!(lines(list(), &style).len(), 1);
        style.hide_top = false;
        style.hide_bottom = false;
        let all = lines(list(), &style);
        assert!(
            all[0].contains("\\an8") && all[1].contains("\\an2"),
            "{all:?}"
        );
    }

    #[test]
    fn follows_the_rules_of_the_site() {
        let mut list = vec![
            comment(1.0, Kind::Scroll, "前方剧透注意"),
            comment(2.0, Kind::Scroll, "xAAb"),
            comment(3.0, Kind::Scroll, "留下"),
            comment(4.0, Kind::Scroll, "这个人"),
            comment(5.0, Kind::Scroll, "质量太低"),
        ];
        list[3].user = "bad".into();
        list[4].weight = 1;
        let mut style = Danmaku::default();
        let kept = lines(list.clone(), &style);
        // 正则区分大小写，和网页一致
        assert_eq!(kept.len(), 2, "{kept:?}");
        assert!(kept[1].ends_with("留下"));
        style.site_rules = false;
        assert_eq!(lines(list, &style).len(), 5);
    }

    #[test]
    fn never_overlaps_and_stays_in_its_area() {
        let mut style = Danmaku::default();
        let many = |n: usize| {
            (0..n)
                .map(|i| {
                    comment(
                        1.0 + i as f64 * 0.05,
                        Kind::Scroll,
                        &"长".repeat(1 + i % 30),
                    )
                })
                .collect::<Vec<_>>()
        };
        let y = |line: &String| {
            let inside = line.split("\\move(").nth(1).unwrap();
            inside.split(',').nth(1).unwrap().parse::<f64>().unwrap()
        };
        for area in [25, 50, 75, 100] {
            style.area = area;
            let shown = lines(many(400), &style);
            let lowest = shown.iter().map(y).fold(0.0, f64::max);
            let limit = HEIGHT * f64::from(area) / 100.0;
            assert!(lowest + FONT <= limit, "{area} {lowest}");
            assert!(lowest > limit * 0.7, "{area} {lowest}");
        }
        style.area = 25;
        // 同时来的一行只放得下一条
        let same = vec![comment(1.0, Kind::Scroll, "同时"); 50];
        assert_eq!(lines(same, &style).len(), 5);
    }

    #[test]
    fn text_cannot_break_the_format() {
        let shown = lines(
            vec![comment(3661.5, Kind::Scroll, "{\\b1}坏\n东西")],
            &Danmaku::default(),
        );
        assert!(shown[0].ends_with("}｛＼b1｝坏 东西"), "{shown:?}");
        assert!(shown[0].contains("1:01:01.50"));
    }
}
