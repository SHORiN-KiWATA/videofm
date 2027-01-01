//! 各个面板。

use std::fmt::Display;

use cpui::{
    Align, Color, Container, CursorIcon, Font, IconName, Key, Rect, Sizing, Ui, accesskit::Role,
};
use ybfm_core::protocol::{Mode, Request, TrackId};
use ybfm_core::{EndBehavior, FavMode, FavScope, Favorite, Source, Theme, Track, format_time};

use crate::covers::Size;
use crate::draw::{self, Glyph};
use crate::look::{Look, WHITE};
use crate::{Gui, IconButton, Panel, activated, notify, system};

const CHANNELS: [(&str, &str); 6] = [
    ("日语流行", "日语流行"),
    ("Lo-Fi 专注", "lofi"),
    ("华语经典", "华语经典"),
    ("古风器乐", "古风"),
    ("夜间电子", "电子音乐"),
    ("安静钢琴", "钢琴"),
];

enum Row {
    Group { name: String, count: usize },
    Song(Favorite),
}

impl Gui {
    pub(crate) fn panel(&mut self, ui: &mut Ui<'_>, panel: Panel) {
        let title = match panel {
            Panel::Onboarding => return self.onboarding(ui),
            Panel::Search => "搜索随机 FM",
            Panel::Info => "视频信息",
            Panel::Favorites => "收藏列表",
            Panel::Settings => "设置",
            Panel::Timer => "定时",
            Panel::About => "关于",
        };
        let count = self.status().favorites.len();
        ui.row()
            .w_fill()
            .h(32)
            .px(12)
            .mb(14)
            .justify_between()
            .drag_window()
            .children(|ui| {
                ui.row().gap(6).children(|ui| {
                    ui.text(title).text_size(16).font_semibold();
                    if panel == Panel::Favorites && count > 0 {
                        ui.text(count).text_size(14).muted().tabular_nums(true);
                    }
                });
                let close = IconButton::new(&self.look, Glyph::Icon(IconName::Close), "关闭");
                let close = close.size(32.0, 16.0).show(ui, &self.look);
                if activated(ui, &close) {
                    self.close();
                }
            });
        match panel {
            Panel::Onboarding => {}
            Panel::Search => ui.column().fill().px(12).children(|ui| self.search(ui)),
            Panel::Info => self.info(ui),
            Panel::Favorites => self.favorites(ui),
            Panel::Settings => self.settings(ui),
            Panel::Timer => ui.column().fill().px(12).children(|ui| self.timer(ui)),
            Panel::About => self.about(ui),
        }
    }

    // ---- 首次引导 ----

    fn onboarding(&mut self, ui: &mut Ui<'_>) {
        let look = self.look;
        ui.column()
            .fill()
            .px(12)
            .pt(26)
            .pb(30)
            .items_center()
            .justify_between()
            .children(|ui| {
                ui.column().w_fill().items_center().children(|ui| {
                    ui.canvas(64, 64).paint(|p| draw::emblem(p, &look));
                    ui.row().mt(18).children(|ui| {
                        ui.text("选择你的音乐来源").text_size(22).font_semibold();
                    });
                    let copy = ui.column().w(280).mt(8);
                    copy.children(|ui| {
                        let text =
                            ui.text("支持多选。选好后输入关键词，即可直接开启随机 FM 播放。");
                        text.muted()
                            .w_fill()
                            .text_align(Align::Center)
                            .line_height(22);
                    });
                    ui.column().w_fill().mt(28).gap(10).children(|ui| {
                        self.source_card(ui, Source::Bilibili, "华语、ACG、翻唱");
                        self.source_card(ui, Source::Youtube, "全球曲库，需要安装 yt-dlp");
                    });
                });
                let settings = &self.status().settings;
                let ready = settings.bilibili || settings.youtube;
                if ui
                    .button("开始听歌")
                    .primary()
                    .large()
                    .disabled(!ready)
                    .clicked()
                {
                    let first = !self.status().settings.onboarded;
                    self.change_settings(ui, |s| s.onboarded = true);
                    self.close();
                    if first {
                        self.open(Panel::Search);
                    }
                }
            });
    }

