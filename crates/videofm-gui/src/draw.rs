//! 自己画的图形：图标、频谱、唱片。

use std::f32::consts::{PI, TAU};

use cpui::{
    Color, ColorStop, FillRule, GradientShape, IconName, LineCap, Painter, Path, Rect, StrokeStyle,
};

use crate::look::{BLACK, Look, WHITE};

#[derive(Clone, Copy, PartialEq)]
pub enum Glyph {
    Icon(IconName),
    Heart,
    MenuDots,
    Play,
    Pause,
    Next,
    Previous,
}

/// 图标按 24 格画，`area` 是正方形。
pub fn glyph(p: &mut Painter<'_>, glyph: Glyph, area: Rect, color: Color) {
    let k = area.w / 24.0;
    let (x, y) = (|v: f32| area.x + v * k, |v: f32| area.y + v * k);
    let mut path = Path::new();
    match glyph {
        Glyph::Icon(name) => return p.icon(name, area, color),
        Glyph::MenuDots => {
            for cy in [5.5, 12.0, 18.5] {
                let r = 1.8 * k;
                p.rounded(
                    Rect::new(x(12.0) - r, y(cy) - r, r * 2.0, r * 2.0),
                    r,
                    color,
                );
            }
            return;
        }
        Glyph::Heart => {
            path.move_to(x(12.0), y(21.23));
            path.arc((x(16.95), y(8.5)), 5.5 * k, PI / 4.0, -PI * 0.75);
            path.line_to(x(12.0), y(5.67));
            path.arc((x(7.05), y(8.5)), 5.5 * k, -PI / 4.0, -PI * 1.25);
            path.close();
        }
        Glyph::Play => {
            path.move_to(x(7.6), y(5.4))
                .line_to(x(18.2), y(12.0))
                .line_to(x(7.6), y(18.6))
                .close();
        }
        Glyph::Pause => {
            path.rounded_rect(Rect::new(x(6.0), y(5.0), 4.2 * k, 14.0 * k), 1.2 * k);
            path.rounded_rect(Rect::new(x(13.8), y(5.0), 4.2 * k, 14.0 * k), 1.2 * k);
        }
        Glyph::Next => {
            path.move_to(x(6.3), y(5.9))
                .line_to(x(15.2), y(12.0))
                .line_to(x(6.3), y(18.1))
                .close();
            p.rounded(Rect::new(x(17.1), y(5.0), 2.4 * k, 14.0 * k), k, color);
        }
        Glyph::Previous => {
            path.move_to(x(17.7), y(5.9))
                .line_to(x(8.8), y(12.0))
                .line_to(x(17.7), y(18.1))
                .close();
            p.rounded(Rect::new(x(4.5), y(5.0), 2.4 * k, 14.0 * k), k, color);
        }
    }
    p.fill_path(&path, FillRule::NonZero, color);
    if matches!(glyph, Glyph::Play | Glyph::Next | Glyph::Previous) {
        // 描一圈，把三角的尖角变圆
        let style = StrokeStyle::new(1.8 * k).join(cpui::LineJoin::Round);
        p.stroke_path(&path, style, color);
    }
}

pub const BARS: usize = 60;

/// 频谱条。低音在中间，越往两边越高。
#[derive(Default)]
pub struct Bars {
    heights: Vec<f32>,
}

const REST: f32 = 2.5;

impl Bars {
    /// 向目标靠近，返回是否还在动。
    pub fn ease(&mut self, levels: &[f32], playing: bool, dt: f32) -> bool {
        self.heights.resize(BARS, REST);
        let mut moving = false;
        for (i, height) in self.heights.iter_mut().enumerate() {
            let side = (i as f32 - (BARS - 1) as f32 / 2.0).abs() / ((BARS - 1) as f32 / 2.0);
            let level = if playing { sample(levels, side) } else { 0.0 };
            let strength = ((level - 0.12) / 0.62).clamp(0.0, 1.0);
            let target = REST + strength.powf(1.3) * 44.0;
            // 升得快，落得慢
            let speed = if target > *height { 30.0 } else { 11.0 };
            *height += (target - *height) * (1.0 - (-dt * speed).exp());
            moving |= (target - *height).abs() > 0.1;
        }
        moving
    }

