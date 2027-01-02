//! 各个面板。

use std::fmt::Display;

use cpui::{
    Align, Color, Container, CursorIcon, FillRule, Font, IconName, Key, Path, Rect, Sizing,
    StrokeStyle, Tone, Ui, accesskit::Role,
};
use videofm_core::protocol::{Mode, Request, Status, TrackId};
use videofm_core::{
    Appearance, Danmaku, EndBehavior, FavMode, FavScope, Favorite, Level, Sort, Source, Track,
    format_date, format_time,
};

use crate::covers::{Cover, Size};
use crate::draw::{self, Glyph};
use crate::look::{Look, WHITE};
use crate::results::{Act, CLOSE_UP, SLIDE, slide_out};
use crate::save::CoverAction;
use crate::{Gui, IconButton, Library, MAX_CONTENT, Panel, activated, notify, system};

enum Row {
    Group { name: String, count: usize },
    Song(Favorite),
}

/// 列表工具栏上点了什么。
enum Tool {
    PlayAll,
    Order,
    Clear,
    Remove(Vec<TrackId>),
}

enum RowAct {
    Play,
    Remove,
}

/// 列表面板里的内容。
#[derive(Clone)]
pub(crate) struct Lists {
    queue: Vec<Track>,
    favorites: Vec<Favorite>,
    played: Vec<Track>,
}

impl From<&Status> for Lists {
    fn from(status: &Status) -> Self {
        Self {
            queue: status.queue.clone(),
            favorites: status.favorites.clone(),
            played: status.played.clone(),
        }
    }
}

impl Gui {
    pub(crate) fn panel(&mut self, ui: &mut Ui<'_>, panel: Panel) {
        let title = match panel {
            Panel::Onboarding => return self.onboarding(ui),
            Panel::Login(Source::Bilibili | Source::BiliLive) => "登录 Bilibili",
            Panel::Login(Source::Youtube) => "登录 YouTube",
            Panel::Search => "搜索",
            Panel::History => "播放历史",
            Panel::Disliked => "不感兴趣列表",
            Panel::Info => "视频信息",
            Panel::Library => "",
            Panel::Collection => "合集",
            Panel::Settings => "设置",
            Panel::Timer => "定时暂停",
            Panel::About => "关于",
        };
        ui.row()
            .w_fill()
            .h(32)
            .px(12)
            .mb(14)
            .justify_between()
            .drag_window()
            .children(|ui| {
                if panel == Panel::Library {
                    let mut library = self.library;
                    let items = [
                        (
                            Library::Queue,
                            Some(Glyph::Icon(IconName::List)),
                            "播放列表",
                        ),
                        (
                            Library::Favorites,
                            Some(Glyph::Icon(IconName::Heart)),
                            "收藏列表",
                        ),
                    ];
                    tabs(ui, &self.look, "列表", &mut library, 94.0, items);
                    if library != self.library {
                        self.leave_favorites();
                        self.library = library;
                    }
                } else {
                    ui.text(title).text_size(16).font_semibold();
                }
                let close = IconButton::new(&self.look, Glyph::Icon(IconName::Close), "关闭");
                let close = close.size(32.0, 16.0).show(ui, &self.look);
                if activated(ui, &close) {
                    self.close();
                }
            });
        match panel {
            Panel::Onboarding => {}
            Panel::Search => ui.column().fill().px(12).children(|ui| self.search(ui)),
            Panel::Login(source) => self.login(ui, source),
            Panel::History => self.history(ui),
            Panel::Disliked => self.disliked(ui),
            Panel::Info => self.info(ui),
            Panel::Library => match self.library {
                Library::Queue => self.queue(ui),
                Library::Favorites => self.favorites(ui),
            },
            Panel::Collection => self.collection(ui),
            Panel::Settings => self.settings(ui),
            Panel::Timer => ui.column().fill().px(12).children(|ui| self.timer(ui)),
            Panel::About => self.about(ui),
        }
    }

    // ---- 首次引导 ----

    fn onboarding(&mut self, ui: &mut Ui<'_>) {
        let login = self.guide_login;
        let (title, about) = match login {
            false => ("选择音源", "可以多选，之后可在设置中更改。"),
            true => ("登录账号", "可以跳过，之后可在设置中登录。"),
        };
        ui.column()
            .fill()
            .px(12)
            .pt(26)
            .pb(30)
            .items_center()
            .justify_between()
            .children(|ui| {
                ui.column().w_fill().items_center().children(|ui| {
                    ui.image(&self.logo).size(88, 88);
                    ui.row().mt(18).children(|ui| {
                        ui.text(title).text_size(22).font_semibold();
                    });
                    let copy = ui.column().w(320).mt(8);
                    copy.children(|ui| {
                        ui.text(about)
                            .muted()
                            .w_fill()
                            .text_align(Align::Center)
                            .line_height(22);
                    });
                    ui.column().w_fill().mt(28).gap(10).children(|ui| {
                        if login {
                            let settings = &self.status().settings;
                            let bilibili = settings.bilibili || settings.bili_live;
                            let youtube = settings.youtube;
                            if bilibili {
                                self.account_card(ui, Source::Bilibili, "使用手机客户端扫码登录");
                            }
                            if youtube {
                                self.account_card(ui, Source::Youtube, "使用浏览器中已有的登录");
                            }
                        } else {
                            self.source_card(ui, Source::Bilibili, "华语、ACG 和翻唱内容较多");
                            self.source_card(ui, Source::Youtube, "全球音乐内容，需要安装 yt-dlp");
                            self.source_card(ui, Source::BiliLive, "收听和观看直播，不进入随机 FM");
                        }
                    });
                });
                let status = self.status();
                let settings = &status.settings;
                let sources = settings.sources();
                let ready = !sources.is_empty();
                let logged_in = sources.iter().any(|s| status.account(*s).is_some());
                let label = if login && !logged_in {
                    "跳过"
                } else {
                    "下一步"
                };
                let next = ui.button(label).large().disabled(!ready);
                let next = if label == "跳过" {
                    next
                } else {
                    next.primary()
                };
                if !next.clicked() {
                    return;
                }
                if !login {
                    self.guide_login = true;
                    return;
                }
                self.guide_login = false;
                let first = !self.status().settings.onboarded;
                self.change_settings(ui, |s| s.onboarded = true);
                self.close();
                if first {
                    self.open(Panel::Search);
                }
            });
    }