    fn source_card(&mut self, ui: &mut Ui<'_>, source: Source, about: &str) {
        let look = self.look;
        let settings = &self.status().settings;
        let (mut on, name, color) = match source {
            Source::Bilibili => (settings.bilibili, "BILI", Color::hex(0xcc3b70)),
            Source::Youtube => (settings.youtube, "YT", Color::hex(0xd3322b)),
        };
        let background = if on { look.accent_soft } else { look.fill };
        let card = ui.row().w_fill().p(14).gap(12).rounded(14).bg(background);
        let (_, card) = card.children_with_response(|ui| {
            ui.row()
                .size(38, 38)
                .center()
                .rounded(10)
                .bg(color)
                .children(|ui| {
                    ui.text(name).text_size(12).font_bold().text_color(WHITE);
                });
            ui.column().w_fill().gap(1).children(|ui| {
                ui.text(source.label()).font_semibold();
                ui.text(about).text_size(12).muted();
            });
            if ui
                .checkbox(&mut on, "")
                .aria_label(source.label())
                .changed()
            {
                self.set_source(ui, source, on);
            }
        });
        if card.hovered() {
            ui.set_cursor(CursorIcon::Pointer);
        }
        if card.clicked() {
            self.set_source(ui, source, !on);
        }
    }

    fn set_source(&mut self, ui: &mut Ui<'_>, source: Source, on: bool) {
        let settings = &self.status().settings;
        let other = match source {
            Source::Bilibili => settings.youtube,
            Source::Youtube => settings.bilibili,
        };
        if !on && !other {
            notify(ui, "至少需要保留一个音源");
            return;
        }
        self.change_settings(ui, |s| match source {
            Source::Bilibili => s.bilibili = on,
            Source::Youtube => s.youtube = on,
        });
    }

    // ---- 搜索 ----

    fn search(&mut self, ui: &mut Ui<'_>) {
        let look = self.look;
        let mut start = None;
        let input = ui
            .text_input(&mut self.query)
            .icon(IconName::Search)
            .autofocus();
        let input = input
            .placeholder("输入歌名、歌手或氛围，回车开始")
            .aria_label("关键词")
            .w_fill();
        if input.submitted() {
            start = Some(self.query.clone());
        }
        ui.column().w_fill().mt(18).gap(8).children(|ui| {
            caption(ui, "快速频道");
            let current = match &self.status().mode {
                Mode::Fm { query } => query.clone(),
                Mode::Favorites { .. } => String::new(),
            };
            ui.grid_cols(3).w_fill().gap(8).children(|ui| {
                for (name, query) in CHANNELS {
                    let active = current == query;
                    if chip(ui, &look, name, active) {
                        start = Some(query.to_owned());
                    }
                }
            });
        });
        if let Some(query) = start {
            self.query.clone_from(&query);
            self.start_fm(&query);
        }
    }

    // ---- 视频信息 ----

    pub(crate) fn show_info(&mut self, track: Track) {
        let id = TrackId::from(&track);
        // 上次没取到的再取一次
        if !matches!(self.details.get(&id), Some(Ok(_))) {
            self.details.remove(&id);
            self.link().describe(id);
        }
        self.info = Some(track);
        self.open(Panel::Info);
    }

    fn info(&mut self, ui: &mut Ui<'_>) {
        let Some(track) = self.info.clone() else {
            return;
        };
        let look = self.look;
        let id = TrackId::from(&track);
        let keep = self.status().favorites.iter().any(|f| f.track.same(&track));
        let cover = self.covers().get(&track, Size::Large, keep);
        let (quality, description) = match self.details.get(&id) {
            Some(Ok(d)) if d.description.is_empty() => (d.quality.clone(), "暂无视频简介".into()),
            Some(Ok(d)) => (d.quality.clone(), d.description.clone()),
            Some(Err(e)) => ("未知".into(), format!("没有取到简介：{e}")),
            None => ("正在读取…".into(), "正在读取…".into()),
        };
        ui.scroll()
            .w_fill()
            .h_fill()
            .px(12)
            .pb(22)
            .gap(12)
            .children(|ui| {
                if let Some(cover) = cover {
                    let (w, h) = cover.bitmap.size();
                    let k = (356.0 / w as f32).min(200.0 / h as f32);
                    let (w, h) = (w as f32 * k, h as f32 * k);
                    ui.row().w_fill().justify_center().children(|ui| {
                        ui.stack()
                            .size(w, h)
                            .rounded(14)
                            .overflow_hidden()
                            .children(|ui| {
                                ui.image(&cover.bitmap).size(w, h);
                            });
                    });
                }
                card(ui, &look).children(|ui| {
                    let mut row = Rows::new(look);
                    row.show(ui, "标题", &track.title);
                    row.show(ui, "UP 主 / 频道", &track.artist);
                    row.show(ui, "来源平台", track.source.label());
                    row.show(ui, "音频流", &quality);
                    row.show(ui, "时长", format_time(track.duration));
                });
                caption(ui, "视频简介");
                card(ui, &look).py(12).children(|ui| {
                    ui.text(&description)
                        .muted()
                        .w_fill()
                        .line_height(23)
                        .selectable();
                });
                ui.row().w_fill().justify_center().gap(8).children(|ui| {
                    if ui.button("打开原视频").clicked()
                        && let Err(e) = system::open_url(&track.url)
                    {
                        notify(ui, &format!("无法打开浏览器：{e}"));
                    }
                    if ui.button("复制链接").clicked() {
                        ui.copy_text(&track.url);
                        notify(ui, "已复制视频链接");
                    }
                });
            });
    }

