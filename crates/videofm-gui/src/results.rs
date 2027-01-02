//! 搜索结果列表。

use std::collections::{HashMap, HashSet};

use cpui::{Align, Bitmap, Color, CursorIcon, IconName, Tone, Ui};
use videofm_core::protocol::{Request, TrackId};
use videofm_core::{Sort, Source, Track};

use crate::covers::Size;
use crate::draw::Glyph;
use crate::look::WHITE;
use crate::panels::{count, picked_mark, segments};
use crate::save::CoverAction;
use crate::{Gui, IconButton, Panel, activated, notify};

const COVER: (f32, f32) = (96.0, 54.0);
const ROW: f32 = 66.0;
/// 离底部还有这么多行时就去取下一页。
const AHEAD: usize = 8;
/// 播放列表按钮的大小。
const BASKET: f32 = 30.0;
/// 封面飞到播放列表按钮要多久，秒。
const FLIGHT: f32 = 0.5;
/// 几个一起动时，前后错开多久。
const STAGGER: f32 = 0.045;
/// 标记为不感兴趣的行先向右滑出，下面的再补上来。
pub(crate) const SLIDE: f32 = 0.24;
pub(crate) const CLOSE_UP: f32 = 0.2;

#[derive(Default)]
struct Listing {
    tracks: Vec<Track>,
    /// 已经取到第几页。
    page: u32,
    loading: bool,
    /// 后面没有了。
    done: bool,
    error: Option<String>,
}

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Act {
    Queue,
    Favorite,
    Dislike,
}

/// 飞向播放列表按钮的封面。
struct Flight {
    cover: Option<Bitmap>,
    from: (f32, f32),
    start: f32,
}

#[derive(Default)]
pub struct Found {
    query: String,
    /// 每次搜索加一，用来认出过时的结果。
    serial: u64,
    source: Option<Source>,
    sort: Sort,
    /// 多选时选中的，按点选的先后。没有在多选时为 `None`。
    pub picked: Option<Vec<Track>>,
    lists: HashMap<Source, Listing>,
    /// 各行封面的位置。
    spots: HashMap<TrackId, (f32, f32)>,
    /// 播放列表按钮的位置。
    basket: (f32, f32),
    flights: Vec<Flight>,
    /// 正在滑出的行，以及开始的时刻。
    leaving: HashMap<TrackId, f32>,
}

impl Found {
    /// 结果是不是用这些词搜的。
    pub fn is_for(&self, query: &str) -> bool {
        !self.query.is_empty() && self.query == query.trim()
    }

    pub fn is_open(&self) -> bool {
        !self.query.is_empty()
    }

    /// 丢掉结果，回到搜索历史。
    pub fn close(&mut self) {
        *self = Self {
            serial: self.serial + 1,
            source: self.source,
            ..Self::default()
        };
    }

    pub fn add(
        &mut self,
        serial: u64,
        source: Source,
        page: u32,
        result: Result<Vec<Track>, String>,
    ) {
        if serial != self.serial {
            return;
        }
        let list = self.lists.entry(source).or_default();
        list.loading = false;
        match result {
            Ok(tracks) => {
                let mut seen: HashSet<TrackId> = list.tracks.iter().map(TrackId::from).collect();
                let before = list.tracks.len();
                // 各页之间会有重复
                let new = tracks.into_iter().filter(|t| seen.insert(t.into()));
                list.tracks.extend(new);
                list.page = page;
                list.done = list.tracks.len() == before;
                list.error = None;
            }
            Err(e) => list.error = Some(e),
        }
    }
}