    fn account_card(&mut self, ui: &mut Ui<'_>, source: Source, about: &str) {
        let look = self.look;
        let account = self.status().account(source).map(str::to_owned);
        let background = match account {
            Some(_) => look.accent_soft,
            None => look.fill,
        };
        let card = ui.row().w_fill().p(14).gap(12).rounded(14).bg(background);
        card.children(|ui| {
            badge(ui, source);
            ui.column().w_fill().gap(1).children(|ui| {
                ui.text(source.label()).font_semibold();
                let about = account.as_deref().unwrap_or(about);
                ui.text(about).text_size(12).muted().w_fill().truncate();
            });
            if account.is_some() {
                let canvas = ui.canvas(20, 20).aria_label("已登录");
                canvas.paint(|p| {
                    p.icon(
                        IconName::Check,
                        Rect::new(0.0, 0.0, 20.0, 20.0),
                        look.accent,
                    );
                });
            } else {
                let button = ui.button("登录");
                let button = button.aria_label(format!("登录 {}", source.label()));
                if button.clicked() {
                    self.open_login(source);
                }
            }
        });
    }

    fn source_card(&mut self, ui: &mut Ui<'_>, source: Source, about: &str) {
        let look = self.look;
        let settings = &self.status().settings;
        let mut on = settings.has_source(source);
        let background = if on { look.accent_soft } else { look.fill };
        let card = ui.row().w_fill().p(14).gap(12).rounded(14).bg(background);
        let (_, card) = card.children_with_response(|ui| {
            badge(ui, source);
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
        if !on && self.status().settings.sources() == [source] {
            notify(ui, Tone::Warning, "请至少保留一个音源");
            return;
        }
        self.change_settings(ui, |s| s.set_source(source, on));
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
            .placeholder("关键词越多，结果越准确")
            .aria_label("关键词")
            .w_fill();
        if input.submitted() {
            start = Some(self.query.clone());
        }
        if self.found.is_open() && !self.found.is_for(&self.query) {
            // 改了关键词，旧结果不再有用
            self.found.close();
        }
        if start.is_none() && self.found.is_open() {
            self.results(ui);
            return;
        }
        let searches = self.status().searches.clone();
        let mut forget = None;
        ui.row()
            .w_fill()
            .h(28)
            .mt(16)
            .mb(4)
            .justify_between()
            .children(|ui| {
                caption(ui, "搜索历史");
                if !searches.is_empty() && ui.button("清空").ghost().small().clicked() {
                    forget = Some(None);
                }
            });
        if searches.is_empty() {
            ui.text("暂无搜索历史").text_size(12).muted();
        }
        ui.scroll().w_fill().h_fill().pb(14).children(|ui| {
            for query in &searches {
                let row = ui.row().w_fill().h(36).pl(10).pr(4).gap(10).rounded(10);
                let row = row.hover(|s| s.bg(look.hover));
                let mut removed = false;
                let (_, row) = row.children_with_response(|ui| {
                    ui.canvas(16, 16).pointer_events_none().paint(|p| {
                        p.icon(IconName::Clock, Rect::new(0.0, 0.0, 16.0, 16.0), look.dim);
                    });
                    let name = ui.canvas(Sizing::FILL, 28).keys(&[Key::Enter, Key::Space]);
                    let name = name.rounded(8).aria_role(Role::Button).aria_label(query);
                    let name = name.paint(|p| {
                        let (w, h) = p.size();
                        let font = Font::ui(14.0);
                        let text = shorten(query, |t| p.measure(font, t) <= w);
                        p.text(font, (0.0, (h - 20.0) / 2.0), &text, look.ink);
                    });
                    if activated(ui, &name) {
                        start = Some(query.clone());
                    }
                    let glyph = Glyph::Icon(IconName::Close);
                    let remove = IconButton::new(&look, glyph, "删除记录").size(28.0, 14.0);
                    let remove = remove.show(ui, &look);
                    removed = activated(ui, &remove);
                });
                if row.hovered() {
                    ui.set_cursor(CursorIcon::Pointer);
                }
                if removed {
                    forget = Some(Some(query.clone()));
                } else if row.clicked() {
                    start = Some(query.clone());
                }
            }
        });
        if let Some(query) = forget {
            self.send(Request::ForgetSearches { query });
        }
        if let Some(query) = start {
            self.query.clone_from(&query);
            self.start_search(&query);
        }
    }

    // ---- 视频信息 ----

    pub(crate) fn show_info(&mut self, track: Track) {
        let id = TrackId::from(&track);
        // 上次没取到的再取一次
        if !matches!(self.details.get(&id), Some(Ok(_))) {
            self.details.remove(&id);
            self.link().describe(track.clone());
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
        let room = (ui.window_size().0 - 44.0).clamp(0.0, MAX_CONTENT - 24.0);
        let keep = self.status().favorites.iter().any(|f| f.track.same(&track));
        let cover = self.covers().get(&track, Size::Large, keep);
        let views = match self.details.get(&id) {
            Some(Ok(d)) => d.views.map_or("未知".into(), count),
            Some(Err(_)) => "未知".into(),
            None => "正在加载…".into(),
        };
        let published = match self.details.get(&id) {
            Some(Ok(d)) => d.published.and_then(format_date),
            Some(Err(_)) => None,
            None => Some("正在加载…".into()),
        };
        let published = published.unwrap_or_else(|| "未知".into());
        let (quality, description) = match self.details.get(&id) {
            Some(Ok(d)) if d.description.is_empty() => (d.quality.clone(), "暂无简介".into()),
            Some(Ok(d)) => (d.quality.clone(), d.description.clone()),
            Some(Err(e)) => ("未知".into(), format!("简介加载失败：{e}")),
            None => ("正在加载…".into(), "正在加载…".into()),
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
                    let k = (room / w as f32).min(room * 9.0 / 16.0 / h as f32);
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
                    let author = match track.source {
                        Source::Bilibili => "UP 主",
                        Source::Youtube => "频道",
                        Source::BiliLive => "主播",
                    };
                    row.show(ui, author, &track.artist);
                    row.show(ui, "音源", track.source.label());
                    let live = track.is_live();
                    let (time, seen) = match live {
                        true => ("开播时间", "人气"),
                        false => ("发布时间", "播放量"),
                    };
                    row.show(ui, time, &published);
                    row.show(ui, seen, &views);
                    row.show(ui, "音质", &quality);
                    if !live {
                        row.show(ui, "时长", format_time(track.duration));
                    }
                });
                caption(ui, "简介");
                card(ui, &look).py(12).children(|ui| {
                    ui.text(&description)
                        .muted()
                        .w_fill()
                        .line_height(23)
                        .selectable();
                });
                ui.row().w_fill().justify_center().gap(8).children(|ui| {
                    if ui.button("在浏览器中打开").clicked()
                        && let Err(e) = system::open_url(&track.url)
                    {
                        notify(ui, Tone::Danger, &format!("无法打开浏览器：{e}"));
                    }
                    if ui.button("复制链接").clicked() {
                        ui.copy_text(&track.url);
                        notify(ui, Tone::Success, "链接已复制");
                    }
                });
            });
    }