    // ---- 收藏列表 ----

    fn favorites(&mut self, ui: &mut Ui<'_>) {
        if self.status().favorites.is_empty() {
            ui.column().fill().pb(60).center().gap(4).children(|ui| {
                ui.text("还没有收藏歌曲").font_medium();
                ui.text("收藏后会自动按搜索关键词分组")
                    .text_size(12)
                    .muted();
            });
            return;
        }
        self.favorites_toolbar(ui);
        let mut rows: Vec<Row> = Vec::new();
        let favorites = self.status().favorites.clone();
        for (i, favorite) in favorites.iter().enumerate() {
            if i == 0 || favorites[i - 1].group != favorite.group {
                let count = favorites
                    .iter()
                    .filter(|f| f.group == favorite.group)
                    .count();
                rows.push(Row::Group {
                    name: favorite.group.clone(),
                    count,
                });
            }
            if !self.folded.contains(&favorite.group) {
                rows.push(Row::Song(favorite.clone()));
            }
        }
        let list = ui.list(rows.len()).estimated_row_height(54).fill();
        let list = list.row_key(|i| match &rows[i] {
            Row::Group { name, .. } => (name.clone(), None),
            Row::Song(f) => (String::new(), Some(TrackId::from(&f.track))),
        });
        list.show(|ui, i| match &rows[i] {
            Row::Group { name, count } => self.group_row(ui, name, *count),
            Row::Song(favorite) => self.song_row(ui, favorite),
        });
    }

    fn favorites_toolbar(&mut self, ui: &mut Ui<'_>) {
        let look = self.look;
        let tool = |icon, label| {
            let mut button = IconButton::new(&look, Glyph::Icon(icon), label).size(36.0, 16.0);
            (button.round, button.background) = (false, Some(look.fill));
            button
        };
        ui.row().w_fill().px(12).mb(10).gap(8).children(|ui| {
            if self.selecting {
                let total = self.status().favorites.len();
                let all = self.selected.len() == total;
                let label = if all { "取消全选" } else { "全选" };
                let select = tool(IconName::SquareCheck, label).show(ui, &look);
                if activated(ui, &select) {
                    let ids: Vec<_> = self
                        .status()
                        .favorites
                        .iter()
                        .map(|f| TrackId::from(&f.track))
                        .collect();
                    self.selected.clear();
                    if !all {
                        self.selected.extend(ids);
                    }
                }
            }
            if ui
                .button("播放全部")
                .primary()
                .icon(IconName::Play)
                .clicked()
            {
                self.play_favorites(None, None);
            }
            let looping = self.status().settings.fav_mode == FavMode::Loop;
            let (icon, label) = match looping {
                true => (IconName::Repeat, "列表循环"),
                false => (IconName::ArrowDown, "顺序播放"),
            };
            if ui.button(label).icon(icon).clicked() {
                let mode = if looping {
                    FavMode::Sequential
                } else {
                    FavMode::Loop
                };
                self.change_settings(ui, |s| s.fav_mode = mode);
            }
            ui.spacer();
            if self.selecting {
                let count = self.selected.len();
                let mut delete = tool(IconName::Trash, "删除选中项").color(look.danger);
                delete.enabled = count > 0;
                let delete = ui.stack().size(36, 36).children(|ui| {
                    let response = delete.show(ui, &look);
                    if count > 0 {
                        let badge = ui.row().absolute().top(-4).right(-4).h(16).min_w(16).px(4);
                        badge
                            .center()
                            .rounded_full()
                            .bg(look.danger_solid)
                            .children(|ui| {
                                let text = ui.text(count).text_size(10).line_height(16);
                                text.font_semibold().text_color(WHITE);
                            });
                    }
                    response
                });
                if activated(ui, &delete) && count > 0 {
                    let tracks = self.selected.drain().collect();
                    self.selecting = false;
                    self.send(Request::RemoveFavorites { tracks });
                    notify(ui, &format!("已删除 {count} 首收藏"));
                }
            }
            let (icon, label) = match self.selecting {
                true => (IconName::Close, "退出多选"),
                false => (IconName::SquareCheck, "多选"),
            };
            let select = tool(icon, label).show(ui, &look);
            if activated(ui, &select) {
                self.selecting = !self.selecting;
                self.selected.clear();
            }
        });
    }

