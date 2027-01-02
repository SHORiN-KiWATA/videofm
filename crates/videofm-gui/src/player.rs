//! 主界面。

use cpui::{Align, BoxShadow, CursorIcon, IconName, Key, Motion, Rect, Side, Ui, accesskit::Role};
use videofm_core::protocol::{Mode, Playback, Request};
use videofm_core::{Source, Track, format_time};

use crate::draw::{self, Glyph};
use crate::look::{BILIBILI, BLACK, WHITE, YOUTUBE};
use crate::save::{CoverAction, cover_menu};
use crate::{Gui, HOLD, IconButton, MAX_CONTENT, Panel, activated, knob};

const VINYL: f32 = 204.0;
const MAX_VINYL: f32 = 340.0;
/// 唱片转一圈的秒数。
const TURN: f64 = 14.0;

/// 除了封面之外，其余内容一共占的高度。
const REST_HEIGHT: f32 = 344.0;

/// 随窗口大小变化的尺寸。
#[derive(Clone, Copy)]
struct Frame {
    /// 标题、频谱和进度条的宽度。
    width: f32,
    /// 两排按钮的宽度，左右比进度条缩进一些。
    buttons: f32,
    /// 留给封面或唱片的高度。
    art: f32,
}

impl Frame {
    fn new((w, h): (f32, f32)) -> Self {
        let width = (w - 44.0).clamp(0.0, MAX_CONTENT);
        Self {
            width,
            buttons: (width - 56.0).clamp(268.0, 340.0),
            art: (h - REST_HEIGHT).clamp(100.0, width * 9.0 / 16.0 + 4.0),
        }
    }
}

impl Gui {
    pub(crate) fn player(&mut self, ui: &mut Ui<'_>) {
        let track = self.status().track.clone();
        let mut action = None;
        let frame = Frame::new(ui.window_size());
        ui.column()
            .absolute()
            .inset(0)
            .items_center()
            .children(|ui| {
                self.drag_strip(ui);
                let content = ui.column().w_fill().h_fill().items_center();
                content.justify_center().pb(20).children(|ui| {
                    let show_cover = self.status().settings.show_cover;
                    let art = ui.column().size(frame.width, frame.art).center();
                    art.children(|ui| {
                        if show_cover {
                            action = self.cover(ui, frame);
                        } else {
                            let side = frame.art.min(MAX_VINYL);
                            ui.stack().size(side, side).children(|ui| {
                                self.vinyl(ui, side);
                                if let Some(track) = &track {
                                    ui.row().absolute().inset(0).children(|ui| {
                                        action = self.cover_button(ui, track, (side, side), 56.0);
                                    });
                                }
                            });
                        }
                    });
                    self.titles(ui, frame);
                    self.spectrum(ui, frame);
                    self.actions(ui, frame);
                    self.progress(ui, frame);
                    self.transport(ui, frame);
                });
            });
        if let (Some(track), Some(action)) = (track, action) {
            self.cover_action(ui, &track, action);
        }
    }

    fn drag_strip(&mut self, ui: &mut Ui<'_>) {
        let timer = self.status().timer;
        let accent = self.look.accent;
        ui.row()
            .w_fill()
            .h(24)
            .px(14)
            .justify_end()
            .drag_window()
            .children(|ui| {
                if let Some((left, _)) = timer {
                    let pill = ui
                        .row()
                        .h(18)
                        .px(8)
                        .rounded_full()
                        .hover(|s| s.bg(self.look.fill));
                    let (_, pill) = pill.children_with_response(|ui| {
                        ui.text(format_time(left))
                            .text_size(12)
                            .tabular_nums(true)
                            .text_color(accent);
                    });
                    if pill.clicked() {
                        self.open(Panel::Timer);
                    }
                }
            });
    }