    // ---- 播放历史 ----

    fn history(&mut self, ui: &mut Ui<'_>) {
        // 最近播放的在最上面
        let Lists { mut played, .. } = self.lists(ui);
        played.reverse();
        if played.is_empty() {
            ui.column().fill().pb(60).center().children(|ui| {
                ui.text("暂无播放历史").font_medium();
            });
            return;
        }
        ui.row()
            .w_fill()
            .h(28)
            .px(12)
            .mb(6)
            .justify_end()
            .children(|ui| {
                if ui.button("清空").ghost().small().clicked() {
                    self.send(Request::ClearHistory);
                }
            });
        let list = ui.list(played.len()).estimated_row_height(54).fill();
        let list = list.row_key(|i| TrackId::from(&played[i]));
        let list = list.show(|ui, i| self.history_row(ui, &played[i]));
        self.keep_offset(ui, &list, 0);
    }

    fn history_row(&mut self, ui: &mut Ui<'_>, track: &Track) {
        let look = self.look;
        let mut action = None;
        let id = TrackId::from(track);
        if let Some(start) = self.sliding.get(&id).copied() {
            let cover = self.covers().get(track, Size::Thumb, false);
            slide_out(ui, start, 54.0, |ui| {
                track_row(ui).children(|ui| song_cell(ui, &look, track, cover, false, |_| {}));
            });
            return;
        }
        let status = self.status();
        let current = status.track.as_ref().is_some_and(|t| t.same(track));
        let disliked = status.dislikes(track);
        let cover = self.covers().get(track, Size::Thumb, false);
        let hovered = self.hovered_row.as_ref() == Some(&id);
        let background = match (current, hovered) {
            (true, _) => look.accent_soft,
            (_, true) => look.hover,
            _ => Color::hex(0).alpha(0.0),
        };
        let row = track_row(ui);
        let (_, row) = row.bg(background).children_with_response(|ui| {
            song_cell(ui, &look, track, cover, disliked, |ui| {
                ui.row().absolute().inset(0).children(|ui| {
                    action = self.cover_button(ui, track, (64.0, 36.0), 24.0);
                });
            });
            if !hovered {
                return;
            }
            ui.row().children(|ui| {
                let small =
                    |icon, label| IconButton::new(&look, Glyph::Icon(icon), label).size(32.0, 16.0);
                let info = small(IconName::Info, "视频信息").show(ui, &look);
                if activated(ui, &info) {
                    self.show_info(track.clone());
                }
                let (icon, label) = match disliked {
                    true => (IconName::Undo, "取消不感兴趣"),
                    false => (IconName::ThumbsDown, "不感兴趣"),
                };
                let mark = small(icon, label).show(ui, &look);
                if activated(ui, &mark) {
                    let (track, on) = (track.clone(), !disliked);
                    self.send(Request::SetDisliked { track, on });
                }
                let mut remove = small(IconName::Close, "从播放历史中删除");
                remove.lit = look.danger;
                let remove = remove.show(ui, &look);
                if activated(ui, &remove) {
                    self.slide(ui, id.clone());
                    self.send(Request::RemoveHistory { track: id.clone() });
                }
            });
        });
        if self.sliding.contains_key(&id) {
            return;
        }
        if row.hovered() != hovered {
            self.hovered_row = row.hovered().then(|| id.clone());
            ui.request_repaint();
        }
        if row.hovered() {
            ui.set_cursor(CursorIcon::Pointer);
        }
        let action = action.or_else(|| row.clicked().then_some(CoverAction::Play));
        match action {
            Some(CoverAction::Play | CoverAction::Watch) => {
                self.send(Request::PlayHistory { track: id });
                if action == Some(CoverAction::Watch) {
                    self.watch();
                }
                self.close();
            }
            Some(action) => self.cover_action(ui, track, action),
            None => {}
        }
    }

