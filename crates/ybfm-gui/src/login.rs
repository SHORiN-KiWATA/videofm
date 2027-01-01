//! 扫码登录页，以及各处的登录按钮。

use cpui::{Align, Color, IconName, Painter, Rect, Tone, Ui};
use qrcode::{EcLevel, QrCode};
use ybfm_core::Source;
use ybfm_core::protocol::{LoginPhase, Request};

use crate::look::WHITE;
use crate::{Gui, Panel, notify};

const SIZE: f32 = 208.0;
/// 二维码四周留白的格数，少了会扫不出来。
const QUIET: usize = 3;

pub struct Qr {
    width: usize,
    dark: Vec<bool>,
}

impl Qr {
    fn new(text: &str) -> Option<Self> {
        let code = QrCode::with_error_correction_level(text, EcLevel::L).ok()?;
        Some(Self {
            width: code.width(),
            dark: (code.to_colors().into_iter())
                .map(|c| c == qrcode::Color::Dark)
                .collect(),
        })
    }

    fn paint(&self, p: &mut Painter<'_>, color: Color) {
        let (w, _) = p.size();
        let cell = w / (self.width + QUIET * 2) as f32;
        let at = |i: usize| (i + QUIET) as f32 * cell;
        for (y, row) in self.dark.chunks(self.width).enumerate() {
            // 相邻的连成一条，免得中间露出细缝
            let mut x = 0;
            while x < row.len() {
                let run = row[x..].iter().take_while(|d| **d).count();
                if run > 0 {
                    let area = Rect::new(at(x), at(y), run as f32 * cell, cell + 0.2);
                    p.rect(area, color);
                }
                x += run.max(1);
            }
        }
    }
}

impl Gui {
    pub(crate) fn open_login(&mut self) {
        self.login_started = false;
        self.send(Request::Login);
        self.open(Panel::Login);
    }

    /// 登录成功后自动关掉登录页。
    pub(crate) fn follow_login(&mut self, ui: &mut Ui<'_>) {
        if self.panels.last() != Some(&Panel::Login) {
            return;
        }
        let phase = self.status().login.as_ref().map(|l| &l.phase);
        match phase {
            // 可能是上一次登录留下的
            Some(LoginPhase::Done) if self.login_started => {
                self.close();
                // 引导页的卡片会打钩，不用再提示
                if self.panels.last() != Some(&Panel::Onboarding) {
                    notify(ui, Tone::Success, "登录成功");
                }
            }
            Some(LoginPhase::Done) | None => {}
            Some(_) => self.login_started = true,
        }
    }

    pub(crate) fn login(&mut self, ui: &mut Ui<'_>) {
        let login = self.status().login.clone().filter(|_| self.login_started);
        let (url, phase) = match login {
            Some(login) => (login.url, login.phase),
            None => (String::new(), LoginPhase::Preparing),
        };
        if self.qr.as_ref().is_none_or(|(text, _)| *text != url) {
            self.qr = (!url.is_empty())
                .then(|| Qr::new(&url))
                .flatten()
                .map(|qr| (url, qr));
        }
        let (title, about) = match &phase {
            LoginPhase::Preparing | LoginPhase::Done => ("正在获取二维码…", String::new()),
            LoginPhase::Waiting => ("请扫码登录", "打开 Bilibili 手机客户端扫描二维码".into()),
            LoginPhase::Scanned => ("扫码成功", "请在手机上确认登录".into()),
            LoginPhase::Expired => ("二维码已过期", "请刷新后重新扫描".into()),
            LoginPhase::Failed(reason) => ("登录失败", reason.clone()),
        };
        let stopped = matches!(phase, LoginPhase::Expired | LoginPhase::Failed(_));
        let faded = stopped || phase == LoginPhase::Scanned;
        let account = self.status().account.clone();
        ui.column().fill().pb(40).center().gap(18).children(|ui| {
            let frame = ui.row().size(SIZE, SIZE).rounded(14).center();
            frame.bg(WHITE).children(|ui| {
                if let Some((_, qr)) = &self.qr {
                    let ink = Color::hex(0x16181c).alpha(if faded { 0.12 } else { 1.0 });
                    let canvas = ui.canvas(SIZE, SIZE).aria_label("登录二维码");
                    canvas.paint(|p| qr.paint(p, ink));
                }
            });
            ui.column().w(280).gap(2).items_center().children(|ui| {
                ui.text(title).font_semibold();
                let about = ui.text(&about).text_size(12).line_height(18).muted();
                about.w_fill().text_align(Align::Center);
            });
            if stopped {
                let again = ui.button("刷新二维码").primary().icon(IconName::Refresh);
                if again.clicked() {
                    self.login_started = false;
                    self.send(Request::Login);
                }
            }
            if let Some(name) = account {
                ui.row().gap(8).items_center().children(|ui| {
                    let text = ui.text(format_args!("当前账号：{name}"));
                    text.text_size(12).muted();
                    if ui.button("退出登录").ghost().small().clicked() {
                        self.send(Request::Logout);
                        self.close();
                    }
                });
            }
        });
    }

    /// 未登录时是「登录」，已登录时移上去变成「切换登录」。
    pub(crate) fn login_button(&mut self, ui: &mut Ui<'_>, source: Source) {
        if source != Source::Bilibili {
            return;
        }
        let label = match (&self.status().account, self.login_hovered) {
            (None, _) => "登录",
            (Some(_), false) => "已登录",
            (Some(_), true) => "切换登录",
        };
        let button = ui.button(label).small().w(76).response();
        if button.hovered() != self.login_hovered {
            self.login_hovered = button.hovered();
            ui.request_repaint();
        }
        if button.clicked() {
            self.login_hovered = false;
            self.open_login();
        }
    }
}