    fn group_row(&mut self, ui: &mut Ui<'_>, name: &str, count: usize) {
        let look = self.look;
        let folded = self.folded.contains(name);
        let row = ui
            .row()
            .w_fill()
            .h(32)
            .px(6)
            .gap(6)
            .rounded(10)
            .hover(|s| s.bg(look.hover));
        let (_, row) = row.children_with_response(|ui| {
            let arrow = if folded {
                IconName::ChevronRight
            } else {
                IconName::ChevronDown
            };
            ui.canvas(14, 14).pointer_events_none().paint(|p| {
                p.icon(arrow, Rect::new(0.0, 0.0, 14.0, 14.0), look.dim);
            });
            let renaming = self.renaming.as_ref().is_some_and(|(from, _)| from == name);
            if renaming {
                self.rename_input(ui);
                return;
            }
            let label = ui.text(name).text_size(12).font_semibold().muted();
            label.truncate();
            ui.text(count).text_size(12).muted().tabular_nums(true);
            ui.spacer();
            let small = |glyph, label| IconButton::new(&look, glyph, label).size(28.0, 14.0);
            let play = small(Glyph::Play, "播放分组").show(ui, &look);
            if activated(ui, &play) {
                self.play_favorites(Some(name.to_owned()), None);
            }
            let rename = small(Glyph::Icon(IconName::Edit), "重命名分组").show(ui, &look);
            if activated(ui, &rename) {
                self.renaming = Some((name.to_owned(), name.to_owned()));
            }
        });
        if row.clicked() && !self.folded.remove(name) {
            self.folded.insert(name.to_owned());
        }
    }

    fn rename_input(&mut self, ui: &mut Ui<'_>) {
        let Some((_, text)) = &mut self.renaming else {
            return;
        };
        let input = ui
            .text_input(text)
            .aria_label("分组名称")
            .autofocus()
            .w(200);
        let input = input.response();
        if !input.submitted() && !input.lost_focus() {
            return;
        }
        if let Some((from, to)) = self.renaming.take() {
            let to = to.trim().to_owned();
            if !to.is_empty() && to != from {
                if self.folded.remove(&from) {
                    self.folded.insert(to.clone());
                }
                self.send(Request::RenameGroup { from, to });
            }
        }
    }