    pub fn paint(&self, p: &mut Painter<'_>, color: Color) {
        let (w, h) = p.size();
        let gap = (w - REST * BARS as f32) / (BARS - 1) as f32;
        for (i, height) in self.heights.iter().enumerate() {
            let at = i as f32 / (BARS - 1) as f32;
            let edge = (at.min(1.0 - at) / 0.28).min(1.0);
            // 取整到四分之一像素，没有变化就不用重画
            let height = (height.min(h) * 4.0).round() / 4.0;
            let bar = Rect::new(i as f32 * (REST + gap), (h - height) / 2.0, REST, height);
            p.rounded(bar, REST / 2.0, color.alpha(0.14 + 0.74 * edge));
        }
    }
}

fn sample(levels: &[f32], at: f32) -> f32 {
    let Some(last) = levels.len().checked_sub(1) else {
        return 0.0;
    };
    let x = at * last as f32;
    let (low, part) = (x as usize, x.fract());
    levels[low] * (1.0 - part) + levels[(low + 1).min(last)] * part
}

fn disc(p: &mut Painter<'_>, c: (f32, f32), r: f32, color: Color) {
    p.rounded(Rect::new(c.0 - r, c.1 - r, r * 2.0, r * 2.0), r, color);
}

fn ring(p: &mut Painter<'_>, c: (f32, f32), r: f32, width: f32, color: Color) {
    let mut path = Path::new();
    path.arc(c, r, 0.0, TAU).close();
    p.stroke_path(&path, StrokeStyle::new(width), color);
}

/// 唱片不转的部分：盘面、唱纹和反光。
pub fn record(p: &mut Painter<'_>) {
    let (w, h) = p.size();
    let c = (w / 2.0, h / 2.0);
    let r = 98.0;
    disc(p, c, r, Color::hex(0x24282f));
    disc(p, c, r - 1.5, Color::hex(0x14171b));
    let mut at = 45.0;
    while at < 94.0 {
        ring(p, c, at, 0.8, WHITE.alpha(0.045));
        at += 2.2;
    }
    for at in [61.0, 78.0] {
        ring(p, c, at, 2.0, Color::hex(0x101215));
    }
    for (start, span, strength) in [(-70.0f32, 58.0f32, 0.15f32), (110.0, 60.0, 0.11)] {
        const STEPS: usize = 24;
        for i in 0..STEPS {
            let (a, b) = (i as f32 / STEPS as f32, (i + 1) as f32 / STEPS as f32);
            let alpha = strength * (1.0 - ((a + b) - 1.0).abs());
            let angle = |t: f32| (start + span * t).to_radians();
            let mut path = Path::new();
            path.move_to(c.0, c.1)
                .arc(c, r - 1.5, angle(a), angle(b))
                .close();
            p.fill_path(&path, FillRule::NonZero, WHITE.alpha(alpha));
        }
    }
    disc(p, c, 43.0, Color::hex(0x14161a));
}

/// 盘心贴纸，只有颜色，转起来看得出来。
pub fn label(p: &mut Painter<'_>, tint: Color, degrees: f32) {
    let (w, h) = p.size();
    let c = (w / 2.0, h / 2.0);
    let stops = [
        ColorStop::new(tint.mix(WHITE, 0.35), 0.0),
        ColorStop::new(tint, 0.55),
        ColorStop::new(tint.mix(BLACK, 0.45), 1.0),
    ];
    let shape = GradientShape::Linear((140.0 + degrees).rem_euclid(360.0));
    p.fill_gradient(Rect::new(0.0, 0.0, w, h), w / 2.0, shape, &stops);
    ring(p, c, w / 2.0 - 0.5, 1.0, WHITE.alpha(0.16));
    ring(p, c, 12.0, 1.0, BLACK.alpha(0.16));
    disc(p, c, 3.6, WHITE.alpha(0.3));
    disc(p, c, 2.9, Color::hex(0x0e1013));
}

