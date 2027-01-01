//! 颜色。自带的深浅两套取自定稿原型，也可以换成系统的配色。

use cpui::{Color, Theme};

const fn rgba(rgb: u32, a: f32) -> Color {
    Color::hex(rgb).alpha(a)
}

#[derive(Clone, Copy, PartialEq)]
pub struct Look {
    pub top: Color,
    pub bottom: Color,
    pub ink: Color,
    pub dim: Color,
    pub accent: Color,
    pub on_accent: Color,
    pub accent_soft: Color,
    pub card: Color,
    pub card_solid: Color,
    pub fill: Color,
    pub hover: Color,
    pub rail: Color,
    pub line: Color,
    pub border: Color,
    pub danger: Color,
    pub danger_solid: Color,
    pub heart: Color,
    pub shade: Color,
    /// 窗口顶部染上封面颜色的浓淡。
    pub wash: f32,
    pub dark: bool,
}

pub const BILIBILI: Color = Color::hex(0xfb7299);
pub const YOUTUBE: Color = Color::hex(0xff5252);
pub const WHITE: Color = Color::hex(0xffffff);
pub const BLACK: Color = Color::hex(0x000000);

pub const DARK: Look = Look {
    top: Color::hex(0x232a31),
    bottom: Color::hex(0x181c20),
    ink: Color::hex(0xe0e3e8),
    dim: rgba(0xe0e3e8, 0.64),
    accent: Color::hex(0x98ccf9),
    on_accent: Color::hex(0x003350),
    accent_soft: rgba(0x98ccf9, 0.22),
    card: rgba(0x000000, 0.20),
    card_solid: Color::hex(0x262d34),
    fill: rgba(0xe0e3e8, 0.075),
    hover: rgba(0xe0e3e8, 0.10),
    rail: rgba(0xe0e3e8, 0.14),
    line: rgba(0xe0e3e8, 0.09),
    border: rgba(0xe0e3e8, 0.12),
    danger: Color::hex(0xf28b82),
    danger_solid: Color::hex(0xb3423a),
    heart: Color::hex(0xf27ba3),
    shade: rgba(0x000000, 0.62),
    wash: 0.11,
    dark: true,
};

pub const LIGHT: Look = Look {
    top: Color::hex(0xfbfdff),
    bottom: Color::hex(0xdfeaf4),
    ink: Color::hex(0x1c242c),
    dim: Color::hex(0x4c5965),
    accent: Color::hex(0x1b6acb),
    on_accent: WHITE,
    accent_soft: rgba(0x1c71d8, 0.16),
    card: rgba(0xffffff, 0.66),
    card_solid: Color::hex(0xfafcfe),
    fill: rgba(0x1c314c, 0.07),
    hover: rgba(0x1c314c, 0.08),
    rail: rgba(0x1c314c, 0.13),
    line: rgba(0x1c242c, 0.08),
    border: rgba(0x1c242c, 0.12),
    danger: Color::hex(0xb81824),
    danger_solid: Color::hex(0xc01c28),
    heart: Color::hex(0xdd3f76),
    shade: rgba(0x1c314c, 0.44),
    wash: 0.09,
    dark: false,
};

impl Look {
    /// 换成系统的窗口底色和文字颜色。
    pub fn with_surface(mut self, window: Color, popover: Color, ink: Color) -> Self {
        let solid = ink.alpha(1.0);
        if self.dark {
            (self.top, self.bottom) = (window.mix(solid, 0.03), window.mix(BLACK, 0.1));
            self.card_solid = popover.mix(solid, 0.05);
        } else {
            (self.top, self.bottom) = (window.mix(WHITE, 0.4), window.mix(solid, 0.03));
            self.card_solid = popover;
        }
        self.ink = ink;
        self.dim = ink.alpha(ink.a * 0.68);
        for (color, a) in [
            (&mut self.fill, 0.075),
            (&mut self.hover, 0.10),
            (&mut self.rail, 0.14),
            (&mut self.line, 0.09),
            (&mut self.border, 0.12),
        ] {
            *color = solid.alpha(a);
        }
        self
    }

    pub fn with_accent(mut self, accent: Color, on_accent: Color) -> Self {
        (self.accent, self.on_accent) = (accent, on_accent);
        self.accent_soft = accent.alpha(if self.dark { 0.22 } else { 0.16 });
        self
    }

    /// 现成控件用的主题。
    pub fn theme(&self) -> Theme {
        let mut t = if self.dark {
            Theme::dark()
        } else {
            Theme::light()
        };
        t = t.with_accent(self.accent).with_radius(10);
        t.background = self.top;
        t.foreground = self.ink;
        t.surface = self.card_solid;
        t.muted = self.fill;
        t.muted_foreground = self.dim;
        t.border = self.border;
        t.accent_foreground = self.on_accent;
        t.secondary = self.fill;
        t.secondary_foreground = self.ink;
        t.danger = self.danger_solid;
        t.ring = self.accent.alpha(0.3);
        t.tooltip = self.card_solid;
        t.tooltip_foreground = self.ink;
        t
    }
}