    fn song_row(&mut self, ui: &mut Ui<'_>, favorite: &Favorite) {
        let look = self.look;
        let track = &favorite.track;
        let id = TrackId::from(track);
        let status = self.status();
        let current = matches!(status.mode, Mode::Favorites { .. })
            && status.track.as_ref().is_some_and(|t| t.same(track));
        let cover = self.covers().get(track, Size::Thumb, true);
        let hovered = self.hovered_row.as_ref() == Some(&id);
        let mut background = Color::hex(0).alpha(0.0);
        if current {
            background = look.accent_soft;
        } else if hovered {
            background = look.hover;
        }
        let row = ui
            .row()
            .w_fill()
            .h(52)
            .mb(2)
            .px(10)
            .gap(12)
            .rounded(10)
            .bg(background);
        let (_, row) = row.children_with_response(|ui| {
            if self.selecting {
                let mut on = self.selected.contains(&id);
                if ui.checkbox(&mut on, "").aria_label(&track.title).changed() {
                    self.toggle_selected(&id);
                }
            }
            let thumb = ui
                .stack()
                .size(64, 36)
                .rounded(6)
                .overflow_hidden()
                .bg(look.fill);
            thumb.children(|ui| {
                if let Some(cover) = cover {
                    // 比例不同的铺满后裁掉多出来的
                    let (w, h) = cover.bitmap.size();
                    let k = (64.0 / w as f32).max(36.0 / h as f32);
                    let (w, h) = (w as f32 * k, h as f32 * k);
                    let fill = ui
                        .row()
                        .absolute()
                        .left((64.0 - w) / 2.0)
                        .top((36.0 - h) / 2.0);
                    fill.children(|ui| {
                        ui.image(&cover.bitmap).size(w, h);
                    });
                }
            });
            ui.column().w_fill().children(|ui| {
                let title = ui.text(&track.title).line_height(20).font_medium().w_fill();
                title.truncate();
                let (source, time) = (track.source.label(), format_time(track.duration));
                let about = ui.text(format_args!("{} · {source} · {time}", track.artist));
                about
                    .text_size(12)
                    .line_height(17)
                    .muted()
                    .w_fill()
                    .truncate();
            });
            if hovered && !self.selecting {
                ui.row().gap(2).children(|ui| {
                    let small = |icon, label| {
                        IconButton::new(&look, Glyph::Icon(icon), label).size(28.0, 16.0)
                    };
                    let info = small(IconName::Info, "视频信息").show(ui, &look);
                    if activated(ui, &info) {
                        self.show_info(track.clone());
                    }
                    let mut remove = small(IconName::Close, "移出收藏");
                    remove.lit = look.danger;
                    let remove = remove.show(ui, &look);
                    if activated(ui, &remove) {
                        self.send(Request::RemoveFavorites {
                            tracks: vec![id.clone()],
                        });
                        notify(ui, "已移出收藏");
                    }
                });
            }
        });
        if row.hovered() != hovered {
            self.hovered_row = row.hovered().then(|| id.clone());
            ui.request_repaint();
        }
        if row.hovered() {
            ui.set_cursor(CursorIcon::Pointer);
        }
        if row.secondary_clicked() {
            self.selecting = true;
            self.toggle_selected(&id);
        } else if row.clicked() && self.selecting {
            self.toggle_selected(&id);
        } else if row.clicked() {
            let group = match self.status().settings.fav_scope {
                FavScope::Group => Some(favorite.group.clone()),
                FavScope::All => None,
            };
            self.play_favorites(group, Some(id));
        }
    }

    fn toggle_selected(&mut self, id: &TrackId) {
        if !self.selected.remove(id) {
            self.selected.insert(id.clone());
        }
    }

    fn play_favorites(&mut self, group: Option<String>, track: Option<TrackId>) {
        self.send(Request::PlayFavorites { group, track });
        self.close();
    }

    // ---- 设置 ----

    fn settings(&mut self, ui: &mut Ui<'_>) {
        let look = self.look;
        let mut s = self.status().settings.clone();
        let before = s.clone();
        ui.scroll()
            .w_fill()
            .h_fill()
            .px(12)
            .pb(22)
            .gap(16)
            .children(|ui| {
                section(ui, &look, "音源", |ui, rows| {
                    for source in [Source::Bilibili, Source::Youtube] {
                        let tip = "用于关键词搜索和随机 FM，至少保留一个音源。";
                        rows.setting(ui, source.label(), tip, |ui| {
                            let on = match source {
                                Source::Bilibili => &mut s.bilibili,
                                Source::Youtube => &mut s.youtube,
                            };
                            ui.switch(on, "").aria_label(source.label());
                        });
                    }
                });
                section(ui, &look, "播放", |ui, rows| {
                    rows.setting(
                        ui,
                        "曲目结束动作",
                        "一首播完之后继续播放，还是停住。",
                        |ui| {
                            segments(
                                ui,
                                &look,
                                "曲目结束动作",
                                &mut s.end_behavior,
                                [
                                    (EndBehavior::Loop, "自动续播"),
                                    (EndBehavior::Pause, "播完暂停"),
                                ],
                            );
                        },
                    );
                    rows.setting(
                        ui,
                        "收藏播放模式",
                        "收藏全部播完之后从头再来，还是停住。",
                        |ui| {
                            segments(
                                ui,
                                &look,
                                "收藏播放模式",
                                &mut s.fav_mode,
                                [
                                    (FavMode::Loop, "列表循环"),
                                    (FavMode::Sequential, "顺序播放"),
                                ],
                            );
                        },
                    );
                    let tip = "点击收藏列表里的歌曲时，播放它所在的分组，还是全部收藏。";
                    rows.setting(ui, "收藏列表点击后播放", tip, |ui| {
                        segments(
                            ui,
                            &look,
                            "收藏列表点击后播放",
                            &mut s.fav_scope,
                            [(FavScope::Group, "当前分组"), (FavScope::All, "全部收藏")],
                        );
                    });
                });
                section(ui, &look, "外观", |ui, rows| {
                    let tip = "关闭后，主界面显示转动的黑胶唱片。";
                    rows.setting(ui, "显示视频封面", tip, |ui| {
                        ui.switch(&mut s.show_cover, "").aria_label("显示视频封面");
                    });
                    rows.setting(ui, "界面主题", "切换深色或浅色界面。", |ui| {
                        segments(
                            ui,
                            &look,
                            "界面主题",
                            &mut s.theme,
                            [(Theme::Dark, "深色"), (Theme::Light, "浅色")],
                        );
                    });
                });
                section(ui, &look, "通用", |ui, rows| {
                    rows.setting(
                        ui,
                        "初始引导",
                        "重新打开首次使用时的音源选择页。",
                        |ui| {
                            if ui.button("重新打开").small().clicked() {
                                self.open(Panel::Onboarding);
                            }
                        },
                    );
                });
            });
        if !s.bilibili && !s.youtube {
            notify(ui, "至少需要保留一个音源");
        } else if s != before {
            self.change_settings(ui, |now| *now = s);
        }
    }