    // ---- 播放列表和不感兴趣列表 ----

    fn queue(&mut self, ui: &mut Ui<'_>) {
        let Lists { queue, .. } = self.lists(ui);
        if queue.is_empty() {
            self.selecting = false;
            empty(ui, "播放列表为空", "在搜索结果中点击“加入播放列表”");
            return;
        }
        let shuffle = self.status().settings.queue_shuffle;
        let order = match shuffle {
            true => (IconName::Shuffle, "随机播放"),
            false => (IconName::ArrowDown, "顺序播放"),
        };
        let ids: Vec<_> = self.status().queue.iter().map(TrackId::from).collect();
        match self.library_toolbar(ui, &ids, order, "移出所选视频") {
            Some(Tool::PlayAll) => {
                self.send(Request::PlayQueued {
                    track: None,
                    video: None,
                });
                self.close_all();
            }
            Some(Tool::Order) => self.change_settings(ui, |s| s.queue_shuffle = !shuffle),
            Some(Tool::Clear) => self.send(Request::Dequeue { track: None }),
            Some(Tool::Remove(tracks)) => {
                for track in tracks {
                    self.send(Request::Dequeue { track: Some(track) });
                }
            }
            None => {}
        }
        let list = ui.list(queue.len()).estimated_row_height(54).fill();
        let list = list.row_key(|i| TrackId::from(&queue[i]));
        let list = list.show(|ui, i| {
            let track = Some(TrackId::from(&queue[i]));
            let playing = self.status().collection.as_ref();
            let current = playing.is_some_and(|c| Some(&c.id) == track.as_ref());
            match self.library_row(ui, &queue[i], current, "移出播放列表") {
                Some(RowAct::Play) => {
                    self.send(Request::PlayQueued { track, video: None });
                    self.close_all();
                }
                Some(RowAct::Remove) => self.send(Request::Dequeue { track }),
                None => {}
            }
        });
        self.keep_offset(ui, &list, self.library as u64);
    }

    fn disliked(&mut self, ui: &mut Ui<'_>) {
        let mut tracks = self.status().disliked.clone();
        tracks.reverse();
        if tracks.is_empty() {
            empty(
                ui,
                "暂无不感兴趣的视频",
                "标记后不再播放，也不会出现在搜索结果中",
            );
            return;
        }
        let list = ui.list(tracks.len()).estimated_row_height(54).fill();
        let list = list.row_key(|i| TrackId::from(&tracks[i]));
        list.show(|ui, i| {
            let undo = (IconName::Undo, "取消不感兴趣");
            if self.plain_row(ui, &tracks[i], undo) {
                let track = tracks[i].clone();
                self.send(Request::SetDisliked { track, on: false });
            }
        });
    }

    /// 只有一个按钮的一行，返回有没有点它。
    fn plain_row(
        &mut self,
        ui: &mut Ui<'_>,
        track: &Track,
        (icon, label): (IconName, &str),
    ) -> bool {
        let look = self.look;
        let cover = self.covers().get(track, Size::Thumb, false);
        track_row(ui).children(|ui| {
            song_cell(ui, &look, track, cover, false, |_| {});
            let button = IconButton::new(&look, Glyph::Icon(icon), label).size(32.0, 16.0);
            let button = button.show(ui, &look);
            activated(ui, &button)
        })
    }

    // ---- 收藏列表 ----

    fn favorites(&mut self, ui: &mut Ui<'_>) {
        let Lists { favorites, .. } = self.lists(ui);
        if favorites.is_empty() {
            self.selecting = false;
            empty(ui, "暂无收藏", "收藏的视频会按搜索关键词自动分组");
            return;
        }
        let looping = self.status().settings.fav_mode == FavMode::Loop;
        let order = match looping {
            true => (IconName::Repeat, "列表循环"),
            false => (IconName::ArrowDown, "顺序播放"),
        };
        let all = self.status().favorites.iter();
        let ids: Vec<_> = all.map(|f| TrackId::from(&f.track)).collect();
        match self.library_toolbar(ui, &ids, order, "取消收藏所选视频") {
            Some(Tool::PlayAll) => self.play_favorites(None, None),
            Some(Tool::Order) => {
                let mode = match looping {
                    true => FavMode::Sequential,
                    false => FavMode::Loop,
                };
                self.change_settings(ui, |s| s.fav_mode = mode);
            }
            Some(Tool::Remove(tracks)) => self.send(Request::RemoveFavorites { tracks }),
            Some(Tool::Clear) | None => {}
        }
        let mut rows: Vec<Row> = Vec::new();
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
        let list = list.show(|ui, i| match &rows[i] {
            Row::Group { name, count } => self.group_row(ui, name, *count),
            Row::Song(favorite) => self.song_row(ui, favorite),
        });
        self.keep_offset(ui, &list, self.library as u64);
    }

