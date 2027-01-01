use crate::font::FontSet;
use std::f32::consts::PI;
use tiny_skia::{
    Color, FillRule, LineCap, Paint, PathBuilder, Pixmap, PixmapPaint, Rect, Stroke, Transform,
};
use ybcm_core::model::{PlayMode, PlaybackState, Source, StatusSnapshot, Track, format_seconds};

#[derive(Debug, Clone, Copy)]
pub struct RectF {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl RectF {
    pub fn contains(&self, px: f32, py: f32) -> bool {
        px >= self.x && px <= self.x + self.w && py >= self.y && py <= self.y + self.h
    }
}

#[derive(Debug, Clone)]
pub enum HitTarget {
    Prev,
    Toggle,
    Next,
    Mode,
    Radio,
    ClearQueue,
    SeekBar(RectF),
    VolumeBar(RectF),
    QueueRow(usize),
}

pub struct UiState {
    pub status: Option<StatusSnapshot>,
    pub queue: Vec<Track>,
    pub daemon_connected: bool,
    pub vinyl_angle_deg: f32,
    pub tonearm_progress: f32, // 0.0 = parked, 1.0 = on record
    pub queue_scroll: f32,
    pub last_seen_revision: u64,
    pub action_flash: f32, // 1.0 -> 0.0 highlight decay
    pub hover_pos: (f32, f32),
    pub hits: Vec<(RectF, HitTarget)>,
}

impl UiState {
    pub fn new() -> Self {
        Self {
            status: None,
            queue: Vec::new(),
            daemon_connected: false,
            vinyl_angle_deg: 0.0,
            tonearm_progress: 0.0,
            queue_scroll: 0.0,
            last_seen_revision: 0,
            action_flash: 0.0,
            hover_pos: (-1.0, -1.0),
            hits: Vec::new(),
        }
    }

    pub fn is_playing(&self) -> bool {
        self.status
            .as_ref()
            .is_some_and(|s| s.state == PlaybackState::Playing)
    }

    pub fn needs_animation(&self) -> bool {
        let target_arm = if self.is_playing() { 1.0 } else { 0.0 };
        self.is_playing()
            || (self.tonearm_progress - target_arm).abs() > 0.01
            || self.action_flash > 0.02
    }

