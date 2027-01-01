//! 搜索结果列表。

use std::collections::{HashMap, HashSet};

use cpui::{Align, Color, CursorIcon, FillRule, IconName, Path, Rect, StrokeStyle, Tone, Ui};
use videofm_core::protocol::{Request, TrackId};
use videofm_core::{Sort, Source, Track, format_time};

use crate::covers::Size;
use crate::draw::Glyph;
use crate::look::WHITE;
use crate::panels::segments;
use crate::save::CoverAction;
use crate::{Gui, IconButton, activated, notify};

const COVER: (f32, f32) = (96.0, 54.0);
const ROW: f32 = 66.0;
/// 离底部还有这么多行时就去取下一页。
const AHEAD: usize = 8;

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
            picked: None,
            lists: HashMap::new(),
        };
        self.covers().forget_thumbs();
        for source in self.sources() {
            self.fetch(source);
        }
    }

    fn sources(&self) -> Vec<Source> {
        let settings = &self.status().settings;
        [
            (Source::Bilibili, settings.bilibili),
            (Source::Youtube, settings.youtube),
        ]
        .into_iter()
        .filter_map(|(source, on)| on.then_some(source))
        .collect()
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
            if let [a, b] = sources[..] {
                let items = [(a, a.label()), (b, b.label())];
                segments(ui, &look, "音源", &mut source, items);
            } else {
                ui.text("搜索结果").text_size(12).muted();
            }
            ui.spacer();
            let (label, other) = match self.found.sort {
                Sort::Recommended => ("按推荐", Sort::Views),
                Sort::Views => ("按播放量", Sort::Newest),
                Sort::Newest => ("按最新", Sort::Recommended),
            };
            let button = ui.button(label).ghost().small().icon(IconName::Sort);
            if button.tooltip("切换排序方式").clicked() {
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
        tracks.retain(|t| !self.status().dislikes(t));
        if tracks.is_empty() {
            ui.column().fill().pb(60).center().gap(12).children(|ui| {
                if loading {
                    ui.spinner();
                    ui.text("正在搜索…").text_size(12).muted();
                    return;
                }
                let text = error.as_deref().unwrap_or("未找到相关内容");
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
            rows.show(|ui, i| {
                last = last.max(i);
                match self.result_row(ui, &tracks[i]) {
                    Some(CoverAction::Play) => play = Some((i, false)),
                    Some(CoverAction::Watch) => play = Some((i, true)),
                    Some(action) => self.cover_action(ui, &tracks[i], action),
                    None => {}
                }
            });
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
            self.send(Request::PlayResults {
                query: self.found.query.clone(),
                tracks: tracks.clone(),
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
        let add = ui.button("加入播放列表").primary().small();
        if add.disabled(count == 0).clicked() {
            let tracks = self.found.picked.take().unwrap_or_default();
            self.send(Request::Enqueue { tracks });
            notify(
                ui,
                Tone::Success,
                &format!("已将 {count} 个视频加入播放列表"),
            );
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
        let status = self.status();
        let queued = status.queued(track);
        let favorite = status.favorites.iter().any(|f| f.track.same(track));
        let small = |glyph, label| IconButton::new(&look, glyph, label).size(28.0, 16.0);
        let mut hide = false;
        ui.row().children(|ui| {
            let info = small(Glyph::Icon(IconName::Info), "视频信息").show(ui, &look);
            if activated(ui, &info) {
                self.show_info(track.clone());
            }
            let queue = match queued {
                true => small(Glyph::Icon(IconName::Check), "移出播放列表").color(look.accent),
                false => small(Glyph::Icon(IconName::Plus), "加入播放列表"),
            };
            let queue = queue.show(ui, &look);
            if activated(ui, &queue) {
                self.send(match queued {
                    true => Request::Dequeue {
                        track: Some(track.into()),
                    },
                    false => Request::Enqueue {
                        tracks: vec![track.clone()],
                    },
                });
            }
            let heart = match favorite {
                true => small(Glyph::Heart, "取消收藏").color(look.heart),
                false => small(Glyph::Icon(IconName::Heart), "收藏"),
            };
            let heart = heart.show(ui, &look);
            if activated(ui, &heart) {
                self.send(match favorite {
                    true => Request::RemoveFavorites {
                        tracks: vec![track.into()],
                    },
                    false => Request::AddFavorite {
                        track: track.clone(),
                        group: self.found.query.clone(),
                    },
                });
            }
            let dislike = small(Glyph::Icon(IconName::ThumbsDown), "不感兴趣").show(ui, &look);
            if activated(ui, &dislike) {
                hide = true;
                self.send(Request::SetDisliked {
                    track: track.clone(),
                    on: true,
                });
            }
        });
        if hide {
            // 同一批结果里不再显示，撤销要到不感兴趣列表
            notify(ui, Tone::Neutral, "已标记为不感兴趣");
        }
    }

    fn result_row(&mut self, ui: &mut Ui<'_>, track: &Track) -> Option<CoverAction> {
        let mut action = None;
        let look = self.look;
        let id = TrackId::from(track);
        let current = self.status().track.as_ref().is_some_and(|t| t.same(track));
        let cover = self.covers().get(track, Size::Thumb, false);
        let hovered = self.hovered_row.as_ref() == Some(&id);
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
            frame.bg(look.fill).children(|ui| {
                if let Some(cover) = cover {
                    ui.image(&cover.bitmap).size(w, h);
                }
                let time = ui.row().absolute().right(4).bottom(4).px(4).rounded(4);
                time.bg(Color::hex(0).alpha(0.7)).children(|ui| {
                    let time = ui.text(format_time(track.duration)).text_size(10);
                    time.line_height(15).text_color(WHITE);
                });
                if !picking {
                    ui.row().absolute().inset(0).children(|ui| {
                        action = self.cover_button(ui, track, COVER, 30.0);
                    });
                }
            });
            ui.column().w_fill().gap(2).children(|ui| {
                let title = ui.text(&track.title).text_size(13).line_height(18);
                title.font_medium().w_fill().line_clamp(2);
                let artist = ui.text(&track.artist).text_size(12).line_height(16);
                artist.muted().w_fill().truncate();
            });
            if picking {
                let mark = ui.canvas(20, 20).pointer_events_none();
                mark.paint(|p| {
                    let mut shape = Path::new();
                    shape.rounded_rect(Rect::new(2.0, 2.0, 16.0, 16.0), 4.5);
                    if picked {
                        p.fill_path(&shape, FillRule::NonZero, look.accent);
                        let tick = Rect::new(4.0, 4.0, 12.0, 12.0);
                        p.icon(IconName::Check, tick, look.on_accent);
                    } else {
                        p.stroke_path(&shape, StrokeStyle::new(1.5), look.dim);
                    }
                });
            } else if hovered {
                self.result_buttons(ui, track);
            }
        });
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