    /// 播放列表和收藏列表共用的工具栏。`ids` 是列表里的全部视频。
    fn library_toolbar(
        &mut self,
        ui: &mut Ui<'_>,
        ids: &[TrackId],
        (icon, label): (IconName, &str),
        remove: &str,
    ) -> Option<Tool> {
        let look = self.look;
        self.selected.retain(|id| ids.contains(id));
        let button =
            |icon, label| IconButton::new(&look, Glyph::Icon(icon), label).size(32.0, 16.0);
        let bar = ui.row().w_fill().h(32).px(12).mb(8).gap(8).items_center();
        bar.children(|ui| {
            let mut tool = None;
            if !self.selecting {
                let play = ui.button("播放全部").primary().icon(IconName::Play);
                if play.clicked() {
                    tool = Some(Tool::PlayAll);
                }
                let order = ui.button(label).icon(icon).tooltip("切换播放顺序");
                if order.clicked() {
                    tool = Some(Tool::Order);
                }
                ui.spacer();
                ui.row().children(|ui| {
                    if self.library == Library::Queue {
                        let clear = button(IconName::Trash, "清空播放列表").show(ui, &look);
                        if activated(ui, &clear) {
                            tool = Some(Tool::Clear);
                        }
                    }
                    let select = button(IconName::SquareCheck, "多选").show(ui, &look);
                    if activated(ui, &select) {
                        self.selecting = true;
                        self.selected.clear();
                    }
                });
                return tool;
            }
            let count = self.selected.len();
            ui.text(format_args!("已选 {count} 个")).muted();
            ui.spacer();
            ui.row().children(|ui| {
                let all = count == ids.len();
                let label = if all { "取消全选" } else { "全选" };
                let select = button(IconName::SquareCheck, label).show(ui, &look);
                if activated(ui, &select) {
                    self.selected.clear();
                    if !all {
                        self.selected.extend(ids.iter().cloned());
                    }
                }
                let mut delete = button(IconName::Trash, remove).color(look.danger);
                delete.enabled = count > 0;
                let delete = delete.show(ui, &look);
                if activated(ui, &delete) && count > 0 {
                    self.selecting = false;
                    tool = Some(Tool::Remove(self.selected.drain().collect()));
                }
                let quit = button(IconName::Close, "退出多选").show(ui, &look);
                if activated(ui, &quit) {
                    self.selecting = false;
                    self.selected.clear();
                }
            });
            tool
        })
    }

    /// 要画的各个列表。有行在滑出时还是移出之前的样子。
    fn lists(&mut self, ui: &mut Ui<'_>) -> Lists {
        let now = ui.elapsed().as_secs_f32();
        if let Some(lists) = &self.frozen {
            if self.sliding.values().any(|t| now - t < SLIDE + CLOSE_UP) {
                ui.request_repaint();
                return lists.clone();
            }
            self.sliding.clear();
            self.frozen = None;
        }
        Lists::from(self.status())
    }

    fn slide(&mut self, ui: &mut Ui<'_>, id: TrackId) {
        if self.frozen.is_none() {
            self.frozen = Some(Lists::from(self.status()));
        }
        self.sliding.insert(id, ui.elapsed().as_secs_f32());
        self.hovered_row = None;
        ui.request_repaint();
    }

    /// 播放列表和收藏列表共用的一行。
    fn library_row(
        &mut self,
        ui: &mut Ui<'_>,
        track: &Track,
        current: bool,
        remove: &str,
    ) -> Option<RowAct> {
        let look = self.look;
        let mut act = None;
        let id = TrackId::from(track);
        if let Some(start) = self.sliding.get(&id).copied() {
            let cover = self.covers().get(track, Size::Thumb, false);
            slide_out(ui, start, 54.0, |ui| {
                track_row(ui).children(|ui| song_cell(ui, &look, track, cover, false, |_| {}));
            });
            return None;
        }
        let keep = self.library == Library::Favorites;
        let cover = self.covers().get(track, Size::Thumb, keep);
        let hovered = self.hovered_row.as_ref() == Some(&id);
        let (selecting, selected) = (self.selecting, self.selected.contains(&id));
        let lit = if selecting { selected } else { current };
        let background = match (lit, hovered) {
            (true, _) => look.accent_soft,
            (_, true) => look.hover,
            _ => Color::hex(0).alpha(0.0),
        };
        let row = track_row(ui).bg(background);
        let (_, row) = row.children_with_response(|ui| {
            song_cell(ui, &look, track, cover, false, |_| {});
            let collection = track.collection.is_some();
            if selecting {
                ui.row()
                    .px(6)
                    .children(|ui| picked_mark(ui, &look, selected));
            } else if collection && !hovered {
                let arrow = ui.canvas(16, 16).pointer_events_none();
                arrow.paint(|p| {
                    let area = Rect::new(0.0, 0.0, 16.0, 16.0);
                    p.icon(IconName::ChevronRight, area, look.dim);
                });
            } else if hovered {
                ui.row().children(|ui| {
                    let button = |icon, label| {
                        IconButton::new(&look, Glyph::Icon(icon), label).size(32.0, 16.0)
                    };
                    if collection {
                        // 点这一行是进去看，播放另有按钮
                        let play = IconButton::new(&look, Glyph::Play, "播放合集").size(32.0, 16.0);
                        let play = play.show(ui, &look);
                        if activated(ui, &play) {
                            act = Some(RowAct::Play);
                        }
                    } else {
                        let info = button(IconName::Info, "视频信息").show(ui, &look);
                        if activated(ui, &info) {
                            self.show_info(track.clone());
                        }
                    }
                    // 移出这个列表用最右边的按钮，就不重复了
                    let skip = match self.library {
                        Library::Queue => Act::Queue,
                        Library::Favorites => Act::Favorite,
                    };
                    let one = std::slice::from_ref(track);
                    if self.track_buttons(ui, one, 32.0, Some(skip)) == Some(Act::Dislike) {
                        self.slide(ui, id.clone());
                    }
                    let mut remove = button(IconName::Close, remove);
                    remove.lit = look.danger;
                    let remove = remove.show(ui, &look);
                    if activated(ui, &remove) {
                        self.slide(ui, id.clone());
                        act = Some(RowAct::Remove);
                    }
                });
            }
        });
        if self.sliding.contains_key(&id) {
            return act;
        }
        if row.hovered() != hovered {
            self.hovered_row = row.hovered().then(|| id.clone());
            ui.request_repaint();
        }
        if row.hovered() {
            ui.set_cursor(CursorIcon::Pointer);
        }
        if row.secondary_clicked() || (row.clicked() && selecting) {
            self.selecting = true;
            self.toggle_selected(&id);
        } else if row.clicked() {
            match track.collection {
                Some(_) => self.open_collection(ui, track),
                None => act = Some(RowAct::Play),
            }
        }
        act
    }

