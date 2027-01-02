//! 合集页：一个合集里的全部视频，按网站上的顺序。

use cpui::{Align, Color, CursorIcon, IconName, Sizing, Tone, Ui};
use videofm_core::protocol::{Request, Status, TrackId};
use videofm_core::{FavScope, Track, format_time};

use crate::covers::Size;
use crate::draw::Glyph;
use crate::results::Act;
use crate::{Gui, IconButton, Library, Panel, activated, notify};

/// 行高固定，打开时才好直接滚到要放的那一个。
const ROW: f32 = 46.0;
const GAP: f32 = 2.0;
/// 打开时，要放的那一个上面还露出几行。
const ABOVE: f32 = 1.0;

/// 正在看的合集。
pub(crate) struct Opened {
    pub entry: Track,
    /// 从哪个列表进来的，点里面的视频就在那个列表里放。
    from: Library,
    videos: Option<Result<Vec<Track>, String>>,
    /// 什么时候向后台要的。
    asked: f32,
    /// 还没有滚到要放的那一个。
    settling: bool,
}

/// 列表里代表这个合集的一项。
fn find<'a>(status: &'a Status, from: Library, id: &TrackId) -> Option<&'a Track> {
    let same = |t: &&Track| TrackId::from(*t) == *id;
    match from {
        Library::Queue => status.queue.iter().find(same),
        Library::Favorites => status.favorites.iter().map(|f| &f.track).find(same),
    }
}

impl Gui {
    pub(crate) fn open_collection(&mut self, ui: &Ui<'_>, entry: &Track) {
        self.link().collection(entry.into());
        self.opened = Some(Opened {
            entry: entry.clone(),
            from: self.library,
            videos: None,
            asked: ui.elapsed().as_secs_f32(),
            settling: true,
        });
        self.hovered_row = None;
        self.open(Panel::Collection);
    }

    pub(crate) fn show_videos(&mut self, id: &TrackId, videos: Result<Vec<Track>, String>) {
        if let Some(opened) = &mut self.opened
            && TrackId::from(&opened.entry) == *id
        {
            opened.videos = Some(videos);
        }
    }

    pub(crate) fn collection(&mut self, ui: &mut Ui<'_>) {
        let Some(mut opened) = self.opened.take() else {
            return;
        };
        let id = TrackId::from(&opened.entry);
        let status = self.status();
        let Some(entry) = find(status, opened.from, &id).cloned() else {
            // 已经移出了那个列表，回到列表去
            self.opened = Some(opened);
            self.close();
            return;
        };
        // 内容更新了就重新取。刚打开时可能还没查全，隔一会儿再取一次
        let now = ui.elapsed().as_secs_f32();
        let about = |t: &Track| (t.duration, t.cover_url.clone(), t.title.clone());
        let count = entry.collection.as_ref().map(|c| c.count as usize);
        let missing = matches!(&opened.videos, Some(Ok(list)) if Some(list.len()) != count);
        if about(&opened.entry) != about(&entry) || missing && now - opened.asked > 1.0 {
            opened.asked = now;
            self.link().collection(id.clone());
        }
        opened.entry = entry;

        let mut play = self.collection_head(ui, &opened).then_some(None);
        let videos = match &opened.videos {
            Some(Ok(videos)) => videos,
            Some(Err(e)) => {
                let e = e.clone();
                ui.column().fill().pb(60).center().gap(12).children(|ui| {
                    ui.text(&e).muted().w_fill().text_align(Align::Center);
                    if ui.button("重试").small().clicked() {
                        opened.videos = None;
                        self.link().collection(id);
                    }
                });
                self.opened = Some(opened);
                return;
            }
            // 就在本机，马上就到
            None => &Vec::new(),
        };
        let current = self.status().collection.as_ref();
        let current = current
            .filter(|c| c.id == id)
            .map(|c| c.number as usize - 1);
        // 还没开始放时，标出会从哪个开始
        let start = opened.entry.collection.as_ref().map(|c| c.at as usize);
        let start = start.filter(|_| current.is_none() && opened.from == Library::Queue);
        let digits = videos.len().to_string().len() as f32;
        let list = ui.list(videos.len()).estimated_row_height(ROW + GAP).fill();
        let list = list.row_key(|i| TrackId::from(&videos[i]));
        let list = list.show(|ui, i| {
            let (now, first) = (current == Some(i), start == Some(i));
            if self.video_row(ui, &videos[i], (i + 1, digits), (now, first)) {
                play = Some(Some(videos[i].id.clone()));
            }
        });
        if opened.settling && !videos.is_empty() {
            let at = current.or(start).unwrap_or(0) as f32;
            ui.set_scroll_offset(&list, ((at - ABOVE) * (ROW + GAP)).max(0.0));
            opened.settling = false;
        } else if !opened.settling {
            self.keep_offset(ui, &list, 0);
        }
        self.opened = Some(opened);
        if let Some(video) = play {
            self.play_collection(video);
        }
    }

