//! 封面上的操作：看视频、下载视频、保存封面。

use std::path::{Path, PathBuf};

use cpui::{
    Color, CursorIcon, FileDialog, FileDialogOutcome, Font, IconName, Key, Motion, Rect, Tone, Ui,
    accesskit::Role,
};
use videofm_core::protocol::{DownloadState, Request, Status, TrackId, Video, display};
use videofm_core::{Track, files};

use crate::draw::{self, Glyph};
use crate::look::WHITE;
use crate::{Gui, activated, notify};

const DIALOG: &str = "save";

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum CoverAction {
    Play,
    Watch,
    CloseVideo,
    Download,
    CancelDownload,
    SaveCover,
}

/// 正在选择保存位置的东西。
pub(crate) struct Saving {
    track: Track,
    cover: bool,
}

/// 网址里的图片格式。
fn extension(url: &str) -> &'static str {
    let path = url.split(['?', '@']).next().unwrap_or_default();
    match path.rsplit('.').next().unwrap_or_default() {
        "png" => "png",
        "webp" => "webp",
        "gif" => "gif",
        _ => "jpg",
    }
}

impl Gui {
    pub(crate) fn watch(&self) {
        self.send(Request::OpenVideo { display: display() });
    }

    /// 盖在封面上：指针移上来变成播放按钮，右键有菜单。
    pub(crate) fn cover_button(
        &mut self,
        ui: &mut Ui<'_>,
        track: &Track,
        (w, h): (f32, f32),
        size: f32,
    ) -> Option<CoverAction> {
        let status = self.status();
        let can_watch = status.can_watch();
        let current = status.track.as_ref().is_some_and(|t| t.same(track));
        let watching = status.video.filter(|_| current);
        let label = match watching {
            Some(_) => "关闭视频，继续听",
            None if track.is_live() => "看直播",
            None => "看视频",
        };
        let id = TrackId::from(track);
        let hovered = self.hovered_cover.as_ref() == Some(&id);
        let target = if hovered { 1.0 } else { 0.0 };
        let shown = ui.animate_with(("cover", &id), target, Motion::new(0.16));
        let mut canvas = ui.canvas(w, h);
        if can_watch {
            let name = format!("{label} {}", track.title);
            canvas = canvas.keys(&[Key::Enter, Key::Space]).rounded(6);
            canvas = canvas.aria_role(Role::Button).aria_label(name);
        }
        let response = canvas.paint(|p| {
            let r = p.response();
            let shown = shown.max(r.focus_ring());
            if !can_watch || shown <= 0.0 && watching.is_none() {
                return;
            }
            let shade = if watching.is_some() {
                0.55
            } else {
                0.28 * shown
            };
            p.rect(Rect::new(0.0, 0.0, w, h), Color::hex(0).alpha(shade));
            if shown > 0.0 {
                let press = if r.pressed() { 0.94 } else { 1.0 };
                let side = size * press * (0.8 + 0.2 * shown);
                let area = Rect::new((w - side) / 2.0, (h - side) / 2.0, side, side);
                p.rounded(area, side / 2.0, Color::hex(0x0c0e12).alpha(0.66 * shown));
                let icon = side * 0.5;
                let at = Rect::new((w - icon) / 2.0, (h - icon) / 2.0, icon, icon);
                let glyph = match watching {
                    Some(_) => Glyph::Icon(IconName::Close),
                    None => Glyph::Play,
                };
                draw::glyph(p, glyph, at, WHITE.alpha(shown));
            } else if w > 150.0 {
                let text = match watching {
                    Some(Video::Opening) => "正在打开视频…",
                    _ if track.is_live() => "正在看直播",
                    _ => "正在看视频",
                };
                let font = Font::ui(14.0);
                let x = (w - p.measure(font, text)) / 2.0;
                p.text(font, (x, h / 2.0 - 10.0), text, WHITE);
            }
        });
        if response.hovered() != hovered {
            self.hovered_cover = response.hovered().then_some(id);
            ui.request_repaint();
        }
        if response.hovered() && can_watch {
            ui.set_cursor(CursorIcon::Pointer);
        }
        let mut chosen = None;
        let status = self.status();
        ui.context_menu(&response)
            .children(|ui| chosen = cover_menu(ui, status, track));
        if chosen.is_some() {
            return chosen;
        }
        if can_watch && activated(ui, &response) {
            return Some(match watching {
                Some(_) => CoverAction::CloseVideo,
                None => CoverAction::Watch,
            });
        }
        response.clicked().then_some(CoverAction::Play)
    }

    /// 除了播放之外的操作，播放由各处自己处理。
    pub(crate) fn cover_action(&mut self, ui: &mut Ui<'_>, track: &Track, action: CoverAction) {
        match action {
            CoverAction::Play => {}
            CoverAction::Watch => self.watch(),
            CoverAction::CloseVideo => self.send(Request::CloseVideo),
            CoverAction::CancelDownload => self.send(Request::CancelDownload {
                track: track.clone(),
            }),
            CoverAction::Download | CoverAction::SaveCover => {
                let saving = Saving {
                    track: track.clone(),
                    cover: action == CoverAction::SaveCover,
                };
                self.ask_where(ui, saving);
            }
        }
    }

