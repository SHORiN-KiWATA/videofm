//! 登录页，以及各处的登录按钮。

use cpui::{Align, Color, IconName, Painter, Rect, Tone, Ui};
use qrcode::{EcLevel, QrCode};
use videofm_core::Source;
use videofm_core::protocol::{LoginPhase, Request};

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
    pub(crate) fn open_login(&mut self, source: Source) {
        // 直播和视频是同一个账号
        let source = match source {
            Source::BiliLive => Source::Bilibili,
            source => source,
        };
        // YouTube 要先选浏览器
        if source == Source::Bilibili {
            self.start_login(source, None);
        }
        self.open(Panel::Login(source));
    }

    fn start_login(&mut self, source: Source, browser: Option<String>) {
        self.login_started = false;
        self.send(Request::Login { source, browser });
    }

    /// 登录成功后自动关掉登录页。
    pub(crate) fn follow_login(&mut self, ui: &mut Ui<'_>) {
        let Some(&Panel::Login(source)) = self.panels.last() else {
            return;
        };
        let login = self.status().login.as_ref();
        let phase = login.filter(|l| l.source == source).map(|l| &l.phase);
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

    pub(crate) fn login(&mut self, ui: &mut Ui<'_>, source: Source) {
        match source {
            Source::Bilibili | Source::BiliLive => self.scan(ui),
            Source::Youtube => self.browsers(ui),
        }
    }

    /// 从本机的浏览器里选一个，用它已有的 YouTube 登录。
    fn browsers(&mut self, ui: &mut Ui<'_>) {
        let look = self.look;
        let status = self.status();
        let browsers = status.browsers.clone();
        let current = status.account(Source::Youtube).map(str::to_owned);
        let phase = (status.login.clone())
            .filter(|l| l.source == Source::Youtube && self.login_started)
            .map(|l| l.phase);
        let busy = phase == Some(LoginPhase::Preparing);
        ui.column().fill().px(12).gap(14).children(|ui| {
            let about = "选择已登录 YouTube 的浏览器。这里只记录浏览器名，\
                         登录信息由 yt-dlp 每次从浏览器读取。";
            ui.text(about).line_height(20).muted().w_fill();
            let warning = "YouTube 可能限制用于第三方工具的账号，建议使用小号。";
            let warning = ui.text(warning).text_size(12).line_height(18).w_fill();
            warning.text_color(look.danger);
            if browsers.is_empty() {
                ui.text("未找到支持的浏览器").font_medium();
            }
            ui.column().w_fill().gap(8).children(|ui| {
                for browser in browsers {
                    let used = current.as_ref() == Some(&browser);
                    let background = if used { look.accent_soft } else { look.fill };
                    let row = ui.row().w_fill().h(48).px(14).gap(12).rounded(12);
                    row.bg(background).justify_between().children(|ui| {
                        ui.text(&browser).font_medium();
                        let label = if used { "重新检查" } else { "使用" };
                        let button = ui.button(label).small().disabled(busy);
                        if button.aria_label(format!("{label} {browser}")).clicked() {
                            self.start_login(Source::Youtube, Some(browser.clone()));
                        }
                    });
                }
            });
            match &phase {
                Some(LoginPhase::Preparing) => {
                    ui.text("正在检查浏览器中的登录…").muted();
                }
                Some(LoginPhase::Failed(reason)) => {
                    let text = ui.text(reason).line_height(20).w_fill();
                    text.text_color(look.danger);
                }
                _ => {}
            }
            if current.is_some() {
                self.logout_row(ui, Source::Youtube);
            }
        });
    }

    fn logout_row(&mut self, ui: &mut Ui<'_>, source: Source) {
        let Some(name) = self.status().account(source).map(str::to_owned) else {
            return;
        };
        ui.row().gap(8).items_center().children(|ui| {
            let text = ui.text(format_args!("当前账号：{name}"));
            text.text_size(12).muted();
            if ui.button("退出登录").ghost().small().clicked() {
                self.send(Request::Logout { source });
                self.close();
            }
        });
    }

    fn scan(&mut self, ui: &mut Ui<'_>) {
        let login = (self.status().login.clone())
            .filter(|l| l.source == Source::Bilibili && self.login_started);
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
                    self.start_login(Source::Bilibili, None);
                }
            }
            self.logout_row(ui, Source::Bilibili);
        });
    }

    /// 未登录时是「登录」，已登录时移上去变成「切换登录」。
    pub(crate) fn login_button(&mut self, ui: &mut Ui<'_>, source: Source) {
        let hovered = self.login_hovered == Some(source);
        let label = match (self.status().account(source), hovered) {
            (None, _) => "登录",
            (Some(_), false) => "已登录",
            (Some(_), true) => "切换登录",
        };
        let button = ui.button(label).small().w(76);
        let button = button.aria_label(format!("{label} {}", source.label()));
        let button = button.response();
        if button.hovered() != hovered {
            self.login_hovered = button.hovered().then_some(source);
            ui.request_repaint();
        }
        if button.clicked() {
            self.login_hovered = None;
            self.open_login(source);
        }
    }
}