    fn play_collection(&mut self, video: Option<String>) {
        let Some(opened) = &self.opened else {
            return;
        };
        let track: TrackId = (&opened.entry).into();
        let request = match opened.from {
            Library::Queue => Request::PlayQueued {
                track: Some(track),
                video,
            },
            Library::Favorites => {
                let status = self.status();
                let mut favorites = status.favorites.iter();
                let group = favorites.find(|f| f.track.same(&opened.entry));
                let group = group.filter(|_| status.settings.fav_scope == FavScope::Group);
                Request::PlayFavorites {
                    group: group.map(|f| f.group.clone()),
                    track: Some(track),
                    video,
                }
            }
        };
        self.send(request);
        self.close_all();
    }

    /// 合集的封面、说明和操作按钮。返回有没有点播放。
    fn collection_head(&mut self, ui: &mut Ui<'_>, opened: &Opened) -> bool {
        let look = self.look;
        let entry = &opened.entry;
        let keep = opened.from == Library::Favorites;
        let cover = self.covers().get(entry, Size::Thumb, keep);
        let count = entry.collection.as_ref().map_or(0, |c| c.count);
        ui.row().w_fill().px(12).gap(12).children(|ui| {
            let frame = ui.stack().size(96, 54).rounded(6).overflow_hidden();
            frame.bg(look.fill).children(|ui| {
                if let Some(cover) = &cover {
                    let (w, h) = cover.bitmap.size();
                    let k = (96.0 / w as f32).max(54.0 / h as f32);
                    let (w, h) = (w as f32 * k, h as f32 * k);
                    let fill = ui.row().absolute();
                    let fill = fill.left((96.0 - w) / 2.0).top((54.0 - h) / 2.0);
                    fill.children(|ui| {
                        ui.image(&cover.bitmap).size(w, h);
                    });
                }
            });
            ui.column().w_fill().gap(2).children(|ui| {
                let title = ui.text(&entry.title).text_size(14).line_height(19);
                title.font_medium().w_fill().line_clamp(2);
                let time = format_time(entry.duration);
                let about = format_args!("{} · {count} 个视频 · {time}", entry.artist);
                let about = ui.text(about).text_size(12).line_height(16);
                about.muted().w_fill().truncate();
            });
        });
        let bar = ui.row().w_fill().h(32).px(12).mt(12).mb(8).gap(8);
        bar.items_center().children(|ui| {
            let play = ui.button("播放").primary().icon(IconName::Play);
            let play = play.clicked();
            ui.spacer();
            ui.row().children(|ui| {
                let one = std::slice::from_ref(entry);
                let queued = opened.from == Library::Queue;
                self.track_buttons(ui, one, 32.0, queued.then_some(Act::Queue));
                if queued {
                    let trash = Glyph::Icon(IconName::Trash);
                    let mut remove = IconButton::new(&look, trash, "移出播放列表").size(32.0, 16.0);
                    remove.lit = look.danger;
                    let remove = remove.show(ui, &look);
                    if activated(ui, &remove) {
                        let track = Some(entry.into());
                        self.send(Request::Dequeue { track });
                    }
                }
            });
            play
        })
    }