    fn cover(&mut self, ui: &mut Ui<'_>, frame: Frame) -> Option<CoverAction> {
        let mut action = None;
        let (look, tint) = (self.look, self.tint);
        let source = self.status().track.as_ref().map(|t| t.source);
        let cover = self.current_cover();
        let room = (frame.width, frame.art - 4.0);
        let (w, h) = fit(cover.as_ref().map_or((16, 9), |c| c.bitmap.size()), room);
        let motion = Motion::new(0.36).cubic_bezier(0.22, 1.0, 0.36, 1.0);
        // 只在换封面时过渡比例，拖动窗口时要立刻跟上
        let ratio = ui.animate_with("cover-ratio", w / h, motion);
        let w = (room.0.min(room.1 * ratio)).round();
        let h = (w / ratio).round();
        let shadow = BoxShadow::new(30, tint.mix(BLACK, 0.5).alpha(look.shade.a))
            .offset(0, 16)
            .spread(-14);
        let mut frame = ui.stack().size(w, h).rounded(14).bg(look.card);
        if cover.is_some() {
            frame = frame.box_shadow(shadow);
        }
        frame.overflow_hidden().children(|ui| {
            match &cover {
                Some(cover) => {
                    ui.image(&cover.bitmap).size(w, h);
                }
                None => {
                    ui.column().fill().center().children(|ui| {
                        ui.canvas(64, 64).paint(|p| draw::emblem(p, &look));
                    });
                }
            }
            if let Some(source) = source {
                let dot = match source {
                    _ if self.status().offline().is_some() => WHITE.alpha(0.5),
                    Source::Bilibili | Source::BiliLive => BILIBILI,
                    Source::Youtube => YOUTUBE,
                };
                let tag = ui.row().absolute().right(10).bottom(10).h(22).px(9).gap(6);
                tag.rounded_full()
                    .bg(cpui::Color::hex(0x0c0e12).alpha(0.58))
                    .children(|ui| {
                        ui.row().size(6, 6).rounded_full().bg(dot).children(|_| {});
                        let label = match self.status().offline() {
                            Some(offline) => format!("{} · {offline}", source.label()),
                            None => source.label().to_owned(),
                        };
                        ui.text(label).text_size(12).font_medium().text_color(WHITE);
                    });
            }
            if let Some(track) = self.status().track.clone() {
                ui.row().absolute().inset(0).children(|ui| {
                    action = self.cover_button(ui, &track, (w, h), 56.0);
                });
            }
        });
        action
    }

    fn vinyl(&mut self, ui: &mut Ui<'_>, side: f32) {
        // 取一下封面，盘心要用它的颜色
        let covered = self.current_cover().is_some();
        let look = self.look;
        let tint = if covered { self.tint } else { look.accent };
        let playing = self.status().playback == Playback::Playing;
        let live = self.status().track.as_ref().is_some_and(Track::is_live);
        let ratio = match live {
            true => 0.0,
            false => (self.position / self.status().duration.max(1.0)).clamp(0.0, 1.0) as f32,
        };
        let target = if playing { -1.0 + ratio * 24.0 } else { -14.0 };
        let motion = Motion::new(0.62).cubic_bezier(0.22, 1.0, 0.36, 1.0);
        let arm = ui.animate_with("arm", target / 40.0, motion) * 40.0;
        let turned = (self.position / TURN).fract() as f32 * 360.0;
        let disc = ui.stack().size(side, side).scale(side / VINYL);
        disc.children(|ui| {
            let ui_stack = ui.stack().absolute().top(0).left(0).size(VINYL, VINYL);
            ui_stack.children(|ui| {
                let shadow = BoxShadow::new(30, look.shade).offset(0, 16).spread(-10);
                let round = ui
                    .row()
                    .absolute()
                    .inset(4)
                    .rounded_full()
                    .box_shadow(shadow);
                round.children(|_| {});
                ui.row().absolute().inset(0).children(|ui| {
                    ui.canvas(VINYL, VINYL)
                        .pointer_events_none()
                        .paint(draw::record);
                });
                ui.row().absolute().inset(65).children(|ui| {
                    let side = VINYL - 130.0;
                    let label = ui.canvas(side, side).pointer_events_none();
                    label.paint(|p| draw::label(p, tint, turned));
                });
                ui.row().absolute().top(0).right(0).children(|ui| {
                    let canvas = ui.canvas(90, 130).pointer_events_none();
                    canvas.paint(|p| draw::arm(p, arm, look.accent));
                });
            });
        });
    }