/// 整行向右滑出，再把高度收掉，让下面的补上来。
pub(crate) fn slide_out<R>(
    ui: &mut Ui<'_>,
    start: f32,
    height: f32,
    row: impl FnOnce(&mut Ui<'_>) -> R,
) {
    let time = ui.elapsed().as_secs_f32() - start;
    let out = (time / SLIDE).clamp(0.0, 1.0).powi(2);
    let closed = 1.0 - (1.0 - ((time - SLIDE) / CLOSE_UP).clamp(0.0, 1.0)).powi(3);
    let shift = out * ui.window_size().0 * 0.6;
    let frame = ui.column().w_fill().h(height * (1.0 - closed));
    let frame = frame.overflow_hidden().opacity(1.0 - out);
    frame.translate(shift, 0.0).children(|ui| {
        row(ui);
    });
}

impl Gui {
    /// 列出结果，或者按设置直接随机播放。
    pub(crate) fn start_search(&mut self, query: &str) {
        let query = query.trim();
        if query.is_empty() || !self.status().settings.show_results {
            self.found.close();
            self.start_fm(query);
            return;
        }
        self.list(query, self.status().settings.sort);
    }

    fn list(&mut self, query: &str, sort: Sort) {
        self.found = Found {
            query: query.to_owned(),
            serial: self.found.serial + 1,
            source: self.found.source,
            sort,
            basket: self.found.basket,
            ..Found::default()
        };
        self.covers().forget_thumbs();
        for source in self.sources() {
            self.fetch(source);
        }
    }

    fn sources(&self) -> Vec<Source> {
        self.status().settings.sources()
    }

    /// 取下一页。
    fn fetch(&mut self, source: Source) {
        let list = self.found.lists.entry(source).or_default();
        if list.loading || list.done {
            return;
        }
        list.loading = true;
        list.error = None;
        let page = list.page + 1;
        let (serial, query) = (self.found.serial, self.found.query.clone());
        self.link()
            .search(serial, query, source, page, self.found.sort);
    }

    pub(crate) fn results(&mut self, ui: &mut Ui<'_>) {
        let look = self.look;
        let sources = self.sources();
        let chosen = self.found.source.filter(|s| sources.contains(s));
        let Some(mut source) = chosen.or(sources.first().copied()) else {
            return;
        };
        let mut sort = None;
        let bar = ui.row().w_fill().h(32).mt(14).mb(8).gap(4).items_center();
        bar.children(|ui| {
            if self.found.picked.is_some() {
                self.picking_bar(ui);
                return;
            }
            let item = |s: Source| (s, s.label());
            match sources[..] {
                [a, b] => segments(ui, &look, "音源", &mut source, [a, b].map(item)),
                [a, b, c] => segments(ui, &look, "音源", &mut source, [a, b, c].map(item)),
                _ => {
                    ui.text("搜索结果").text_size(12).muted();
                }
            }
            let mut queue = IconButton::new(&look, Glyph::Icon(IconName::List), "播放列表");
            if !self.found.flights.is_empty() {
                queue = queue.color(look.accent);
            }
            let queue = queue.size(BASKET, 16.0).show(ui, &look);
            self.found.basket = (queue.rect().x, queue.rect().y);
            if activated(ui, &queue) {
                self.open_library();
            }
            ui.spacer();
            let (label, other) = match self.found.sort {
                Sort::Recommended => ("按推荐", Sort::Views),
                Sort::Views if source.is_live() => ("按人气", Sort::Newest),
                Sort::Views => ("按播放量", Sort::Newest),
                Sort::Newest => ("按最新", Sort::Recommended),
            };
            // 三个音源时，窄窗口放不下文字
            let clicked = if sources.len() > 2 && ui.window_size().0 < 380.0 {
                let button = IconButton::new(&look, Glyph::Icon(IconName::Sort), label);
                let button = button.size(30.0, 16.0).show(ui, &look);
                activated(ui, &button)
            } else {
                let button = ui.button(label).ghost().small().icon(IconName::Sort);
                button.tooltip("切换排序方式").clicked()
            };
            if clicked {
                sort = Some(other);
            }
            let select = IconButton::new(&look, Glyph::Icon(IconName::SquareCheck), "多选");
            let select = select.size(30.0, 16.0).show(ui, &look);
            if activated(ui, &select) {
                self.found.picked = Some(Vec::new());
            }
        });
        self.found.source = Some(source);
        if let Some(sort) = sort {
            let query = self.found.query.clone();
            self.list(&query, sort);
        }
        if !self.found.lists.contains_key(&source) {
            self.fetch(source);
        }

        let list = self.found.lists.entry(source).or_default();
        let (loading, error) = (list.loading, list.error.clone());
        let mut tracks = std::mem::take(&mut list.tracks);
        let now = ui.elapsed().as_secs_f32();
        let leaving = &mut self.found.leaving;
        tracks.retain(|t| match leaving.get(&t.into()) {
            Some(start) => now - start < SLIDE + CLOSE_UP,
            None => !self.status.as_ref().is_some_and(|s| s.dislikes(t)),
        });
        leaving.retain(|_, start| now - *start < SLIDE + CLOSE_UP);
        if !leaving.is_empty() {
            ui.request_repaint();
        }
        self.found.spots.clear();
        if tracks.is_empty() {
            ui.column().fill().pb(60).center().gap(12).children(|ui| {
                if loading {
                    ui.spinner();
                    ui.text("正在搜索…").text_size(12).muted();
                    return;
                }
                let text = error.as_deref().unwrap_or(match source.is_live() {
                    true => "未找到正在直播的直播间",
                    false => "未找到相关内容",
                });
                ui.text(text).muted().w_fill().text_align(Align::Center);
                if error.is_some() && ui.button("重试").small().clicked() {
                    self.fetch(source);
                }
            });
            return;
        }
        let mut last = 0;
        let mut play = None;
        ui.column().fill().children(|ui| {
            let rows = ui.list(tracks.len()).estimated_row_height(ROW + 2.0).fill();
            let serial = self.found.serial;
            let rows = rows.row_key(|i| (serial, TrackId::from(&tracks[i])));
            let list = rows.show(|ui, i| {
                last = last.max(i);
                match self.any_row(ui, &tracks[i]) {
                    Some(CoverAction::Play) => play = Some((i, false)),
                    Some(CoverAction::Watch) => play = Some((i, true)),
                    Some(action) => self.cover_action(ui, &tracks[i], action),
                    None => {}
                }
            });
            self.keep_offset(ui, &list, source as u64);
            // 后面几页没取到，不影响已有的
            if let Some(error) = &error {
                let row = ui.row().w_fill().h(36).gap(8).items_center();
                row.justify_between().children(|ui| {
                    ui.text(error).text_size(12).muted().w_fill().truncate();
                    if ui.button("重试").small().clicked() {
                        self.fetch(source);
                    }
                });
            }
        });
        let count = tracks.len();
        if let Some((index, watch)) = play {
            // 正在滑出的不算
            let stays = |t: &&Track| !self.found.leaving.contains_key(&TrackId::from(*t));
            let index = tracks[..index].iter().filter(stays).count();
            self.send(Request::PlayResults {
                query: self.found.query.clone(),
                tracks: tracks.iter().filter(stays).cloned().collect(),
                index,
            });
            if watch {
                self.watch();
            }
        }
        self.found.lists.entry(source).or_default().tracks = tracks;
        if last + AHEAD >= count && error.is_none() {
            self.fetch(source);
        }
        if play.is_some() {
            self.close();
        }
    }

    fn picking_bar(&mut self, ui: &mut Ui<'_>) {
        let look = self.look;
        let Some(picked) = &self.found.picked else {
            return;
        };
        let count = picked.len();
        ui.text(format_args!("已选 {count} 个")).muted();
        ui.spacer();
        let picked = picked.clone();
        // 收藏后按钮会变成实心，留在多选里才看得到
        if let Some(Act::Queue | Act::Dislike) = self.track_buttons(ui, &picked, 30.0, None) {
            self.found.picked = None;
        }
        let quit = IconButton::new(&look, Glyph::Icon(IconName::Close), "退出多选");
        let quit = quit.size(30.0, 16.0).show(ui, &look);
        if activated(ui, &quit) {
            self.found.picked = None;
        }
    }

    /// 指针移上来时的几个按钮。
    fn result_buttons(&mut self, ui: &mut Ui<'_>, track: &Track) {
        let look = self.look;
        ui.row().children(|ui| {
            let info = IconButton::new(&look, Glyph::Icon(IconName::Info), "视频信息");
            let info = info.size(28.0, 16.0).show(ui, &look);
            if activated(ui, &info) {
                self.show_info(track.clone());
            }
            self.track_buttons(ui, std::slice::from_ref(track), 28.0, None);
        });
    }

    /// 正常的一行，或者正在滑出的一行。
    fn any_row(&mut self, ui: &mut Ui<'_>, track: &Track) -> Option<CoverAction> {
        let Some(start) = self.found.leaving.get(&track.into()) else {
            return self.result_row(ui, track);
        };
        slide_out(ui, *start, ROW + 2.0, |ui| self.result_row(ui, track));
        None
    }

    /// 让封面飞向播放列表按钮，只有看得见的会飞。
    fn fly(&mut self, ui: &mut Ui<'_>, tracks: &[Track]) {
        if self.panels.last() != Some(&Panel::Search) {
            return;
        }
        let now = ui.elapsed().as_secs_f32();
        let height = ui.window_size().1;
        let mut start = now;
        for track in tracks {
            let Some(from) = self.found.spots.get(&track.into()).copied() else {
                continue;
            };
            if from.1 < self.found.basket.1 || from.1 > height {
                continue;
            }
            let cover = self.covers().get(track, Size::Thumb, false);
            self.found.flights.push(Flight {
                cover: cover.map(|c| c.bitmap),
                from,
                start,
            });
            start += STAGGER;
        }
        ui.request_repaint();
    }

    /// 画在最上面，坐标相对窗口。
    pub(crate) fn flights(&mut self, ui: &mut Ui<'_>) {
        let now = ui.elapsed().as_secs_f32();
        self.found.flights.retain(|f| now - f.start < FLIGHT);
        if self.found.flights.is_empty() {
            return;
        }
        ui.request_repaint();
        let (look, basket) = (self.look, self.found.basket);
        let target = (basket.0 + BASKET / 2.0, basket.1 + BASKET / 2.0);
        for flight in &self.found.flights {
            let t = ((now - flight.start) / FLIGHT).clamp(0.0, 1.0);
            let eased = t * t * (3.0 - 2.0 * t);
            let size = 1.0 - 0.8 * eased;
            let (w, h) = (COVER.0 * size, COVER.1 * size);
            let from = (flight.from.0 + COVER.0 / 2.0, flight.from.1 + COVER.1 / 2.0);
            // 横向先走，纵向后走，连起来是一条弧线
            let across = 1.0 - (1.0 - t).powi(3);
            let x = from.0 + (target.0 - from.0) * across + 46.0 * (std::f32::consts::PI * t).sin();
            let y = from.1 + (target.1 - from.1) * eased;
            let fade = ((1.0 - t) / 0.2).min(1.0);
            let frame = ui.stack().absolute().left(x - w / 2.0).top(y - h / 2.0);
            let frame = frame.size(w, h).rounded(6).overflow_hidden().opacity(fade);
            frame.bg(look.card_solid).children(|ui| {
                if let Some(cover) = &flight.cover {
                    ui.image(cover).size(w, h);
                }
            });
        }
    }

    /// 都在播放列表里就移出，否则把没有的加进去。
    fn toggle_queued(&mut self, ui: &mut Ui<'_>, tracks: &[Track]) {
        let status = self.status();
        let mut new = tracks.to_vec();
        new.retain(|t| !status.queued(t));
        if new.is_empty() {
            for track in tracks {
                let track = Some(track.into());
                self.send(Request::Dequeue { track });
            }
            return;
        }
        self.fly(ui, &new);
        self.send(Request::Enqueue { tracks: new });
    }

    fn all_favorite(&self, tracks: &[Track]) -> bool {
        let favorites = &self.status().favorites;
        let has = |t: &Track| favorites.iter().any(|f| f.track.same(t));
        !tracks.is_empty() && tracks.iter().all(has)
    }

    pub(crate) fn toggle_favorite(&mut self, tracks: &[Track]) {
        if self.all_favorite(tracks) {
            let tracks = tracks.iter().map(TrackId::from).collect();
            self.send(Request::RemoveFavorites { tracks });
            return;
        }
        // 后加的排在前面，倒着加才是看到的顺序
        for track in tracks.iter().rev() {
            self.send(Request::AddFavorite {
                track: track.clone(),
                group: self.group_for(track),
            });
        }
    }

    /// 是当前这次搜到的就用搜索的关键词分组。
    fn group_for(&self, track: &Track) -> String {
        let mut found = self.found.lists.values().flat_map(|l| &l.tracks);
        // 搜索结果页正在显示时，列表暂时取了出来
        let searching = self.panels.last() == Some(&Panel::Search);
        match searching || found.any(|t| track.stands_for(t.source, &t.id)) {
            true => self.found.query.clone(),
            false => "默认收藏".into(),
        }
    }

    /// 撤销要到不感兴趣列表。
    fn dislike(&mut self, ui: &mut Ui<'_>, tracks: &[Track]) {
        let mut start = ui.elapsed().as_secs_f32();
        for track in tracks {
            let id = TrackId::from(track);
            if self.found.spots.contains_key(&id) {
                self.found.leaving.insert(id, start);
                start += STAGGER;
            }
            self.send(Request::SetDisliked {
                track: track.clone(),
                on: true,
            });
        }
        self.hovered_row = None;
        ui.request_repaint();
        match tracks {
            [one] if one.collection.is_some() => {
                notify(ui, Tone::Neutral, "已将整个合集标记为不感兴趣");
            }
            [_] => notify(ui, Tone::Neutral, "已标记为不感兴趣"),
            _ => {
                let n = tracks.len();
                notify(ui, Tone::Neutral, &format!("已将 {n} 个视频标记为不感兴趣"));
            }
        }
    }

    /// 加入播放列表、收藏、不感兴趣三个按钮，单个和多选、各个列表共用。`skip` 是不显示的
    /// 那个。返回点了哪个。
    pub(crate) fn track_buttons(
        &mut self,
        ui: &mut Ui<'_>,
        tracks: &[Track],
        size: f32,
        skip: Option<Act>,
    ) -> Option<Act> {
        let look = self.look;
        let status = self.status();
        let queued = !tracks.is_empty() && tracks.iter().all(|t| status.queued(t));
        let favorite = self.all_favorite(tracks);
        let button = |glyph, label| {
            let mut button = IconButton::new(&look, glyph, label).size(size, 16.0);
            button.enabled = !tracks.is_empty();
            button
        };
        let queue = match queued {
            true => button(Glyph::Icon(IconName::Check), "移出播放列表").color(look.accent),
            false => button(Glyph::Icon(IconName::Plus), "加入播放列表"),
        };
        let mut pressed = None;
        let mut show = |act, button: IconButton<'_>| {
            if skip != Some(act) {
                let button = button.show(ui, &look);
                if activated(ui, &button) {
                    pressed = Some(act);
                }
            }
        };
        show(Act::Queue, queue);
        let heart = match favorite {
            true => button(Glyph::Heart, "取消收藏").color(look.heart),
            false => button(Glyph::Icon(IconName::Heart), "收藏"),
        };
        show(Act::Favorite, heart);
        let dislike = button(Glyph::Icon(IconName::ThumbsDown), "不感兴趣");
        show(Act::Dislike, dislike);
        let act = pressed.filter(|_| !tracks.is_empty())?;
        match act {
            Act::Queue => self.toggle_queued(ui, tracks),
            Act::Favorite => self.toggle_favorite(tracks),
            Act::Dislike => self.dislike(ui, tracks),
        }
        Some(act)
    }

    fn result_row(&mut self, ui: &mut Ui<'_>, track: &Track) -> Option<CoverAction> {
        let mut action = None;
        let look = self.look;
        let id = TrackId::from(track);
        let current = self.status().track.as_ref().is_some_and(|t| t.same(track));
        let cover = self.covers().get(track, Size::Thumb, false);
        let leaving = self.found.leaving.contains_key(&id);
        let hovered = self.hovered_row.as_ref() == Some(&id) && !leaving;
        let picking = self.found.picked.is_some();
        let picked = self.found.picked.as_ref();
        let picked = picked.is_some_and(|p| p.iter().any(|t| t.same(track)));
        let background = match (if picking { picked } else { current }, hovered) {
            (true, _) => look.accent_soft,
            (_, true) => look.hover,
            _ => Color::hex(0).alpha(0.0),
        };
        let row = ui
            .row()
            .w_fill()
            .h(ROW)
            .mb(2)
            .pl(6)
            .pr(14)
            .gap(12)
            .rounded(10);
        let (_, row) = row.bg(background).children_with_response(|ui| {
            let (w, h) = COVER;
            let frame = ui.stack().size(w, h).rounded(6).overflow_hidden();
            let (_, frame) = frame.bg(look.fill).children_with_response(|ui| {
                if let Some(cover) = cover {
                    ui.image(&cover.bitmap).size(w, h);
                }
                let time = ui.row().absolute().right(4).bottom(4).px(4).rounded(4);
                time.bg(Color::hex(0).alpha(0.7)).children(|ui| {
                    let time = ui.text(track.length()).text_size(10);
                    time.line_height(15).text_color(WHITE);
                });
                if !picking {
                    ui.row().absolute().inset(0).children(|ui| {
                        action = self.cover_button(ui, track, COVER, 30.0);
                    });
                }
            });
            let spot = (frame.rect().x, frame.rect().y);
            self.found.spots.insert(id.clone(), spot);
            ui.column().w_fill().gap(2).children(|ui| {
                let title = ui.text(&track.title).text_size(13).line_height(18);
                title.font_medium().w_fill().line_clamp(2);
                let about = match track.online {
                    Some(n) => format!("{} · 人气 {}", track.artist, count(n.into())),
                    None if track.is_live() => format!("{} · 未开播", track.artist),
                    None => track.artist.clone(),
                };
                let artist = ui.text(&about).text_size(12).line_height(16);
                artist.muted().w_fill().truncate();
            });
            if picking {
                picked_mark(ui, &look, picked);
            } else if hovered {
                self.result_buttons(ui, track);
            }
        });
        if leaving {
            return None;
        }
        if row.hovered() != hovered {
            self.hovered_row = row.hovered().then_some(id);
            ui.request_repaint();
        }
        if row.hovered() {
            ui.set_cursor(CursorIcon::Pointer);
        }
        if picking {
            if row.clicked()
                && let Some(list) = &mut self.found.picked
            {
                match picked {
                    true => list.retain(|t| !t.same(track)),
                    false => list.push(track.clone()),
                }
            }
            return None;
        }
        action.or_else(|| row.clicked().then_some(CoverAction::Play))
    }
}