    /// 合集里的一个视频。返回有没有点它。
    fn video_row(
        &mut self,
        ui: &mut Ui<'_>,
        track: &Track,
        (number, digits): (usize, f32),
        (current, first): (bool, bool),
    ) -> bool {
        let look = self.look;
        let id = TrackId::from(track);
        let disliked = self.status().dislikes(track);
        let hovered = self.hovered_row.as_ref() == Some(&id);
        let background = match (current, hovered) {
            (true, _) => look.accent_soft,
            (_, true) => look.hover,
            _ => Color::hex(0).alpha(0.0),
        };
        let row = ui.row().w_fill().h(ROW).mb(GAP).px(12).gap(10).rounded(10);
        let (_, row) = row.bg(background).children_with_response(|ui| {
            let opacity = if disliked { 0.45 } else { 1.0 };
            let place = ui.column().w(digits * 8.0 + 2.0).opacity(opacity);
            place.children(|ui| {
                let text = ui.text(number).text_size(12).tabular_nums(true).w_fill();
                let text = text.text_align(Align::End);
                match current || first {
                    true => text.text_color(look.accent).font_semibold(),
                    false => text.muted(),
                };
            });
            ui.column().w(Sizing::FILL).opacity(opacity).children(|ui| {
                let title = ui.text(&track.title).text_size(13).line_height(18);
                title.w_fill().line_clamp(2);
            });
            if hovered {
                self.video_buttons(ui, track, disliked);
                return;
            }
            if first {
                let mark = ui.text("从这里开始").text_size(12);
                mark.text_color(look.accent);
            }
            let about = match disliked {
                true => "不感兴趣".to_owned(),
                false => track.length(),
            };
            ui.text(&about).text_size(12).muted().tabular_nums(true);
        });
        if row.hovered() != hovered {
            self.hovered_row = row.hovered().then(|| id.clone());
            ui.request_repaint();
        }
        if row.hovered() {
            ui.set_cursor(CursorIcon::Pointer);
        }
        row.clicked()
    }

    /// 对单个视频的操作，和整个合集的分开。
    fn video_buttons(&mut self, ui: &mut Ui<'_>, track: &Track, disliked: bool) {
        let look = self.look;
        ui.row().children(|ui| {
            let button = |glyph, label| IconButton::new(&look, glyph, label).size(28.0, 16.0);
            let info = button(Glyph::Icon(IconName::Info), "视频信息").show(ui, &look);
            if activated(ui, &info) {
                self.show_info(track.clone());
            }
            let favorites = &self.status().favorites;
            let favorite = favorites.iter().any(|f| f.track.same(track));
            let heart = match favorite {
                true => button(Glyph::Heart, "取消收藏这个视频").color(look.heart),
                false => button(Glyph::Icon(IconName::Heart), "收藏这个视频"),
            };
            let heart = heart.show(ui, &look);
            if activated(ui, &heart) {
                self.toggle_favorite(std::slice::from_ref(track));
            }
            let (icon, label) = match disliked {
                true => (IconName::Undo, "取消不感兴趣"),
                false => (IconName::ThumbsDown, "跳过这个视频，不再播放"),
            };
            let dislike = button(Glyph::Icon(icon), label).show(ui, &look);
            if activated(ui, &dislike) {
                let (track, on) = (track.clone(), !disliked);
                self.send(Request::SetDisliked { track, on });
            }
        });
    }

    /// 加入的视频换成了合集时说一声。
    pub(crate) fn notice_collections(&self, ui: &mut Ui<'_>, status: &Status) {
        let Some(old) = &self.status else {
            return;
        };
        let new = |t: &&Track| t.collection.is_some() && !old.queue.iter().any(|q| q.same(t));
        if let Some(entry) = status.queue.iter().find(new) {
            let count = entry.collection.as_ref().map_or(0, |c| c.count);
            let text = format!("已加入合集“{}”，共 {count} 个视频", entry.title);
            notify(ui, Tone::Neutral, &text);
        }
    }
}