    fn group_row(&mut self, ui: &mut Ui<'_>, name: &str, count: usize) {
        let look = self.look;
        let folded = self.folded.contains(name);
        let row = ui
            .row()
            .w_fill()
            .h(32)
            .px(12)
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
            let small = |glyph, label| IconButton::new(&look, glyph, label).size(32.0, 14.0);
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
        let track = &favorite.track;
        let status = self.status();
        let current = matches!(status.mode, Mode::Favorites { .. })
            && match &status.collection {
                Some(playing) => playing.id == track.into(),
                None => status.track.as_ref().is_some_and(|t| t.same(track)),
            };
        match self.library_row(ui, track, current, "取消收藏") {
            Some(RowAct::Play) => {
                let group = match self.status().settings.fav_scope {
                    FavScope::Group => Some(favorite.group.clone()),
                    FavScope::All => None,
                };
                self.play_favorites(group, Some(track.into()));
            }
            Some(RowAct::Remove) => self.send(Request::RemoveFavorites {
                tracks: vec![track.into()],
            }),
            None => {}
        }
    }

    fn toggle_selected(&mut self, id: &TrackId) {
        if !self.selected.remove(id) {
            self.selected.insert(id.clone());
        }
    }

    fn play_favorites(&mut self, group: Option<String>, track: Option<TrackId>) {
        self.send(Request::PlayFavorites {
            group,
            track,
            video: None,
        });
        self.close_all();
    }

    // ---- 设置 ----