    fn titles(&mut self, ui: &mut Ui<'_>, frame: Frame) {
        let status = self.status();
        let loading = status.playback == Playback::Loading;
        let (title, artist) = match (&status.track, &status.mode) {
            (None, Mode::Fm { query }) if loading => {
                (format!("正在搜索“{query}”"), "请稍候".to_owned())
            }
            (None, _) => (
                "暂无播放内容".into(),
                "搜索关键词，或点击播放收听推荐".into(),
            ),
            (Some(t), _) if loading => (t.title.clone(), "正在加载…".into()),
            (Some(t), _) => match &status.part {
                Some(part) => {
                    let (number, count) = (part.number, part.count);
                    let about = format!("第 {number}/{count} 集 · {}", part.title);
                    (t.title.clone(), about)
                }
                None => match &status.collection {
                    Some(place) => {
                        let (number, count) = (place.number, place.count);
                        let about = format!("{} · 合集 {number}/{count}", t.artist);
                        (t.title.clone(), about)
                    }
                    None => (t.title.clone(), t.artist.clone()),
                },
            },
        };
        let mode = match &status.collection {
            Some(place) => format!("合集：{}", place.title),
            None => self.describe_mode(),
        };
        ui.column().w(frame.width).mt(20).gap(2).children(|ui| {
            let line = ui
                .text(&title)
                .text_size(16)
                .line_height(24)
                .font_semibold()
                .w_fill();
            let line = line.truncate().text_align(Align::Center).response();
            ui.tooltip(&line, format_args!("{title}\n{mode}"));
            let line = ui
                .text(&artist)
                .text_size(14)
                .line_height(20)
                .muted()
                .w_fill();
            line.truncate().text_align(Align::Center);
        });
    }

    fn spectrum(&mut self, ui: &mut Ui<'_>, frame: Frame) {
        let now = ui.elapsed();
        let dt = self
            .drawn_at
            .map_or(0.0, |last| now.saturating_sub(last).as_secs_f32())
            .min(0.1);
        self.drawn_at = Some(now);
        let playing = self.status().playback == Playback::Playing;
        let moving = self.bars.ease(&self.levels, playing, dt);
        // 播放时每来一份数据就会重画，停下后自己画到落平为止
        if moving && !playing {
            ui.request_repaint_after(std::time::Duration::from_millis(30));
        }
        let accent = self.look.accent;
        ui.row().mt(18).children(|ui| {
            let canvas = ui.canvas(frame.width, 48).pointer_events_none();
            canvas.paint(|p| self.bars.paint(p, accent));
        });
    }

    fn actions(&mut self, ui: &mut Ui<'_>, frame: Frame) {
        let look = self.look;
        let has_track = self.status().track.is_some();
        let favorite = self.status().favorite;
        ui.row()
            .w(frame.buttons)
            .mt(18)
            .justify_between()
            .children(|ui| {
                let (glyph, label) = match favorite {
                    true => (Glyph::Heart, "取消收藏"),
                    false => (Glyph::Icon(IconName::Heart), "收藏"),
                };
                let mut heart = IconButton::new(&look, glyph, label);
                if favorite {
                    heart = heart.color(look.heart);
                }
                heart.enabled = has_track;
                let heart = heart.show(ui, &look);
                if activated(ui, &heart) && has_track {
                    self.send(Request::ToggleFavorite);
                }
                let glyph = Glyph::Icon(IconName::ThumbsDown);
                let mut dislike = IconButton::new(&look, glyph, "不感兴趣");
                dislike.enabled = has_track;
                let dislike = dislike.show(ui, &look);
                if activated(ui, &dislike)
                    && let Some(track) = &self.status().track
                {
                    let track = track.clone();
                    self.send(Request::SetDisliked { track, on: true });
                }
                let mut info = IconButton::new(&look, Glyph::Icon(IconName::Info), "视频信息");
                info.enabled = has_track;
                let info = info.show(ui, &look);
                if activated(ui, &info)
                    && let Some(track) = self.status().track.clone()
                {
                    self.show_info(track);
                }
                let history = IconButton::new(&look, Glyph::Icon(IconName::History), "播放历史");
                let history = history.show(ui, &look);
                if activated(ui, &history) {
                    self.open(Panel::History);
                }
                let search = IconButton::new(&look, Glyph::Icon(IconName::Search), "搜索");
                let search = search.show(ui, &look);
                if activated(ui, &search) {
                    self.open(Panel::Search);
                }
                self.menu(ui);
            });
    }