    fn ask_where(&mut self, ui: &mut Ui<'_>, saving: Saving) {
        let path = self.default_path(&saving);
        if self.status().settings.save_directly {
            self.save(ui, &saving, path);
            return;
        }
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        let (title, kind) = match saving.cover {
            true => ("保存封面", "图片"),
            false => ("下载视频", "视频"),
        };
        let extension = path.extension().unwrap_or_default().to_string_lossy();
        let dialog = FileDialog::save_file()
            .title(title)
            .file_name(name)
            .filter(kind, &[&extension])
            .directory(path.parent().unwrap_or(Path::new("/")));
        self.saving = Some(saving);
        ui.show_file_dialog(DIALOG, dialog);
    }

    fn default_path(&self, saving: &Saving) -> PathBuf {
        let status = self.status();
        let current = status.track.as_ref();
        let current = current.is_some_and(|t| t.same(&saving.track));
        let part = status.part.as_ref().filter(|_| current && !saving.cover);
        let stem = files::stem(&saving.track, part.map(|p| p.title.as_str()));
        let extension = match saving.cover {
            true => extension(&saving.track.cover_url),
            false => "mp4",
        };
        files::unused(&files::downloads(&self.config), &stem, extension)
    }

    /// 选好保存位置之后开始保存。每一帧都要调用。
    pub(crate) fn follow_saving(&mut self, ui: &mut Ui<'_>) {
        let path = match ui.file_dialog_outcome(DIALOG) {
            None => return,
            Some(FileDialogOutcome::Chosen(paths)) => paths.first().cloned(),
            Some(FileDialogOutcome::Cancelled) => None,
            Some(_) => {
                // 没有文件选择器可用，就存到下载目录
                self.saving.as_ref().map(|s| self.default_path(s))
            }
        };
        if let (Some(saving), Some(path)) = (self.saving.take(), path) {
            self.save(ui, &saving, path);
        }
    }

    fn save(&mut self, ui: &mut Ui<'_>, saving: &Saving, mut path: PathBuf) {
        if path.extension().is_none() {
            let extension = match saving.cover {
                true => extension(&saving.track.cover_url),
                false => "mp4",
            };
            path.set_extension(extension);
        }
        let track = saving.track.clone();
        if saving.cover {
            self.link().save_cover(track.cover_url, path);
        } else {
            notify(ui, Tone::Neutral, "开始下载视频");
            self.send(Request::Download { track, path });
        }
    }

    /// 下载有了结果时通知。
    pub(crate) fn follow_downloads(&self, ui: &mut Ui<'_>, status: &Status) {
        let Some(old) = &self.status else { return };
        for new in &status.downloads {
            let before = old.downloads.iter().find(|d| d.path == new.path);
            if before.is_none_or(|d| d.state == new.state) {
                continue;
            }
            match &new.state {
                DownloadState::Done => notify_saved(ui, "视频", &new.path),
                DownloadState::Failed(e) => notify(ui, Tone::Danger, e),
                DownloadState::Running(_) => {}
            }
        }
    }
}

pub(crate) fn notify_saved(ui: &mut Ui<'_>, what: &str, path: &Path) {
    let folder = path.parent().and_then(Path::file_name).unwrap_or_default();
    let text = format!("{what}已保存到“{}”", folder.to_string_lossy());
    notify(ui, Tone::Success, &text);
}

/// 右键菜单和“更多”菜单里共用的几项。
pub(crate) fn cover_menu(ui: &mut Ui<'_>, status: &Status, track: &Track) -> Option<CoverAction> {
    let mut chosen = None;
    if status.can_watch() {
        let current = status.track.as_ref().is_some_and(|t| t.same(track));
        let (label, action) = match status.video.is_some() && current {
            true => ("关闭视频", CoverAction::CloseVideo),
            false if track.is_live() => ("看直播", CoverAction::Watch),
            false => ("看视频", CoverAction::Watch),
        };
        if ui.menu_item(label).icon(IconName::Film).clicked() {
            chosen = Some(action);
        }
    }
    match status.downloading(track) {
        Some(done) => {
            let item = ui.menu_item("取消下载").icon(IconName::Close);
            let item = item.description(format!("{:.0}%", done * 100.0));
            if item.clicked() {
                chosen = Some(CoverAction::CancelDownload);
            }
        }
        None if track.is_live() => {}
        None => {
            if ui.menu_item("下载视频").icon(IconName::Download).clicked() {
                chosen = Some(CoverAction::Download);
            }
        }
    }
    if !track.cover_url.is_empty() && ui.menu_item("保存封面").icon(IconName::Image).clicked() {
        chosen = Some(CoverAction::SaveCover);
    }
    chosen
}