/// 唱臂，`degrees` 是绕底座转过的角度。
pub fn arm(p: &mut Painter<'_>, degrees: f32, accent: Color) {
    let pivot = (p.size().0 - 20.0, 20.0);
    let turn = |x: f32, y: f32, a: f32| {
        let (s, c) = a.to_radians().sin_cos();
        (x * c - y * s, x * s + y * c)
    };
    let at = |x: f32, y: f32| {
        let (x, y) = turn(x, y, degrees);
        (pivot.0 + x, pivot.1 + y)
    };
    let metal = Color::hex(0xc9ced4);
    for (shift, rod, head) in [
        (1.5, BLACK.alpha(0.2), BLACK.alpha(0.2)),
        (0.0, metal, Color::hex(0x2b3037)),
    ] {
        let bar = |p: &mut Painter<'_>, a: (f32, f32), b: (f32, f32), width, color| {
            let mut path = Path::new();
            path.move_to(a.0 + shift, a.1 + shift * 2.0)
                .line_to(b.0 + shift, b.1 + shift * 2.0);
            p.stroke_path(&path, StrokeStyle::new(width).cap(LineCap::Round), color);
        };
        bar(p, at(0.0, -13.0), at(0.0, -10.0), 7.0, rod);
        bar(p, at(0.0, -6.0), at(0.0, 76.0), 3.2, rod);
        let tip = |y: f32| {
            let (x, y) = turn(0.0, y, 14.0);
            at(x, 76.0 + y)
        };
        bar(p, tip(1.0), tip(13.0), 7.0, head);
        if shift == 0.0 {
            bar(p, tip(16.0), tip(17.5), 3.6, accent);
        }
    }
    disc(p, pivot, 12.0, Color::hex(0x8f969e));
    disc(p, pivot, 11.0, Color::hex(0xc4c9cf));
    disc(p, pivot, 5.0, Color::hex(0x3a4048));
    disc(p, pivot, 1.8, Color::hex(0xaeb5bd));
}

/// 倒计时圆环，`left` 是剩余的比例。
pub fn countdown(p: &mut Painter<'_>, look: &Look, left: f32) {
    let (w, h) = p.size();
    let (c, r) = ((w / 2.0, h / 2.0), w / 2.0 - 4.0);
    ring(p, c, r, 4.0, look.rail);
    if left > 0.0 {
        let mut path = Path::new();
        path.arc(c, r, -PI / 2.0, -PI / 2.0 + TAU * left.min(0.9999));
        p.stroke_path(
            &path,
            StrokeStyle::new(4.0).cap(LineCap::Round),
            look.accent,
        );
    }
}

/// 没有封面时的标志。
pub fn emblem(p: &mut Painter<'_>, look: &Look) {
    let (w, h) = p.size();
    let stops = [
        ColorStop::new(look.accent.alpha(0.30), 0.0),
        ColorStop::new(look.accent.alpha(0.14), 1.0),
    ];
    p.fill_gradient(
        Rect::new(0.0, 0.0, w, h),
        16.0,
        GradientShape::Linear(180.0),
        &stops,
    );
    let (c, k) = ((w / 2.0, h / 2.0), w / 48.0);
    ring(p, c, 9.0 * k, 1.6 * k, look.accent);
    ring(p, c, 2.6 * k, 1.6 * k, look.accent);
    let mut path = Path::new();
    path.arc(c, 5.8 * k, -PI / 2.0, -PI / 5.0);
    p.stroke_path(
        &path,
        StrokeStyle::new(1.6 * k).cap(LineCap::Round),
        look.accent,
    );
}