    // ---- 定时 ----

    fn timer(&mut self, ui: &mut Ui<'_>) {
        let look = self.look;
        let timer = self.status().timer;
        let mut minutes = None;
        ui.column().fill().pb(46).center().gap(24).children(|ui| {
            if let Some((left, total)) = timer {
                ui.stack().size(196, 196).children(|ui| {
                    let ratio = left as f32 / total.max(1) as f32;
                    ui.canvas(196, 196)
                        .paint(|p| draw::countdown(p, &look, ratio));
                    ui.column()
                        .absolute()
                        .inset(0)
                        .center()
                        .gap(4)
                        .children(|ui| {
                            let time = ui.text(format_time(left)).text_size(36).line_height(40);
                            time.tabular_nums(true);
                            ui.text("后自动暂停").text_size(12).muted();
                        });
                });
                if ui.button("取消定时").large().clicked() {
                    minutes = Some(0);
                }
                return;
            }
            card(ui, &look).py(14).gap(10).children(|ui| {
                let mut submitted = false;
                ui.row().w_fill().gap(8).children(|ui| {
                    let input = ui.text_input(&mut self.minutes).autofocus().w_fill();
                    let input = input
                        .placeholder("分钟数（1–360）")
                        .aria_label("定时分钟数");
                    submitted = input.submitted();
                    submitted |= ui.button("开始定时").primary().clicked();
                });
                if submitted {
                    match self.minutes.trim().parse::<u32>() {
                        Ok(n @ 1..=360) => minutes = Some(n),
                        _ => notify(ui, "请输入 1 到 360 之间的分钟数"),
                    }
                }
                ui.grid_cols(3).w_fill().gap(8).children(|ui| {
                    for n in [15, 30, 60] {
                        if chip(ui, &look, &format!("{n} 分钟"), false) {
                            minutes = Some(n);
                        }
                    }
                });
            });
        });
        if let Some(minutes) = minutes {
            self.send(Request::Timer { minutes });
        }
    }

    // ---- 关于 ----

    fn about(&mut self, ui: &mut Ui<'_>) {
        let look = self.look;
        let folder = self.covers_dir.display().to_string();
        ui.scroll()
            .w_fill()
            .h_fill()
            .px(12)
            .pt(10)
            .pb(22)
            .items_center()
            .children(|ui| {
                ui.canvas(64, 64).paint(|p| draw::emblem(p, &look));
                ui.column().items_center().mt(14).gap(4).children(|ui| {
                    ui.text("YBFM").text_size(22).font_semibold();
                    ui.text("按关键词随机播放 Bilibili 和 YouTube 音乐").muted();
                });
                ui.column().w_fill().mt(24).children(|ui| {
                    card(ui, &look).children(|ui| {
                        let mut row = Rows::new(look);
                        row.show(ui, "版本", env!("CARGO_PKG_VERSION"));
                        row.show(ui, "界面", "CPUI");
                        row.show(ui, "播放", "mpv");
                        row.show(ui, "给 AI 的说明", "ybfm guide");
                        row.show(ui, "收藏封面", &folder);
                    });
                });
            });
    }
}