    fn menu(&mut self, ui: &mut Ui<'_>) {
        let more = IconButton::new(&self.look, Glyph::MenuDots, "更多").show(ui, &self.look);
        let timer = self.status().timer;
        let status = self.status();
        let track = status.track.clone();
        let (mut chosen, mut action) = (None, None);
        ui.dropdown_menu(&more)
            .side(Side::Top)
            .align(Align::End)
            .children(|ui| {
                if let Some(track) = &track {
                    action = cover_menu(ui, status, track);
                    ui.menu_separator();
                }
                if ui.menu_item("不感兴趣列表").icon(IconName::Ban).clicked() {
                    chosen = Some(Panel::Disliked);
                }
                let mut item = ui.menu_item("定时暂停").icon(IconName::Timer);
                if let Some((left, _)) = timer {
                    item = item.description(format_time(left));
                }
                if item.clicked() {
                    chosen = Some(Panel::Timer);
                }
                if ui.menu_item("设置").icon(IconName::Settings).clicked() {
                    chosen = Some(Panel::Settings);
                }
                if ui.menu_item("关于").icon(IconName::Info).clicked() {
                    chosen = Some(Panel::About);
                }
            });
        if let Some(panel) = chosen {
            self.open(panel);
        }
        if let (Some(track), Some(action)) = (track, action) {
            self.cover_action(ui, &track, action);
        }
    }