    fn settings(&mut self, ui: &mut Ui<'_>) {
        let look = self.look;
        let mut s = self.status().settings.clone();
        let before = s.clone();
        let (_, page) = ui
            .scroll()
            .w_fill()
            .h_fill()
            .px(12)
            .pb(22)
            .gap(16)
            .children_with_response(|ui| {
                section(ui, &look, "音源", |ui, rows| {
                    for source in Source::ALL {
                        let tip = match source.is_live() {
                            true => "搜索时列出正在直播的直播间，与 Bilibili 共用登录。",
                            false => "搜索和随机 FM 会使用已开启的音源。",
                        };
                        rows.setting(ui, source.label(), tip, |ui| {
                            let mut on = s.has_source(source);
                            ui.row().gap(10).items_center().children(|ui| {
                                if !source.is_live() {
                                    self.login_button(ui, source);
                                }
                                ui.switch(&mut on, "").aria_label(source.label());
                            });
                            s.set_source(source, on);
                        });
                    }
                });
                section(ui, &look, "搜索", |ui, rows| {
                    let tip = "关闭后，搜索时直接开始随机播放。";
                    rows.setting(ui, "搜索时显示搜索结果", tip, |ui| {
                        ui.switch(&mut s.show_results, "")
                            .aria_label("搜索时显示搜索结果");
                    });
                    let tip = "搜索结果的初始顺序，随机 FM 也按此顺序。";
                    rows.setting(ui, "默认排序方式", tip, |ui| {
                        let items = [
                            (Sort::Recommended, "推荐"),
                            (Sort::Views, "播放量"),
                            (Sort::Newest, "最新"),
                        ];
                        segments(ui, &look, "默认排序方式", &mut s.sort, items);
                    });
                    let tip = "关闭后，可以搜到小说、解说等内容。仅对 Bilibili 有效。";
                    rows.setting(ui, "仅搜索音乐分区", tip, |ui| {
                        ui.switch(&mut s.music_only, "")
                            .aria_label("仅搜索音乐分区");
                    });
                });
                section(ui, &look, "播放", |ui, rows| {
                    rows.setting(
                        ui,
                        "单曲播完后",
                        "播完一首后，继续播放下一首或暂停。",
                        |ui| {
                            segments(
                                ui,
                                &look,
                                "单曲播完后",
                                &mut s.end_behavior,
                                [
                                    (EndBehavior::Loop, "继续播放"),
                                    (EndBehavior::Pause, "暂停"),
                                ],
                            );
                        },
                    );
                    rows.setting(
                        ui,
                        "收藏播放模式",
                        "收藏全部播完后，从头循环或停止播放。",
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
                    let tip = "点击收藏的歌曲后，播放所在分组或全部收藏。";
                    rows.setting(ui, "收藏播放范围", tip, |ui| {
                        segments(
                            ui,
                            &look,
                            "收藏播放范围",
                            &mut s.fav_scope,
                            [(FavScope::Group, "当前分组"), (FavScope::All, "全部收藏")],
                        );
                    });
                });
                let has_mpv = self.status().has_mpv;
                section(ui, &look, "视频", |ui, rows| {
                    let tip = match has_mpv {
                        true => "点击封面用 mpv 看视频，关闭后接着听。",
                        false => "需要先安装 mpv。",
                    };
                    rows.setting(ui, "视频观看功能", tip, |ui| {
                        ui.switch(&mut s.watch, "").aria_label("视频观看功能");
                    });
                    let tip = "开启后，下载视频和保存封面都直接存到下载目录。";
                    rows.setting(ui, "保存时不再询问", tip, |ui| {
                        ui.switch(&mut s.save_directly, "")
                            .aria_label("保存时不再询问");
                    });
                });
                if has_mpv && s.watch && (s.bilibili || s.bili_live) {
                    section(ui, &look, "弹幕", |ui, rows| {
                        danmaku_settings(ui, &look, rows, &mut s.danmaku);
                    });
                }
                section(ui, &look, "外观", |ui, rows| {
                    let tip = "关闭后，主界面显示黑胶唱片。";
                    rows.setting(ui, "显示视频封面", tip, |ui| {
                        ui.switch(&mut s.show_cover, "").aria_label("显示视频封面");
                    });
                    rows.setting(
                        ui,
                        "主题",
                        "“跟随系统”会使用当前的 GTK 主题颜色。",
                        |ui| {
                            segments(
                                ui,
                                &look,
                                "主题",
                                &mut s.appearance,
                                [
                                    (Appearance::System, "跟随系统"),
                                    (Appearance::Dark, "深色"),
                                    (Appearance::Light, "浅色"),
                                ],
                            );
                        },
                    );
                });
                section(ui, &look, "通用", |ui, rows| {
                    rows.setting(
                        ui,
                        "首次使用引导",
                        "重新显示音源选择和登录页。",
                        |ui| {
                            if ui.button("打开").small().clicked() {
                                self.guide_login = false;
                                self.open(Panel::Onboarding);
                            }
                        },
                    );
                });
            });
        self.keep_offset(ui, &page, 0);
        if !s.bilibili && !s.youtube {
            notify(ui, Tone::Warning, "请至少保留一个音源");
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
                            ui.text("后暂停播放").text_size(12).muted();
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
                    let input = input.placeholder("分钟（1–360）").aria_label("定时分钟数");
                    submitted = input.submitted();
                    submitted |= ui.button("开始").primary().clicked();
                });
                if submitted {
                    match self.minutes.trim().parse::<u32>() {
                        Ok(n @ 1..=360) => minutes = Some(n),
                        _ => notify(ui, Tone::Warning, "请输入 1–360 之间的整数"),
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
                ui.image(&self.logo).size(88, 88);
                ui.column().items_center().mt(14).gap(4).children(|ui| {
                    ui.text(crate::NAME).text_size(22).font_semibold();
                    ui.text("videofm · Bilibili 和 YouTube 音频播放器").muted();
                });
                ui.column().w_fill().mt(24).children(|ui| {
                    card(ui, &look).children(|ui| {
                        let mut row = Rows::new(look);
                        row.show(ui, "版本", env!("CARGO_PKG_VERSION"));
                        row.show(ui, "界面框架", "CPUI");
                        row.show(ui, "播放组件", "Symphonia、mpv（视频）");
                        row.show(ui, "AI 使用说明", "videofm guide");
                        row.show(ui, "封面缓存", &folder);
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

/// 放不下时去掉末尾，换成省略号。
fn shorten(text: &str, fits: impl Fn(&str) -> bool) -> String {
    if fits(text) {
        return text.to_owned();
    }
    let ends: Vec<usize> = text.char_indices().map(|(i, _)| i).collect();
    let cut = |i: usize| format!("{}…", text[..ends[i]].trim_end());
    let n = (1..ends.len()).rev().find(|i| fits(&cut(*i))).unwrap_or(0);
    cut(n)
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
pub(crate) fn segments<T: Copy + PartialEq, const N: usize>(
    ui: &mut Ui<'_>,
    look: &Look,
    label: &str,
    value: &mut T,
    items: [(T, &str); N],
) {
    let width = if N > 2 { 58.0 } else { 70.0 };
    let items = items.map(|(item, text)| (item, None, text));
    tabs(ui, look, label, value, width, items);
}

/// 同 [`segments`]，文字前面可以有图标。
fn tabs<T: Copy + PartialEq, const N: usize>(
    ui: &mut Ui<'_>,
    look: &Look,
    label: &str,
    value: &mut T,
    width: f32,
    items: [(T, Option<Glyph>, &str); N],
) {
    ui.row().p(3).rounded(10).bg(look.fill).children(|ui| {
        for (item, icon, text) in items {
            let active = *value == item;
            let canvas = ui
                .canvas(width, 26)
                .keys(&[Key::Enter, Key::Space])
                .rounded(7);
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
                let color = if lit { look.ink } else { look.dim };
                let lead = if icon.is_some() { 19.0 } else { 0.0 };
                let x = (w - p.measure(font, text) - lead) / 2.0;
                if let Some(icon) = icon {
                    draw::glyph(p, icon, Rect::new(x, (h - 14.0) / 2.0, 14.0, 14.0), color);
                }
                p.text(font, (x + lead, (h - 18.0) / 2.0), text, color);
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

fn danmaku_settings(ui: &mut Ui<'_>, look: &Look, rows: &mut Rows, d: &mut Danmaku) {
    let tip = "看 Bilibili 视频和直播时显示弹幕。";
    rows.setting(ui, "显示弹幕", tip, |ui| {
        ui.switch(&mut d.on, "").aria_label("显示弹幕");
    });
    if !d.on {
        return;
    }
    let tip = "数值越小越透明。";
    rows.setting(ui, "不透明度", tip, |ui| {
        ui.row().gap(10).items_center().children(|ui| {
            let slider = ui.slider(&mut d.opacity, 10..=100).step(5).w(120);
            slider.aria_label("不透明度");
            let text = ui.text(format_args!("{}%", d.opacity)).text_size(12);
            text.muted().tabular_nums(true).w(34).text_align(Align::End);
        });
    });
    let tip = "弹幕占画面上方多大的范围。";
    rows.setting(ui, "显示区域", tip, |ui| {
        let items = [(25, "25%"), (50, "50%"), (75, "75%"), (100, "100%")];
        segments(ui, look, "显示区域", &mut d.area, items);
    });
    let tip = "滚动弹幕的移动速度。";
    rows.setting(ui, "移动速度", tip, |ui| {
        let items = [
            (Level::Low, "慢"),
            (Level::Normal, "适中"),
            (Level::High, "快"),
        ];
        segments(ui, look, "移动速度", &mut d.speed, items);
    });
    rows.setting(ui, "文字大小", "弹幕文字的大小。", |ui| {
        let items = [
            (Level::Low, "小"),
            (Level::Normal, "标准"),
            (Level::High, "大"),
        ];
        segments(ui, look, "文字大小", &mut d.size, items);
    });
    rows.setting(
        ui,
        "屏蔽顶部弹幕",
        "不显示固定在顶部的弹幕。",
        |ui| {
            ui.switch(&mut d.hide_top, "").aria_label("屏蔽顶部弹幕");
        },
    );
    rows.setting(
        ui,
        "屏蔽底部弹幕",
        "不显示固定在底部的弹幕。",
        |ui| {
            ui.switch(&mut d.hide_bottom, "").aria_label("屏蔽底部弹幕");
        },
    );
    let tip = "使用网页端的屏蔽词、屏蔽用户和智能屏蔽，需要登录。";
    rows.setting(ui, "沿用 Bilibili 屏蔽设置", tip, |ui| {
        ui.switch(&mut d.site_rules, "")
            .aria_label("沿用 Bilibili 屏蔽设置");
    });
}

/// 音源的标志。
fn badge(ui: &mut Ui<'_>, source: Source) {
    let (name, color) = match source {
        Source::Bilibili => ("BILI", Color::hex(0xcc3b70)),
        Source::Youtube => ("YT", Color::hex(0xd3322b)),
        Source::BiliLive => ("LIVE", Color::hex(0x7a52c7)),
    };
    let badge = ui.row().size(38, 38).center().rounded(10).bg(color);
    badge.children(|ui| {
        ui.text(name).text_size(12).font_bold().text_color(WHITE);
    });
}

/// 各个列表里一个视频的一行。
fn track_row<'u, 'a>(ui: &'u mut Ui<'a>) -> Container<'u, 'a> {
    ui.row().w_fill().h(52).mb(2).px(12).gap(12).rounded(10)
}

/// 多选时行尾的方框。
pub(crate) fn picked_mark(ui: &mut Ui<'_>, look: &Look, picked: bool) {
    let mark = ui.canvas(20, 20).pointer_events_none();
    mark.paint(|p| {
        let mut shape = Path::new();
        shape.rounded_rect(Rect::new(2.0, 2.0, 16.0, 16.0), 4.5);
        if picked {
            p.fill_path(&shape, FillRule::NonZero, look.accent);
            p.icon(
                IconName::Check,
                Rect::new(4.0, 4.0, 12.0, 12.0),
                look.on_accent,
            );
        } else {
            p.stroke_path(&shape, StrokeStyle::new(1.5), look.dim);
        }
    });
}

/// 缩略图、标题和说明，收藏列表和播放历史共用。
fn song_cell(
    ui: &mut Ui<'_>,
    look: &Look,
    track: &Track,
    cover: Option<Cover>,
    faded: bool,
    over: impl FnOnce(&mut Ui<'_>),
) {
    let thumb = ui.stack().size(64, 36).rounded(6).overflow_hidden();
    let opacity = if faded { 0.45 } else { 1.0 };
    thumb.bg(look.fill).opacity(opacity).children(|ui| {
        if let Some(cover) = cover {
            // 比例不同的铺满后裁掉多出来的
            let (w, h) = cover.bitmap.size();
            let k = (64.0 / w as f32).max(36.0 / h as f32);
            let (w, h) = (w as f32 * k, h as f32 * k);
            let fill = ui.row().absolute();
            let fill = fill.left((64.0 - w) / 2.0).top((36.0 - h) / 2.0);
            fill.children(|ui| {
                ui.image(&cover.bitmap).size(w, h);
            });
        }
        if let Some(place) = &track.collection {
            let mark = ui.row().absolute().right(3).bottom(3).h(14).px(3).gap(2);
            let mark = mark.rounded(4).items_center().bg(Color::hex(0).alpha(0.7));
            mark.children(|ui| {
                ui.canvas(10, 10).pointer_events_none().paint(|p| {
                    p.icon(IconName::List, Rect::new(0.0, 0.0, 10.0, 10.0), WHITE);
                });
                let count = ui.text(place.count).text_size(9).line_height(14);
                count.text_color(WHITE).tabular_nums(true);
            });
        }
        over(ui);
    });
    ui.column().w_fill().opacity(opacity).children(|ui| {
        let title = ui.text(&track.title).line_height(20).font_medium().w_fill();
        title.truncate();
        let (source, time) = (track.source.label(), track.length());
        let about = match &track.collection {
            Some(place) => {
                let label = place.label();
                ui.text(format_args!("合集 · {label} · {} · {time}", track.artist))
            }
            None if faded => ui.text(format_args!("不感兴趣 · {} · {source}", track.artist)),
            None => ui.text(format_args!("{} · {source} · {time}", track.artist)),
        };
        let about = about.text_size(12).line_height(17).muted();
        about.w_fill().truncate();
    });
}

fn empty(ui: &mut Ui<'_>, title: &str, about: &str) {
    ui.column().fill().pb(60).center().gap(4).children(|ui| {
        ui.text(title).font_medium();
        ui.text(about).text_size(12).muted();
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

/// 一万以上写成“12.3万”“1.2亿”。
pub(crate) fn count(n: u64) -> String {
    let (unit, name) = match n {
        0..10_000 => return n.to_string(),
        10_000..100_000_000 => (10_000, "万"),
        _ => (100_000_000, "亿"),
    };
    // 只舍不入，免得出现“10000万”
    let tenths = n / (unit / 10);
    match tenths % 10 {
        0 => format!("{}{name}", tenths / 10),
        rest => format!("{}.{rest}{name}", tenths / 10),
    }
}

#[cfg(test)]
mod tests {
    use super::count;

    #[test]
    fn counts_read_naturally() {
        let cases = [
            (9_999, "9999"),
            (10_000, "1万"),
            (123_456, "12.3万"),
            (99_999_999, "9999.9万"),
            (1_773_150_484, "17.7亿"),
        ];
        for (n, text) in cases {
            assert_eq!(count(n), text);
        }
    }
}