fn caption(ui: &mut Ui<'_>, text: &str) {
    ui.text(text).text_size(12).font_medium().muted();
}

fn card<'u, 'a>(ui: &'u mut Ui<'a>, look: &Look) -> Container<'u, 'a> {
    ui.column().w_fill().px(14).rounded(14).bg(look.card)
}

fn chip(ui: &mut Ui<'_>, look: &Look, text: &str, active: bool) -> bool {
    let canvas = ui
        .canvas(Sizing::FILL, 36)
        .keys(&[Key::Enter, Key::Space])
        .rounded(10);
    let chip = canvas.aria_role(Role::Button).aria_label(text).paint(|p| {
        let (w, h) = p.size();
        let area = Rect::new(0.0, 0.0, w, h);
        p.rounded(
            area,
            10.0,
            if active { look.accent_soft } else { look.fill },
        );
        if p.response().hovered() {
            p.rounded(area, 10.0, look.fill);
        }
        let font = Font::ui(14.0);
        let x = (w - p.measure(font, text)) / 2.0;
        p.text(font, (x, (h - 20.0) / 2.0), text, look.ink);
    });
    if chip.hovered() {
        ui.set_cursor(CursorIcon::Pointer);
    }
    activated(ui, &chip)
}

/// 两三个选项里选一个。
fn segments<T: Copy + PartialEq, const N: usize>(
    ui: &mut Ui<'_>,
    look: &Look,
    label: &str,
    value: &mut T,
    items: [(T, &str); N],
) {
    ui.row().p(3).rounded(10).bg(look.fill).children(|ui| {
        for (item, text) in items {
            let active = *value == item;
            let canvas = ui.canvas(70, 26).keys(&[Key::Enter, Key::Space]).rounded(7);
            let canvas = canvas.aria_role(Role::RadioButton).aria_label(text);
            let canvas = canvas.aria_description(label);
            let canvas = canvas.aria_value(if active { "已选中" } else { "未选中" });
            let segment = canvas.paint(|p| {
                let (w, h) = p.size();
                if active {
                    p.rounded(Rect::new(0.0, 0.0, w, h), 7.0, look.accent_soft);
                }
                let lit = active || p.response().hovered();
                let font = Font::ui(12.0);
                let x = (w - p.measure(font, text)) / 2.0;
                p.text(
                    font,
                    (x, (h - 18.0) / 2.0),
                    text,
                    if lit { look.ink } else { look.dim },
                );
            });
            if segment.hovered() {
                ui.set_cursor(CursorIcon::Pointer);
            }
            if activated(ui, &segment) {
                *value = item;
            }
        }
    });
}

fn section(ui: &mut Ui<'_>, look: &Look, title: &str, f: impl FnOnce(&mut Ui<'_>, &mut Rows)) {
    ui.column().w_fill().gap(6).children(|ui| {
        caption(ui, title);
        card(ui, look).children(|ui| f(ui, &mut Rows::new(*look)));
    });
}

/// 卡片里一行一行的内容，行与行之间有细线。
struct Rows {
    look: Look,
    first: bool,
}

impl Rows {
    fn new(look: Look) -> Self {
        Self { look, first: true }
    }

    fn divide(&mut self, ui: &mut Ui<'_>) {
        if !std::mem::take(&mut self.first) {
            ui.row().w_fill().h(1).bg(self.look.line).children(|_| {});
        }
    }

    fn show(&mut self, ui: &mut Ui<'_>, name: &str, value: impl Display) {
        self.divide(ui);
        ui.row().w_fill().min_h(38).py(8).gap(12).children(|ui| {
            ui.text(name).layout_priority(1.0);
            let value = ui.text(value).text_size(12).muted().w_fill().selectable();
            value.text_align(Align::End);
        });
    }

    fn setting(&mut self, ui: &mut Ui<'_>, name: &str, tip: &str, f: impl FnOnce(&mut Ui<'_>)) {
        self.divide(ui);
        ui.row()
            .w_fill()
            .min_h(44)
            .gap(12)
            .justify_between()
            .children(|ui| {
                ui.text(name).tooltip(tip);
                f(ui);
            });
    }
}