    fn progress(&mut self, ui: &mut Ui<'_>, frame: Frame) {
        let look = self.look;
        if self.status().track.as_ref().is_some_and(Track::is_live) {
            self.live_progress(ui, frame);
            return;
        }
        let duration = self.status().duration;
        let position = self
            .seeking
            .unwrap_or(self.position)
            .clamp(0.0, duration.max(0.0));
        let ratio = if duration > 0.0 {
            (position / duration) as f32
        } else {
            0.0
        };
        ui.row().w(frame.width).mt(8).gap(10).children(|ui| {
            // 一小时以上的要宽一些，左右留一样宽，滑轨才居中
            let side = if duration >= 3600.0 { 48 } else { 36 };
            let time = |ui: &mut Ui<'_>, seconds: f64, align| {
                let text = ui.text(format_time(seconds as u32)).text_size(12).muted();
                text.tabular_nums(true).w(side).text_align(align);
            };
            time(ui, position, Align::Start);
            let width = frame.width - 20.0 - 2.0 * side as f32;
            let canvas = ui
                .canvas(width, 24)
                .keys(&[Key::Left, Key::Right])
                .rounded(12);
            let canvas = canvas.aria_role(Role::Slider).aria_label("播放进度");
            let track = canvas.aria_range(position, 0.0, duration).paint(|p| {
                let r = p.response();
                p.rounded(Rect::new(0.0, 9.5, width, 5.0), 2.5, look.rail);
                let x = (width * ratio * 4.0).round() / 4.0;
                if x >= 1.0 {
                    p.rounded(Rect::new(0.0, 9.5, x.max(5.0), 5.0), 2.5, look.accent);
                }
                if r.hovered() || r.pressed() || r.focus_ring() > 0.0 {
                    knob(
                        p,
                        x.clamp(7.0, width - 7.0),
                        12.0,
                        if r.pressed() { 8.0 } else { 7.0 },
                    );
                }
            });
            time(ui, duration, Align::End);
            if track.hovered() {
                ui.set_cursor(CursorIcon::Pointer);
            }
            let mut target = None;
            if track.pressed() {
                if let Some((x, _)) = ui.pointer() {
                    let at = ((x - track.rect().x) / width).clamp(0.0, 1.0);
                    self.seeking = Some(f64::from(at) * duration);
                }
            } else {
                target = self.seeking.take();
            }
            for (key, step) in [(Key::Left, -5.0), (Key::Right, 5.0)] {
                if ui.key_pressed_on(&track, key) {
                    target = Some((position + step).clamp(0.0, duration));
                }
            }
            if let Some(seconds) = target
                && self.status().track.is_some()
            {
                self.position = seconds;
                self.position_held = Some(ui.elapsed() + HOLD);
                self.send(Request::Seek { seconds });
            }
        });
    }

    /// 直播没有进度，只显示状态和已经听了多久。
    fn live_progress(&mut self, ui: &mut Ui<'_>, frame: Frame) {
        let look = self.look;
        let status = self.status();
        let on = status.playback == Playback::Playing || status.video.is_some();
        let (text, color) = match (on, status.playback) {
            (true, _) => ("直播中", look.accent),
            (_, Playback::Loading) => ("正在连接直播…", look.dim),
            _ => (status.offline().unwrap_or("直播已暂停"), look.dim),
        };
        let heard = (self.position >= 1.0).then(|| format_time(self.position as u32));
        let row = ui.row().w(frame.width).h(24).mt(8).gap(8);
        row.items_center().justify_center().children(|ui| {
            ui.row()
                .size(7, 7)
                .rounded_full()
                .bg(color)
                .children(|_| {});
            ui.text(text).text_size(12).text_color(color);
            if let Some(heard) = heard {
                let heard = ui.text(format_args!("已听 {heard}")).text_size(12).muted();
                heard.tabular_nums(true);
            }
        });
    }

    fn transport(&mut self, ui: &mut Ui<'_>, frame: Frame) {
        let look = self.look;
        ui.row()
            .w(frame.buttons)
            .mt(16)
            .justify_between()
            .children(|ui| {
                let list = IconButton::new(&look, Glyph::Icon(IconName::List), "播放列表");
                let list = list.show(ui, &look);
                if activated(ui, &list) {
                    self.open_library();
                }
                ui.row().gap(20).children(|ui| {
                    let big = |glyph, label| {
                        IconButton::new(&look, glyph, label)
                            .size(44.0, 24.0)
                            .color(look.ink)
                    };
                    let previous = big(Glyph::Previous, "上一首").show(ui, &look);
                    if activated(ui, &previous) {
                        self.send(Request::Prev);
                    }
                    self.play_button(ui);
                    let next = big(Glyph::Next, "下一首").show(ui, &look);
                    if activated(ui, &next) {
                        self.send(Request::Next);
                    }
                });
                self.volume(ui);
            });
    }

    fn play_button(&mut self, ui: &mut Ui<'_>) {
        let look = self.look;
        let (glyph, label) = match self.playing() {
            true => (Glyph::Pause, "暂停"),
            false => (Glyph::Play, "播放"),
        };
        let shadow = BoxShadow::new(18, look.accent.mix(BLACK, 0.55).alpha(0.5))
            .offset(0, 8)
            .spread(-8);
        let play = ui
            .row()
            .size(60, 60)
            .rounded_full()
            .box_shadow(shadow)
            .children(|ui| {
                let canvas = ui
                    .canvas(60, 60)
                    .keys(&[Key::Enter, Key::Space])
                    .rounded(30);
                canvas.aria_role(Role::Button).aria_label(label).paint(|p| {
                    let r = p.response();
                    let inset = if r.pressed() { 1.8 } else { 0.0 };
                    let side = 60.0 - inset * 2.0;
                    let light = if r.hovered() { 0.14 } else { 0.0 };
                    let area = Rect::new(inset, inset, side, side);
                    p.rounded(area, side / 2.0, look.accent.mix(WHITE, light));
                    // 三角的重心偏左，往右挪一点才居中
                    let x = if glyph == Glyph::Play { 17.8 } else { 17.0 };
                    draw::glyph(p, glyph, Rect::new(x, 17.0, 26.0, 26.0), look.on_accent);
                })
            });
        if play.hovered() {
            ui.set_cursor(CursorIcon::Pointer);
        }
        if activated(ui, &play) {
            self.send(Request::Toggle);
        }
    }

    fn volume(&mut self, ui: &mut Ui<'_>) {
        let look = self.look;
        let settings = &self.status().settings;
        let volume = if settings.muted { 0 } else { settings.volume };
        let shown = ui.animate("volume", if self.volume_open { 1.0 } else { 0.0 });
        let mut target = None;
        let (_, anchor) = ui.stack().size(40, 40).children_with_response(|ui| {
            let icon = match volume {
                0 => IconName::VolumeOff,
                1..=50 => IconName::Volume,
                _ => IconName::VolumeHigh,
            };
            let label = if volume == 0 {
                "取消静音"
            } else {
                "静音"
            };
            let mute = IconButton::new(&look, Glyph::Icon(icon), label).show(ui, &look);
            if activated(ui, &mute) {
                self.change_settings(ui, |s| {
                    if s.muted || s.volume == 0 {
                        s.muted = false;
                        s.volume = if s.volume == 0 { 75 } else { s.volume };
                    } else {
                        s.muted = true;
                    }
                });
            }
            if shown <= 0.0 {
                return;
            }
            // 下面留 6 像素接住指针，从图标移上来时不会断开
            let bridge = ui
                .column()
                .absolute()
                .bottom(40)
                .right(-2)
                .w(44)
                .pb(6)
                .opacity(shown);
            bridge.children(|ui| {
                let shadow = BoxShadow::new(30, BLACK.alpha(0.4))
                    .offset(0, 10)
                    .spread(-6);
                let card = ui
                    .column()
                    .w(44)
                    .pt(12)
                    .pb(14)
                    .gap(10)
                    .items_center()
                    .rounded(16);
                let card = card
                    .bg(look.card_solid)
                    .border(1, look.border)
                    .box_shadow(shadow);
                card.children(|ui| {
                    let text = ui.text(volume).text_size(12).line_height(12).muted();
                    text.tabular_nums(true);
                    let slider = ui.canvas(24, 106).keys(&[Key::Up, Key::Down]).rounded(12);
                    let slider = slider.aria_role(Role::Slider).aria_label("音量");
                    let slider = slider.aria_range(f64::from(volume), 0.0, 100.0).paint(|p| {
                        let h = 106.0;
                        let fill = h * f32::from(volume) / 100.0;
                        p.rounded(Rect::new(9.0, 0.0, 6.0, h), 3.0, look.rail);
                        if fill >= 1.0 {
                            let fill = fill.max(6.0);
                            p.rounded(Rect::new(9.0, h - fill, 6.0, fill), 3.0, look.accent);
                        }
                        let r = if p.response().pressed() { 8.0 } else { 7.0 };
                        knob(p, 12.0, (h - fill).clamp(7.0, h - 7.0), r);
                    });
                    if slider.pressed()
                        && let Some((_, y)) = ui.pointer()
                    {
                        let at = (slider.rect().y + 106.0 - y) / 106.0;
                        target = Some((at * 100.0).round() as i32);
                    }
                    for (key, step) in [(Key::Up, 5), (Key::Down, -5)] {
                        if ui.key_pressed_on(&slider, key) {
                            target = Some(i32::from(volume) + step);
                        }
                    }
                });
            });
        });
        let open = anchor.hovered() || anchor.pressed();
        if open != self.volume_open {
            self.volume_open = open;
            ui.request_repaint();
        }
        let scroll = ui.input().scroll;
        if anchor.hovered() && scroll != 0.0 {
            target = Some(i32::from(volume) + if scroll < 0.0 { 5 } else { -5 });
        }
        if let Some(target) = target {
            let target = target.clamp(0, 100) as u8;
            self.change_settings(ui, |s| (s.volume, s.muted) = (target, false));
        }
    }
}

/// 按封面本来的比例，放进给定的大小。
fn fit((w, h): (u32, u32), room: (f32, f32)) -> (f32, f32) {
    let (w, h) = (w.max(1) as f32, h.max(1) as f32);
    let k = (room.0 / w).min(room.1 / h);
    ((w * k).round(), (h * k).round())
}