    pub fn tick(&mut self, dt_sec: f32) {
        if self.is_playing() {
            // ~33.3 RPM feels brisk; ~18 deg/s looks silky & legible for album art
            self.vinyl_angle_deg = (self.vinyl_angle_deg + 24.0 * dt_sec) % 360.0;
        }
        let target_arm = if self.is_playing() { 1.0 } else { 0.0 };
        let step = (dt_sec * 4.5).min(1.0);
        self.tonearm_progress += (target_arm - self.tonearm_progress) * step;
        if (self.tonearm_progress - target_arm).abs() < 0.005 {
            self.tonearm_progress = target_arm;
        }
        if self.action_flash > 0.0 {
            self.action_flash = (self.action_flash - dt_sec * 0.7).max(0.0);
        }
    }
}

// Retro-Modern Vinyl Record Radio Palette
fn rgba(r: u8, g: u8, b: u8, a: u8) -> Color {
    Color::from_rgba8(r, g, b, a)
}
fn bg_chassis() -> Color {
    rgba(21, 20, 25, 255)
}
fn bg_deck() -> Color {
    rgba(29, 27, 34, 255)
}
fn bg_panel() -> Color {
    rgba(37, 34, 43, 255)
}
fn border_subtle() -> Color {
    rgba(56, 52, 64, 255)
}
fn amber() -> Color {
    rgba(234, 168, 56, 255)
}
fn amber_soft() -> Color {
    rgba(234, 168, 56, 42)
}
fn brass() -> Color {
    rgba(196, 154, 88, 255)
}
fn emerald() -> Color {
    rgba(82, 204, 134, 255)
}
fn text_main() -> Color {
    rgba(243, 239, 230, 255)
}
fn text_muted() -> Color {
    rgba(154, 148, 138, 255)
}
fn text_dim() -> Color {
    rgba(104, 99, 92, 255)
}
fn vinyl_black() -> Color {
    rgba(14, 14, 17, 255)
}
fn vinyl_groove() -> Color {
    rgba(34, 33, 39, 255)
}
fn yt_red() -> Color {
    rgba(218, 68, 68, 255)
}
fn bili_pink() -> Color {
    rgba(236, 114, 156, 255)
}

pub fn render(pixmap: &mut Pixmap, fonts: &FontSet, ui: &mut UiState, cover: Option<&Pixmap>) {
    ui.hits.clear();
    let w = pixmap.width() as f32;
    let h = pixmap.height() as f32;

    pixmap.fill(bg_chassis());

    // 1. Top Header Bar (Radio Brand + Status LED + Live AI Action Ticker)
    draw_header(pixmap, fonts, ui, w);

    // 2. Main Upper Deck: Left Vinyl Turntable + Right Radio Tuner & Controls
    let deck_y = 46.0;
    let deck_h = 248.0;
    let pad = 16.0;
    fill_rounded_rect(pixmap, pad, deck_y, w - pad * 2.0, deck_h, 14.0, bg_deck());
    stroke_rounded_rect(
        pixmap,
        pad,
        deck_y,
        w - pad * 2.0,
        deck_h,
        14.0,
        border_subtle(),
        1.0,
    );

    // Turntable center
    let cx = pad + 124.0;
    let cy = deck_y + deck_h * 0.5;
    draw_turntable(
        pixmap,
        cx,
        cy,
        98.0,
        ui.vinyl_angle_deg,
        ui.tonearm_progress,
        cover,
    );

    // Right panel
    let right_x = pad + 252.0;
    let right_w = (w - pad - right_x - 16.0).max(200.0);
    draw_radio_panel(pixmap, fonts, ui, right_x, deck_y + 16.0, right_w);

    // 3. Lower Deck: Live Candidate Queue
    let queue_y = deck_y + deck_h + 12.0;
    let queue_h = (h - queue_y - pad).max(80.0);
    draw_queue_panel(pixmap, fonts, ui, pad, queue_y, w - pad * 2.0, queue_h);
}

fn draw_header(pixmap: &mut Pixmap, fonts: &FontSet, ui: &UiState, w: f32) {
    let h = 38.0;
    // Brand pill
    fill_rounded_rect(pixmap, 16.0, 9.0, 72.0, 22.0, 6.0, bg_panel());
    stroke_rounded_rect(pixmap, 16.0, 9.0, 72.0, 22.0, 6.0, brass(), 1.0);
    fonts.draw_text(pixmap, "YBCM", 28.0, 20.0, 12.5, amber(), true);

    // Status LED
    let state = ui
        .status
        .as_ref()
        .map(|s| s.state)
        .unwrap_or(PlaybackState::Stopped);
    let (led_col, state_label) = match state {
        PlaybackState::Playing => (emerald(), "播放中"),
        PlaybackState::Paused => (amber(), "已暂停"),
        PlaybackState::Loading => (amber(), "缓冲中…"),
        PlaybackState::Stopped => (
            text_dim(),
            if ui.daemon_connected {
                "待机"
            } else {
                "未连接后台"
            },
        ),
    };
    fill_circle(pixmap, 102.0, 20.0, 4.5, led_col);
    fonts.draw_text(pixmap, state_label, 113.0, 20.0, 12.0, text_muted(), false);

    // Radio FM illuminated badge
    let radio_on = ui.status.as_ref().is_some_and(|s| s.radio.enabled);
    if radio_on {
        fill_rounded_rect(pixmap, 168.0, 10.0, 78.0, 20.0, 10.0, amber_soft());
        stroke_rounded_rect(pixmap, 168.0, 10.0, 78.0, 20.0, 10.0, amber(), 1.0);
        fonts.draw_text(pixmap, "FM RADIO", 178.0, 20.0, 11.0, amber(), true);
    }

    // Right: Live AI Action Ticker
    let ticker_x = 260.0;
    let ticker_w = (w - ticker_x - 16.0).max(120.0);
    let flash_alpha = (28.0 + ui.action_flash * 70.0) as u8;
    let ticker_bg = Color::from_rgba8(234, 168, 56, flash_alpha);
    fill_rounded_rect(pixmap, ticker_x, 8.0, ticker_w, 24.0, 12.0, ticker_bg);
    if ui.action_flash > 0.05 {
        stroke_rounded_rect(pixmap, ticker_x, 8.0, ticker_w, 24.0, 12.0, amber(), 1.0);
    }

    let action_text = ui
        .status
        .as_ref()
        .and_then(|s| s.last_action.as_ref())
        .map(|a| format!("AI 动态 · {}", a.summary))
        .unwrap_or_else(|| "AI 动态 · 等待 CLI 指令…".to_string());

    fonts.draw_text_ellipsized(
        pixmap,
        &action_text,
        ticker_x + 12.0,
        h * 0.5 + 1.0,
        ticker_w - 24.0,
        12.0,
        if ui.action_flash > 0.1 {
            text_main()
        } else {
            amber()
        },
        false,
    );
}

fn draw_turntable(
    pixmap: &mut Pixmap,
    cx: f32,
    cy: f32,
    radius: f32,
    angle_deg: f32,
    tonearm_progress: f32,
    cover: Option<&Pixmap>,
) {
    // Platter outer well & brushed metallic rim
    fill_circle(
        pixmap,
        cx,
        cy,
        radius + 8.0,
        Color::from_rgba8(12, 11, 15, 255),
    );
    stroke_circle(
        pixmap,
        cx,
        cy,
        radius + 6.0,
        Color::from_rgba8(72, 68, 82, 255),
        1.8,
    );

    // Main black vinyl disc
    fill_circle(pixmap, cx, cy, radius, vinyl_black());

    // Subtle concentric vinyl grooves
    for step in 0..9 {
        let r = radius - 6.0 - step as f32 * 6.0;
        if r > 44.0 {
            stroke_circle(pixmap, cx, cy, r, vinyl_groove(), 0.8);
        }
    }

    // Subtle rotating specular gleam line on vinyl
    let rad = angle_deg.to_radians();
    let gx = rad.cos() * (radius - 10.0);
    let gy = rad.sin() * (radius - 10.0);
    draw_line(
        pixmap,
        cx - gx * 0.6,
        cy - gy * 0.6,
        cx + gx * 0.6,
        cy + gy * 0.6,
        Color::from_rgba8(255, 240, 210, 14),
        14.0,
    );

    // Center label / rotating circular album cover
    let label_r = 46.0;
    fill_circle(pixmap, cx, cy, label_r + 2.0, brass());
    fill_circle(pixmap, cx, cy, label_r, Color::from_rgba8(44, 34, 28, 255));

    if let Some(cover_pm) = cover {
        let scale = (label_r * 2.0) / cover_pm.width() as f32;
        let half = cover_pm.width() as f32 * 0.5;
        let xf = Transform::from_translate(-half, -half)
            .post_scale(scale, scale)
            .post_rotate(angle_deg)
            .post_translate(cx, cy);
        pixmap.draw_pixmap(
            0,
            0,
            cover_pm.as_ref(),
            &PixmapPaint {
                quality: tiny_skia::FilterQuality::Bilinear,
                ..PixmapPaint::default()
            },
            xf,
            None,
        );
    } else {
        // Classic warm amber vinyl center label when no cover art yet
        fill_circle(
            pixmap,
            cx,
            cy,
            label_r - 2.0,
            Color::from_rgba8(168, 92, 42, 255),
        );
        stroke_circle(pixmap, cx, cy, label_r - 12.0, amber(), 1.2);
    }

    // Center spindle hole
    fill_circle(pixmap, cx, cy, 6.5, Color::from_rgba8(18, 18, 22, 255));
    fill_circle(pixmap, cx, cy, 3.0, Color::from_rgba8(190, 185, 178, 255));

    // Tonearm (唱臂) pivoted at upper-right corner of turntable
    let pivot_x = cx + radius - 6.0;
    let pivot_y = cy - radius + 12.0;
    fill_circle(
        pixmap,
        pivot_x,
        pivot_y,
        12.0,
        Color::from_rgba8(48, 45, 56, 255),
    );
    stroke_circle(pixmap, pivot_x, pivot_y, 12.0, brass(), 1.5);
    fill_circle(pixmap, pivot_x, pivot_y, 4.5, amber());

    // Arm angle: parked (-18 deg from vertical) -> playing (+24 deg onto vinyl)
    let arm_deg = -14.0 + tonearm_progress * 34.0;
    let arm_rad = (90.0 + arm_deg) * PI / 180.0;
    let arm_len = 112.0;
    let tip_x = pivot_x + arm_rad.cos() * arm_len;
    let tip_y = pivot_y + arm_rad.sin() * arm_len;

    // Shadow + metallic arm shaft
    draw_line(
        pixmap,
        pivot_x + 2.0,
        pivot_y + 3.0,
        tip_x + 2.0,
        tip_y + 3.0,
        Color::from_rgba8(0, 0, 0, 95),
        4.5,
    );
    draw_line(
        pixmap,
        pivot_x,
        pivot_y,
        tip_x,
        tip_y,
        Color::from_rgba8(206, 198, 184, 255),
        3.2,
    );

    // Cartridge headshell
    let head_rad = arm_rad + 0.32;
    let head_x = tip_x + head_rad.cos() * 14.0;
    let head_y = tip_y + head_rad.sin() * 14.0;
    draw_line(pixmap, tip_x, tip_y, head_x, head_y, amber(), 6.5);
}

fn draw_radio_panel(
    pixmap: &mut Pixmap,
    fonts: &FontSet,
    ui: &mut UiState,
    x: f32,
    y: f32,
    w: f32,
) {
    // 1. Vintage Radio Frequency Scale Bar
    let dial_h = 34.0;
    fill_rounded_rect(
        pixmap,
        x,
        y,
        w,
        dial_h,
        8.0,
        Color::from_rgba8(18, 17, 22, 255),
    );
    stroke_rounded_rect(pixmap, x, y, w, dial_h, 8.0, border_subtle(), 1.0);

    // Scale ticks + MHz labels
    let scale_x0 = x + 12.0;
    let scale_w = (w - 150.0).max(80.0);
    for i in 0..=20 {
        let tx = scale_x0 + scale_w * (i as f32 / 20.0);
        let tall = i % 4 == 0;
        let ty0 = if tall { y + 6.0 } else { y + 11.0 };
        draw_line(
            pixmap,
            tx,
            ty0,
            tx,
            y + 18.0,
            if tall { brass() } else { text_dim() },
            1.0,
        );
    }
    for (idx, lbl) in ["88", "92", "96", "100", "104", "108"].iter().enumerate() {
        let lx = scale_x0 + scale_w * (idx as f32 / 5.0) - 6.0;
        fonts.draw_text(pixmap, lbl, lx, y + 26.0, 9.5, text_dim(), false);
    }

    // Glowing tuning needle tracking playback progress
    let ratio = progress_ratio(ui.status.as_ref());
    let needle_x = scale_x0 + scale_w * ratio;
    draw_line(
        pixmap,
        needle_x,
        y + 4.0,
        needle_x,
        y + dial_h - 4.0,
        amber(),
        2.2,
    );

    // Source & Audio Quality pills on right side of dial
    let badge_x = x + w - 128.0;
    if let Some(track) = ui.status.as_ref().and_then(|s| s.current_track.as_ref()) {
        let (src_lbl, src_col) = match track.source {
            Source::Youtube => ("YT", yt_red()),
            Source::Bilibili => ("BILI", bili_pink()),
            Source::Direct => ("URL", brass()),
        };
        fill_rounded_rect(pixmap, badge_x, y + 7.0, 38.0, 20.0, 5.0, src_col);
        fonts.draw_text(
            pixmap,
            src_lbl,
            badge_x + 7.0,
            y + 17.0,
            10.5,
            text_main(),
            true,
        );

        let qual = ui
            .status
            .as_ref()
            .and_then(|s| s.stream_quality.as_deref())
            .or(track.audio_quality.as_deref())
            .unwrap_or("Hi-Fi");
        fonts.draw_text_ellipsized(
            pixmap,
            qual,
            badge_x + 44.0,
            y + 17.0,
            80.0,
            10.5,
            amber(),
            false,
        );
    } else {
        fonts.draw_text(
            pixmap,
            "FM STANDBY",
            badge_x + 20.0,
            y + 17.0,
            10.5,
            text_dim(),
            false,
        );
    }

    // 2. Track Title & Artist
    let title_y = y + 54.0;
    let (title, artist) = match ui.status.as_ref().and_then(|s| s.current_track.as_ref()) {
        Some(t) => (t.title.as_str(), t.artist.as_str()),
        None => ("等待 AI 点歌或开启随机电台", "运行 ybcm play / ybcm radio"),
    };
    fonts.draw_text_ellipsized(pixmap, title, x, title_y, w, 17.5, text_main(), true);
    fonts.draw_text_ellipsized(
        pixmap,
        artist,
        x,
        title_y + 24.0,
        w,
        12.5,
        text_muted(),
        false,
    );

    // 3. Interactive Progress Bar
    let prog_y = y + 102.0;
    let bar_rect = RectF {
        x,
        y: prog_y - 6.0,
        w,
        h: 18.0,
    };
    ui.hits.push((bar_rect, HitTarget::SeekBar(bar_rect)));
    fill_rounded_rect(pixmap, x, prog_y, w, 6.0, 3.0, bg_panel());
    let fill_w = (w * ratio).clamp(0.0, w);
    if fill_w > 1.0 {
        fill_rounded_rect(pixmap, x, prog_y, fill_w, 6.0, 3.0, amber());
    }
    fill_circle(pixmap, x + fill_w, prog_y + 3.0, 5.5, text_main());

    let pos_str = ui
        .status
        .as_ref()
        .and_then(|s| s.position_sec)
        .map(|p| format_seconds(p.max(0.0) as u64))
        .unwrap_or_else(|| "00:00".to_string());
    let dur_str = ui
        .status
        .as_ref()
        .and_then(|s| s.duration_sec)
        .map(|d| format_seconds(d.max(0.0) as u64))
        .unwrap_or_else(|| "--:--".to_string());
    fonts.draw_text(
        pixmap,
        &pos_str,
        x,
        prog_y + 18.0,
        11.0,
        text_muted(),
        false,
    );
    let dur_w = fonts.measure(&dur_str, 11.0, false);
    fonts.draw_text(
        pixmap,
        &dur_str,
        x + w - dur_w,
        prog_y + 18.0,
        11.0,
        text_muted(),
        false,
    );

    // 4. Tactile Transport Controls
    let btn_y = y + 138.0;
    let prev_r = RectF {
        x,
        y: btn_y,
        w: 38.0,
        h: 34.0,
    };
    let toggle_r = RectF {
        x: x + 46.0,
        y: btn_y - 3.0,
        w: 46.0,
        h: 40.0,
    };
    let next_r = RectF {
        x: x + 100.0,
        y: btn_y,
        w: 38.0,
        h: 34.0,
    };
    let mode_r = RectF {
        x: x + 150.0,
        y: btn_y,
        w: 68.0,
        h: 34.0,
    };
    let radio_r = RectF {
        x: x + 226.0,
        y: btn_y,
        w: 74.0,
        h: 34.0,
    };

    draw_button_bg(pixmap, ui, prev_r, false);
    draw_icon_prev(
        pixmap,
        prev_r.x + prev_r.w * 0.5,
        prev_r.y + prev_r.h * 0.5,
        text_main(),
    );
    ui.hits.push((prev_r, HitTarget::Prev));

    let hovered_toggle = toggle_r.contains(ui.hover_pos.0, ui.hover_pos.1);
    let toggle_bg = if hovered_toggle {
        Color::from_rgba8(245, 184, 76, 255)
    } else {
        amber()
    };
    fill_rounded_rect(
        pixmap, toggle_r.x, toggle_r.y, toggle_r.w, toggle_r.h, 20.0, toggle_bg,
    );
    if ui.is_playing() {
        draw_icon_pause(
            pixmap,
            toggle_r.x + toggle_r.w * 0.5,
            toggle_r.y + toggle_r.h * 0.5,
            bg_chassis(),
        );
    } else {
        draw_icon_play(
            pixmap,
            toggle_r.x + toggle_r.w * 0.5 + 1.5,
            toggle_r.y + toggle_r.h * 0.5,
            bg_chassis(),
        );
    }
    ui.hits.push((toggle_r, HitTarget::Toggle));

    draw_button_bg(pixmap, ui, next_r, false);
    draw_icon_next(
        pixmap,
        next_r.x + next_r.w * 0.5,
        next_r.y + next_r.h * 0.5,
        text_main(),
    );
    ui.hits.push((next_r, HitTarget::Next));

    let mode = ui
        .status
        .as_ref()
        .map(|s| s.mode)
        .unwrap_or(PlayMode::Sequential);
    draw_button(
        pixmap,
        fonts,
        ui,
        mode_r,
        mode.label_zh(),
        mode == PlayMode::Shuffle,
    );
    ui.hits.push((mode_r, HitTarget::Mode));

    let radio_on = ui.status.as_ref().is_some_and(|s| s.radio.enabled);
    draw_button(pixmap, fonts, ui, radio_r, "电台", radio_on);
    ui.hits.push((radio_r, HitTarget::Radio));

    // 5. Volume Slider Bar
    let vol_y = y + 194.0;
    let vol = ui.status.as_ref().map(|s| s.volume).unwrap_or(80);
    fonts.draw_text(pixmap, "音量", x, vol_y + 3.0, 12.0, text_muted(), false);

    let vbar_x = x + 38.0;
    let vbar_w = (w - 92.0).max(80.0);
    let vbar_hit = RectF {
        x: vbar_x,
        y: vol_y - 6.0,
        w: vbar_w,
        h: 18.0,
    };
    ui.hits.push((vbar_hit, HitTarget::VolumeBar(vbar_hit)));
    fill_rounded_rect(pixmap, vbar_x, vol_y, vbar_w, 6.0, 3.0, bg_panel());
    let vfill = vbar_w * (vol as f32 / 150.0).clamp(0.0, 1.0);
    if vfill > 1.0 {
        fill_rounded_rect(pixmap, vbar_x, vol_y, vfill, 6.0, 3.0, brass());
    }
    fill_circle(pixmap, vbar_x + vfill, vol_y + 3.0, 5.0, amber());

    let vol_lbl = format!("{vol}%");
    fonts.draw_text(
        pixmap,
        &vol_lbl,
        vbar_x + vbar_w + 10.0,
        vol_y + 3.0,
        11.5,
        text_main(),
        false,
    );
}

fn draw_queue_panel(
    pixmap: &mut Pixmap,
    fonts: &FontSet,
    ui: &mut UiState,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
) {
    fill_rounded_rect(pixmap, x, y, w, h, 14.0, bg_deck());
    stroke_rounded_rect(pixmap, x, y, w, h, 14.0, border_subtle(), 1.0);

    // Header
    let hdr = format!("候选播放列表 ({})", ui.queue.len());
    fonts.draw_text(pixmap, &hdr, x + 16.0, y + 20.0, 13.0, text_main(), true);

    let clear_r = RectF {
        x: x + w - 66.0,
        y: y + 8.0,
        w: 52.0,
        h: 24.0,
    };
    draw_button(pixmap, fonts, ui, clear_r, "清空", false);
    ui.hits.push((clear_r, HitTarget::ClearQueue));

    draw_line(
        pixmap,
        x + 12.0,
        y + 36.0,
        x + w - 12.0,
        y + 36.0,
        border_subtle(),
        1.0,
    );

    let list_y = y + 40.0;
    let list_h = (h - 48.0).max(20.0);
    let row_h = 34.0;

    if ui.queue.is_empty() {
        fonts.draw_text(
            pixmap,
            "列表为空 — 等待 AI 调用 ybcm add / ybcm play / ybcm radio",
            x + 16.0,
            list_y + 24.0,
            12.5,
            text_dim(),
            false,
        );
        return;
    }

    let max_scroll = ((ui.queue.len() as f32 * row_h) - list_h).max(0.0);
    ui.queue_scroll = ui.queue_scroll.clamp(0.0, max_scroll);
    let cur_idx = ui.status.as_ref().and_then(|s| s.current_index);

    for (idx, track) in ui.queue.iter().enumerate() {
        let ry = list_y + idx as f32 * row_h - ui.queue_scroll;
        if ry + row_h < list_y || ry > list_y + list_h - 4.0 {
            continue;
        }
        let row_rect = RectF {
            x: x + 10.0,
            y: ry,
            w: w - 20.0,
            h: row_h - 2.0,
        };
        let is_cur = cur_idx == Some(idx);
        let is_hover = row_rect.contains(ui.hover_pos.0, ui.hover_pos.1);

        if is_cur {
            fill_rounded_rect(
                pixmap,
                row_rect.x,
                row_rect.y,
                row_rect.w,
                row_rect.h,
                7.0,
                amber_soft(),
            );
            fill_rounded_rect(
                pixmap,
                row_rect.x,
                row_rect.y + 5.0,
                3.0,
                row_rect.h - 10.0,
                1.5,
                amber(),
            );
        } else if is_hover {
            fill_rounded_rect(
                pixmap,
                row_rect.x,
                row_rect.y,
                row_rect.w,
                row_rect.h,
                7.0,
                bg_panel(),
            );
        }

        let cy = row_rect.y + row_rect.h * 0.5;
        let idx_lbl = if is_cur {
            "▶".to_string()
        } else {
            format!("{:02}", idx + 1)
        };
        fonts.draw_text(
            pixmap,
            &idx_lbl,
            row_rect.x + 10.0,
            cy,
            11.5,
            if is_cur { amber() } else { text_dim() },
            is_cur,
        );

        let (src_lbl, src_col) = match track.source {
            Source::Youtube => ("YT", yt_red()),
            Source::Bilibili => ("BILI", bili_pink()),
            Source::Direct => ("URL", brass()),
        };
        fill_rounded_rect(
            pixmap,
            row_rect.x + 36.0,
            cy - 8.0,
            34.0,
            16.0,
            4.0,
            src_col,
        );
        fonts.draw_text(
            pixmap,
            src_lbl,
            row_rect.x + 41.0,
            cy,
            9.5,
            text_main(),
            true,
        );

        let dur = track.format_duration();
        let dur_w = fonts.measure(&dur, 11.5, false);
        let title_x = row_rect.x + 80.0;
        let title_max = (row_rect.w - 92.0 - dur_w - 12.0).max(60.0);
        let display_line = format!("{}  —  {}", track.title, track.artist);
        fonts.draw_text_ellipsized(
            pixmap,
            &display_line,
            title_x,
            cy,
            title_max,
            12.5,
            if is_cur { text_main() } else { text_muted() },
            is_cur,
        );

        fonts.draw_text(
            pixmap,
            &dur,
            row_rect.x + row_rect.w - dur_w - 10.0,
            cy,
            11.5,
            text_dim(),
            false,
        );

        ui.hits.push((row_rect, HitTarget::QueueRow(idx)));
    }
}

fn draw_button_bg(pixmap: &mut Pixmap, ui: &UiState, r: RectF, active: bool) {
    let hovered = r.contains(ui.hover_pos.0, ui.hover_pos.1);
    let bg = if active {
        amber_soft()
    } else if hovered {
        Color::from_rgba8(52, 48, 62, 255)
    } else {
        bg_panel()
    };
    fill_rounded_rect(pixmap, r.x, r.y, r.w, r.h, 8.0, bg);
    stroke_rounded_rect(
        pixmap,
        r.x,
        r.y,
        r.w,
        r.h,
        8.0,
        if active { amber() } else { border_subtle() },
        1.0,
    );
}

fn draw_icon_play(pixmap: &mut Pixmap, cx: f32, cy: f32, color: Color) {
    let mut pb = PathBuilder::new();
    pb.move_to(cx - 5.5, cy - 7.0);
    pb.line_to(cx + 6.5, cy);
    pb.line_to(cx - 5.5, cy + 7.0);
    pb.close();
    if let Some(path) = pb.finish() {
        let mut paint = Paint::default();
        paint.set_color(color);
        paint.anti_alias = true;
        pixmap.fill_path(
            &path,
            &paint,
            FillRule::Winding,
            Transform::identity(),
            None,
        );
    }
}

fn draw_icon_pause(pixmap: &mut Pixmap, cx: f32, cy: f32, color: Color) {
    fill_rounded_rect(pixmap, cx - 5.5, cy - 6.5, 3.8, 13.0, 1.2, color);
    fill_rounded_rect(pixmap, cx + 1.7, cy - 6.5, 3.8, 13.0, 1.2, color);
}

fn draw_icon_prev(pixmap: &mut Pixmap, cx: f32, cy: f32, color: Color) {
    fill_rounded_rect(pixmap, cx - 6.5, cy - 5.5, 2.2, 11.0, 1.0, color);
    let mut pb = PathBuilder::new();
    pb.move_to(cx + 5.5, cy - 5.5);
    pb.line_to(cx - 3.5, cy);
    pb.line_to(cx + 5.5, cy + 5.5);
    pb.close();
    if let Some(path) = pb.finish() {
        let mut paint = Paint::default();
        paint.set_color(color);
        paint.anti_alias = true;
        pixmap.fill_path(
            &path,
            &paint,
            FillRule::Winding,
            Transform::identity(),
            None,
        );
    }
}

fn draw_icon_next(pixmap: &mut Pixmap, cx: f32, cy: f32, color: Color) {
    let mut pb = PathBuilder::new();
    pb.move_to(cx - 5.5, cy - 5.5);
    pb.line_to(cx + 3.5, cy);
    pb.line_to(cx - 5.5, cy + 5.5);
    pb.close();
    if let Some(path) = pb.finish() {
        let mut paint = Paint::default();
        paint.set_color(color);
        paint.anti_alias = true;
        pixmap.fill_path(
            &path,
            &paint,
            FillRule::Winding,
            Transform::identity(),
            None,
        );
    }
    fill_rounded_rect(pixmap, cx + 4.3, cy - 5.5, 2.2, 11.0, 1.0, color);
}

fn draw_button(
    pixmap: &mut Pixmap,
    fonts: &FontSet,
    ui: &UiState,
    r: RectF,
    label: &str,
    active: bool,
) {
    let hovered = r.contains(ui.hover_pos.0, ui.hover_pos.1);
    let bg = if active {
        amber_soft()
    } else if hovered {
        Color::from_rgba8(52, 48, 62, 255)
    } else {
        bg_panel()
    };
    fill_rounded_rect(pixmap, r.x, r.y, r.w, r.h, 8.0, bg);
    stroke_rounded_rect(
        pixmap,
        r.x,
        r.y,
        r.w,
        r.h,
        8.0,
        if active { amber() } else { border_subtle() },
        1.0,
    );
    let tw = fonts.measure(label, 12.5, active);
    let tx = r.x + (r.w - tw) * 0.5;
    fonts.draw_text(
        pixmap,
        label,
        tx,
        r.y + r.h * 0.5,
        12.5,
        if active { amber() } else { text_main() },
        active,
    );
}

fn progress_ratio(status: Option<&StatusSnapshot>) -> f32 {
    let Some(s) = status else { return 0.0 };
    match (s.position_sec, s.duration_sec) {
        (Some(p), Some(d)) if d > 0.1 => (p / d).clamp(0.0, 1.0) as f32,
        _ => 0.0,
    }
}

fn rounded_rect_path(x: f32, y: f32, w: f32, h: f32, r: f32) -> Option<tiny_skia::Path> {
    let r = r.min(w * 0.5).min(h * 0.5);
    let mut pb = PathBuilder::new();
    pb.move_to(x + r, y);
    pb.line_to(x + w - r, y);
    pb.quad_to(x + w, y, x + w, y + r);
    pb.line_to(x + w, y + h - r);
    pb.quad_to(x + w, y + h, x + w - r, y + h);
    pb.line_to(x + r, y + h);
    pb.quad_to(x, y + h, x, y + h - r);
    pb.line_to(x, y + r);
    pb.quad_to(x, y, x + r, y);
    pb.close();
    pb.finish()
}

fn fill_rounded_rect(pixmap: &mut Pixmap, x: f32, y: f32, w: f32, h: f32, r: f32, color: Color) {
    let Some(path) = rounded_rect_path(x, y, w, h, r) else {
        return;
    };
    let mut paint = Paint::default();
    paint.set_color(color);
    paint.anti_alias = true;
    pixmap.fill_path(
        &path,
        &paint,
        FillRule::Winding,
        Transform::identity(),
        None,
    );
}

#[allow(clippy::too_many_arguments)]
fn stroke_rounded_rect(
    pixmap: &mut Pixmap,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    r: f32,
    color: Color,
    width: f32,
) {
    let Some(path) = rounded_rect_path(x, y, w, h, r) else {
        return;
    };
    let mut paint = Paint::default();
    paint.set_color(color);
    paint.anti_alias = true;
    let stroke = Stroke {
        width,
        ..Stroke::default()
    };
    pixmap.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
}

fn fill_circle(pixmap: &mut Pixmap, cx: f32, cy: f32, r: f32, color: Color) {
    let Some(path) = PathBuilder::from_circle(cx, cy, r) else {
        return;
    };
    let mut paint = Paint::default();
    paint.set_color(color);
    paint.anti_alias = true;
    pixmap.fill_path(
        &path,
        &paint,
        FillRule::Winding,
        Transform::identity(),
        None,
    );
}

fn stroke_circle(pixmap: &mut Pixmap, cx: f32, cy: f32, r: f32, color: Color, width: f32) {
    let Some(path) = PathBuilder::from_circle(cx, cy, r) else {
        return;
    };
    let mut paint = Paint::default();
    paint.set_color(color);
    paint.anti_alias = true;
    let stroke = Stroke {
        width,
        ..Stroke::default()
    };
    pixmap.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
}

fn draw_line(pixmap: &mut Pixmap, x0: f32, y0: f32, x1: f32, y1: f32, color: Color, width: f32) {
    let mut pb = PathBuilder::new();
    pb.move_to(x0, y0);
    pb.line_to(x1, y1);
    let Some(path) = pb.finish() else { return };
    let mut paint = Paint::default();
    paint.set_color(color);
    paint.anti_alias = true;
    let stroke = Stroke {
        width,
        line_cap: LineCap::Round,
        ..Stroke::default()
    };
    pixmap.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
}

#[allow(dead_code)]
fn _keep_rect_import(_: Rect) {}
