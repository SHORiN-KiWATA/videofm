//! 图形界面。只显示后台的状态和发出请求，自己不决定放什么。

mod collection;
mod covers;
mod draw;
mod gtk;
mod link;
mod login;
mod look;
mod panels;
mod player;
mod results;
mod save;
mod system;

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::time::Duration;

use cpui::{
    App, AppControl, Bitmap, Color, ColorStop, CursorIcon, FillRule, GradientShape, Key, Motion,
    Options, Painter, Path, Rect, Response, Sizing, ToastPosition, Tone, Ui, Window,
    accesskit::Role,
};
use cpui_desktop::{Acquired, SingleInstance};
use videofm_core::protocol::{Details, Mode, Playback, Request, Status, TrackId};
use videofm_core::{Appearance, Settings, Source, Track};

use covers::Covers;
use draw::{Bars, Glyph};
use link::{Event, Link};
use look::{DARK, LIGHT, Look, WHITE};

pub use covers::fetch_cover;
pub use link::Connect;

pub const WIDTH: f32 = 400.0;
pub const HEIGHT: f32 = 548.0;
const MIN_WIDTH: f32 = 340.0;
const MIN_HEIGHT: f32 = 460.0;
const RADIUS: f32 = 16.0;
/// 窗口再宽，内容也只到这么宽。
const MAX_CONTENT: f32 = 640.0;

/// 指针停这么久才显示提示，掠过时不闪。
const TOOLTIP_DELAY: Duration = Duration::from_millis(700);

/// 改动之后这段时间里以界面上的为准，免得后台还没处理完就跳回去。
const HOLD: Duration = Duration::from_millis(400);

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum Panel {
    Onboarding,
    Login(Source),
    Search,
    History,
    Disliked,
    Info,
    /// 播放列表和收藏列表，显示哪个看 [`Library`]。
    Library,
    /// 一个合集里的全部视频。
    Collection,
    Settings,
    Timer,
    About,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Library {
    Queue,
    Favorites,
}

/// 打开窗口，直到关闭。`covers` 是收藏封面的缓存目录，`config` 是用户的配置目录，
/// 用来读取系统的 GTK 配色。
///
/// 已经有窗口时把它叫到前面，不再开第二个。
pub fn run(connect: Connect, covers: PathBuf, config: PathBuf) -> Result<(), String> {
    let instance = match SingleInstance::acquire("io.github.shorin.videofm") {
        Ok(Acquired::Held(instance)) => Some(instance),
        Ok(Acquired::Forwarded) => return Ok(()),
        // 查不了就照常打开
        Err(_) => None,
    };
    let mut gui = Gui::new(connect, covers, config);
    gui.instance = instance;
    let options = Options::new(NAME)
        .app_id("videofm")
        .icon(gui.logo.clone())
        .size(WIDTH, HEIGHT)
        .min_size(MIN_WIDTH, MIN_HEIGHT)
        .decorations(false)
        .transparent(true)
        .theme(gui.look.theme());
    cpui::run(options, gui).map_err(|e| e.to_string())
}

/// 显示给用户看的名称。
pub const NAME: &str = "听视频不啦";
const LOGO: &[u8] = include_bytes!("../../../assets/icons/256.png");

/// 程序图标，48×48，每像素四字节 RGBA。
pub fn icon() -> Vec<u8> {
    let png = include_bytes!("../../../assets/icons/48.png");
    Bitmap::from_png(png).expect("内置图标有效").rgba().to_vec()
}

pub struct Gui {
    logo: Bitmap,
    instance: Option<SingleInstance>,
    connect: Connect,
    covers_dir: PathBuf,
    config: PathBuf,
    follower: Option<gtk::Follower>,
    parts: Option<(Link, Covers)>,

    status: Option<Box<Status>>,
    /// 后台最后一次报告的设置。
    reported: Settings,
    settings_held: Option<Duration>,
    position: f64,
    position_held: Option<Duration>,
    seeking: Option<f64>,
    connection_error: Option<String>,

    look: Look,
    /// 现成控件正在用的配色。
    themed: Option<Look>,
    /// 系统的配色。
    system: Look,
    tint: Color,
    bars: Bars,
    levels: Vec<f32>,
    drawn_at: Option<Duration>,

    /// 依次叠起来的面板，最后一个在最上面。
    panels: Vec<Panel>,
    /// 各页的列表滚到了哪里。盖住的页不画，界面框架不会替它记着。
    offsets: HashMap<(Panel, u64), f32>,
    /// 刚从上面一页返回，要滚回原处。
    returned: bool,
    library: Library,
    volume_open: bool,

    query: String,
    minutes: String,
    found: results::Found,
    saving: Option<save::Saving>,
    info: Option<Track>,
    opened: Option<collection::Opened>,
    details: HashMap<TrackId, Result<Details, String>>,

    /// 引导已经走到登录这一步。
    guide_login: bool,
    /// 这次打开登录页之后，后台已经开始新的登录。
    login_started: bool,
    login_hovered: Option<Source>,
    qr: Option<(String, login::Qr)>,

    folded: HashSet<String>,
    /// 播放列表或收藏列表里正在滑出的行，以及开始的时刻。
    sliding: HashMap<TrackId, f32>,
    /// 滑完之前照这时的列表画：播放列表和收藏列表。
    frozen: Option<panels::Lists>,
    selecting: bool,
    selected: HashSet<TrackId>,
    hovered_row: Option<TrackId>,
    hovered_cover: Option<TrackId>,
    renaming: Option<(String, String)>,
    pruned: Option<Vec<TrackId>>,
}

impl App for Gui {
    fn update(&mut self, app: &mut AppControl<'_>) {
        // 不退出的话，没有窗口的进程会一直占着，之后再启动都会交给它，什么也不出现
        let quitting = self.parts.as_ref().is_some_and(|(link, _)| link.quitting());
        if quitting || app.windows().is_empty() {
            app.quit();
            return;
        }
        let Some(instance) = &self.instance else {
            return;
        };
        for activation in instance.activations() {
            app.focus_window_with_token(Window::MAIN, activation.activation_token());
        }
    }

    fn ui(&mut self, ui: &mut Ui<'_>) {
        self.receive(ui);
        if self.status.is_some() {
            self.follow_saving(ui);
        }
        // 面板的标题在顶部，主界面的播放按钮在底部，提示都要避开
        ui.set_toast_position(match self.panels.is_empty() {
            true => ToastPosition::TopCenter,
            false => ToastPosition::BottomCenter,
        });
        ui.set_toast_margin(cpui::Edges::all(14));
        ui.set_tooltip_delay(TOOLTIP_DELAY);

        if ui.take_key(Key::Escape) {
            self.escape();
        }
        self.backdrop_colors(ui);
        let (look, tint) = (self.look, self.tint);
        ui.stack().fill().children(|ui| {
            backdrop(ui, &look, Some(tint));
            if self.status.is_none() {
                self.connecting(ui);
                return;
            }
            let top = self.panels.last().copied();
            let shown = ui.animate_with(
                ("panel", self.panels.len()),
                if top.is_some() { 1.0 } else { 0.0 },
                Motion::new(0.18).cubic_bezier(0.22, 1.0, 0.36, 1.0),
            );
            // 盖住的不画，也就不占处理器
            self.link().want_spectrum(top.is_none());
            match top {
                None => self.player(ui),
                Some(panel) => {
                    // 整个顶部都能拖动窗口，不只是标题那一行
                    let bar = ui.row().absolute().top(0).left(0).right(0).h(60);
                    bar.drag_window().children(|_| {});
                    let offset = (1.0 - shown) * 10.0;
                    let layer = ui
                        .column()
                        .absolute()
                        .inset(0)
                        .px(10)
                        .pt(18)
                        .items_center()
                        .translate(0, offset);
                    layer.children(|ui| {
                        let content = ui.column().w_fill().h_fill().max_w(MAX_CONTENT);
                        content.children(|ui| self.panel(ui, panel));
                    });
                    if panel == Panel::Search {
                        self.flights(ui);
                    }
                }
            }
        });
    }
}

impl Gui {
    pub fn new(connect: Connect, covers_dir: PathBuf, config: PathBuf) -> Self {
        let system = gtk::load(&config);
        Self {
            logo: Bitmap::from_png(LOGO).expect("内置图标有效"),
            instance: None,
            connect,
            covers_dir,
            config,
            follower: None,
            parts: None,
            status: None,
            reported: Settings::default(),
            settings_held: None,
            position: 0.0,
            position_held: None,
            seeking: None,
            connection_error: None,
            look: system,
            themed: None,
            system,
            tint: system.top,
            bars: Bars::default(),
            levels: Vec::new(),
            drawn_at: None,
            panels: Vec::new(),
            offsets: HashMap::new(),
            returned: false,
            library: Library::Queue,
            volume_open: false,
            query: String::new(),
            minutes: String::new(),
            found: results::Found::default(),
            saving: None,
            info: None,
            opened: None,
            details: HashMap::new(),
            guide_login: false,
            login_started: false,
            login_hovered: None,
            qr: None,
            folded: HashSet::new(),
            sliding: HashMap::new(),
            frozen: None,
            selecting: false,
            selected: HashSet::new(),
            hovered_row: None,
            hovered_cover: None,
            renaming: None,
            pruned: None,
        }
    }

    fn link(&self) -> &Link {
        &self.parts.as_ref().expect("第一帧就已建立").0
    }

    fn covers(&mut self) -> &mut Covers {
        &mut self.parts.as_mut().expect("第一帧就已建立").1
    }

    fn send(&self, request: Request) {
        self.link().send(request);
    }

    /// 只在已经有状态时才会画用到它的界面。
    fn status(&self) -> &Status {
        self.status.as_ref().expect("还没有状态")
    }

    fn receive(&mut self, ui: &mut Ui<'_>) {
        let now = ui.elapsed();
        if self.parts.is_none() {
            let waker = ui.waker();
            if let Some(instance) = &self.instance {
                instance.wake_with(waker.clone());
            }
            self.follower = gtk::Follower::new(self.config.clone(), waker.clone());
            let covers = Covers::new(self.covers_dir.clone(), &waker);
            self.parts = Some((Link::new(self.connect.clone(), waker), covers));
        }
        let latest = self.link().take_latest();
        if let Some(status) = latest.status {
            self.accept(ui, status);
        }
        if let Some((position, levels)) = latest.frame {
            self.levels = levels;
            if self.position_held.is_none() {
                self.position = position;
            }
        }
        while let Ok(event) = self.link().events.try_recv() {
            match event {
                Event::Details(track, details) => {
                    self.details.insert(track, details);
                }
                Event::Results(serial, source, page, result) => {
                    self.found.add(serial, source, page, result);
                }
                Event::Collection(id, videos) => self.show_videos(&id, videos),
                Event::Saved(Ok(path)) => save::notify_saved(ui, "封面", &path),
                Event::Saved(Err(e)) => {
                    notify(ui, Tone::Danger, &format!("封面保存失败：{e}"));
                }
                Event::Error(error) => {
                    self.settings_held = None;
                    if self.status.is_some() {
                        notify(ui, Tone::Danger, &error);
                    }
                    self.connection_error = Some(error);
                }
            }
        }
        for held in [&mut self.settings_held, &mut self.position_held] {
            match *held {
                Some(until) if until > now => ui.request_repaint_after(until - now),
                _ => *held = None,
            }
        }
        if self.settings_held.is_none()
            && let Some(status) = &mut self.status
        {
            status.settings = self.reported.clone();
        }
        if let Some(look) = self.follower.as_ref().and_then(gtk::Follower::latest) {
            self.system = look;
        }
        let look = match self.status.as_ref().map(|s| s.settings.appearance) {
            None | Some(Appearance::System) => self.system,
            Some(Appearance::Dark) => DARK,
            Some(Appearance::Light) => LIGHT,
        };
        self.look = look;
        if self.themed != Some(look) {
            self.themed = Some(look);
            ui.set_theme(look.theme());
        }
    }

    fn accept(&mut self, ui: &mut Ui<'_>, mut status: Box<Status>) {
        let first = self.status.is_none();
        if first && !status.settings.onboarded {
            self.panels = vec![Panel::Onboarding];
        }
        let before = self.status.as_ref().and_then(|s| s.error.as_ref());
        if let Some(error) = &status.error
            && before != Some(error)
            // 封面上会标出来，不用再通知
            && (status.offline().is_none() || !self.panels.is_empty())
        {
            notify(ui, Tone::Danger, error);
        }
        self.follow_downloads(ui, &status);
        self.notice_collections(ui, &status);
        self.reported = status.settings.clone();
        if let (Some(_), Some(old)) = (self.settings_held, &self.status) {
            status.settings = old.settings.clone();
        }
        if self.position_held.is_none() {
            self.position = status.position;
        }
        let ids: Vec<TrackId> = status
            .favorites
            .iter()
            .map(|f| TrackId::from(&f.track))
            .collect();
        if self.pruned.as_ref() != Some(&ids) {
            self.covers().prune(&status.favorites);
            self.pruned = Some(ids);
        }
        self.connection_error = None;
        self.status = Some(status);
        self.follow_login(ui);
    }

    /// 换歌时窗口的颜色慢慢过渡。
    fn backdrop_colors(&mut self, ui: &mut Ui<'_>) {
        let target = self.current_cover().map_or(self.look.top, |c| c.tint);
        let motion = Motion::new(0.7);
        self.tint = Color {
            r: ui.animate_with("tint-r", target.r, motion),
            g: ui.animate_with("tint-g", target.g, motion),
            b: ui.animate_with("tint-b", target.b, motion),
            a: 1.0,
        };
    }

    fn current_cover(&mut self) -> Option<covers::Cover> {
        let status = self.status.as_ref()?;
        let (track, keep) = (status.track.clone()?, status.favorite);
        self.covers().get(&track, covers::Size::Large, keep)
    }

    fn change_settings(&mut self, ui: &Ui<'_>, change: impl FnOnce(&mut Settings)) {
        let Some(status) = &mut self.status else {
            return;
        };
        let before = status.settings.clone();
        change(&mut status.settings);
        if status.settings != before {
            let settings = status.settings.clone();
            if (settings.music_only, settings.sort) != (before.music_only, before.sort) {
                // 已经列出的结果不再准确
                self.found.close();
            }
            self.settings_held = Some(ui.elapsed() + HOLD);
            self.send(Request::SetSettings { settings });
        }
    }

    fn open(&mut self, panel: Panel) {
        self.returned = false;
        self.offsets.retain(|(of, _), _| *of != panel);
        self.panels.push(panel);
    }

    /// 记住列表滚到了哪里，返回时滚回去。同一页有几个列表时用 `which` 区分。
    fn keep_offset(&mut self, ui: &mut Ui<'_>, list: &Response, which: u64) {
        let Some(&panel) = self.panels.last() else {
            return;
        };
        if std::mem::take(&mut self.returned) {
            if let Some(&offset) = self.offsets.get(&(panel, which)) {
                ui.set_scroll_offset(list, offset);
            }
        } else {
            self.offsets.insert((panel, which), ui.scroll_offset(list));
        }
    }

    /// 每次都先显示播放列表。
    fn open_library(&mut self) {
        self.library = Library::Queue;
        self.hovered_row = None;
        self.open(Panel::Library);
    }

    fn leave_favorites(&mut self) {
        self.sliding.clear();
        self.frozen = None;
        self.selecting = false;
        self.selected.clear();
        self.renaming = None;
        self.hovered_row = None;
    }

    /// 回到主界面。
    fn close_all(&mut self) {
        while !self.panels.is_empty() {
            self.close();
        }
    }

    fn close(&mut self) {
        self.returned = true;
        match self.panels.pop() {
            Some(Panel::Library) => self.leave_favorites(),
            Some(Panel::Search) => {
                self.hovered_row = None;
                self.found.picked = None;
            }
            Some(Panel::History) => self.hovered_row = None,
            Some(Panel::Login(_)) => {
                self.qr = None;
                self.send(Request::CancelLogin);
            }
            Some(Panel::Info) => self.info = None,
            Some(Panel::Collection) => {
                self.opened = None;
                self.hovered_row = None;
            }
            _ => {}
        }
    }

    fn escape(&mut self) {
        if self.renaming.take().is_some() {
            return;
        }
        if self.selecting {
            self.selecting = false;
            self.selected.clear();
        } else if self.panels.last() == Some(&Panel::Search) && self.found.picked.is_some() {
            self.found.picked = None;
        } else if self.panels.last() != Some(&Panel::Onboarding) {
            self.close();
        }
    }

    fn start_fm(&mut self, query: &str) {
        self.panels.clear();
        self.send(Request::Fm {
            query: query.trim().to_owned(),
        });
    }

    fn describe_mode(&self) -> String {
        match &self.status().mode {
            Mode::Fm { query } => format!("随机 FM：{query}"),
            Mode::Results { query } => format!("搜索结果：{query}"),
            Mode::Favorites { group: Some(group) } => format!("收藏：{group}"),
            Mode::Favorites { group: None } => "全部收藏".into(),
        }
    }

    fn playing(&self) -> bool {
        matches!(
            self.status().playback,
            Playback::Playing | Playback::Loading
        )
    }

    fn connecting(&self, ui: &mut Ui<'_>) {
        let text = self.connection_error.as_deref().unwrap_or("正在连接后台…");
        ui.column()
            .absolute()
            .inset(0)
            .p(40)
            .center()
            .drag_window()
            .children(|ui| {
                ui.text(text).muted().text_align(cpui::Align::Center);
            });
    }
}

/// 窗口顶部的一条提示，宽度跟着文字走，太长才换行。
fn notify(ui: &mut Ui<'_>, tone: Tone, text: &str) {
    let (padding, icon, gap) = (14.0, 16.0, 8.0);
    let font = cpui::Font::ui(ui.theme().font_size);
    let width = ui.font_system().measure(font, text).ceil() + 1.0;
    // 普通提示前面没有图标
    let mark = if tone == Tone::Neutral {
        0.0
    } else {
        icon + gap
    };
    let room = ui.window_size().0 - 28.0;
    ui.set_toast_width((width + mark + 2.0 * padding).min(room));
    ui.toast(text)
        .key("notice")
        .tone(tone)
        .icon_size(icon)
        .panel(|s| s.px(padding).py(9).gap(gap).rounded(19))
        .duration(Duration::from_millis(2400));
}

/// 窗口的底：上下渐变，顶部染一点封面的颜色，外面一圈细线。
fn backdrop(ui: &mut Ui<'_>, look: &Look, tint: Option<Color>) {
    ui.row().absolute().inset(0).children(|ui| {
        ui.canvas(Sizing::FILL, Sizing::FILL)
            .pointer_events_none()
            .paint(|p| {
                let (w, h) = p.size();
                let area = Rect::new(0.0, 0.0, w, h);
                let mut shape = Path::new();
                shape.rounded_rect(area, RADIUS);
                let down = GradientShape::Linear(180.0);
                let stops = [
                    ColorStop::new(look.top, 0.0),
                    ColorStop::new(look.bottom, 1.0),
                ];
                p.fill_path_gradient(&shape, FillRule::NonZero, down, &stops, area);
                if let Some(tint) = tint {
                    let glow = Rect::new(-0.8 * w, -0.68 * h, 2.6 * w, 1.24 * h);
                    let stops = [
                        ColorStop::new(tint.alpha(look.wash), 0.0),
                        ColorStop::new(tint.alpha(0.0), 1.0),
                    ];
                    p.fill_path_gradient(
                        &shape,
                        FillRule::NonZero,
                        GradientShape::Radial,
                        &stops,
                        glow,
                    );
                }
                let mut edge = Path::new();
                edge.rounded_rect(Rect::new(0.5, 0.5, w - 1.0, h - 1.0), RADIUS - 0.5);
                p.stroke_path(&edge, cpui::StrokeStyle::new(1.0), look.border);
            });
    });
}

struct IconButton<'a> {
    glyph: Glyph,
    label: &'a str,
    size: f32,
    icon: f32,
    color: Color,
    /// 指针移上来之后的颜色。
    lit: Color,
    background: Option<Color>,
    round: bool,
    enabled: bool,
}

impl<'a> IconButton<'a> {
    fn new(look: &Look, glyph: Glyph, label: &'a str) -> Self {
        Self {
            glyph,
            label,
            size: 40.0,
            icon: 20.0,
            color: look.dim,
            lit: look.ink,
            background: None,
            round: true,
            enabled: true,
        }
    }

    fn size(mut self, size: f32, icon: f32) -> Self {
        (self.size, self.icon) = (size, icon);
        self
    }

    fn color(mut self, color: Color) -> Self {
        (self.color, self.lit) = (color, color);
        self
    }

    fn show(self, ui: &mut Ui<'_>, look: &Look) -> Response {
        let size = self.size;
        let radius = if self.round { size / 2.0 } else { 10.0 };
        let canvas = ui
            .canvas(size, size)
            .keys(&[Key::Enter, Key::Space])
            .rounded(radius)
            .aria_role(Role::Button)
            .aria_label(self.label);
        let response = canvas.paint(|p: &mut Painter<'_>| {
            let r = p.response();
            let hovered = r.hovered() && self.enabled;
            let area = Rect::new(0.0, 0.0, size, size);
            if let Some(color) = self.background {
                p.rounded(area, radius, color);
            }
            if hovered {
                p.rounded(area, radius, look.hover);
            }
            let icon = if r.pressed() {
                self.icon * 0.92
            } else {
                self.icon
            };
            let at = (size - icon) / 2.0;
            let color = if hovered { self.lit } else { self.color };
            let color = if self.enabled {
                color
            } else {
                color.alpha(color.a * 0.4)
            };
            draw::glyph(p, self.glyph, Rect::new(at, at, icon, icon), color);
        });
        if response.hovered() && self.enabled {
            ui.set_cursor(CursorIcon::Pointer);
        }
        ui.tooltip(&response, self.label);
        response
    }
}

/// 鼠标点击，或者选中后按回车、空格。
fn activated(ui: &Ui<'_>, response: &Response) -> bool {
    response.clicked()
        || ui.key_pressed_on(response, Key::Enter)
        || ui.key_pressed_on(response, Key::Space)
}

/// 滑块的圆钮。
fn knob(p: &mut Painter<'_>, x: f32, y: f32, r: f32) {
    p.rounded(
        Rect::new(x - r - 0.5, y - r, r * 2.0 + 1.0, r * 2.0 + 1.5),
        r + 0.5,
        look::BLACK.alpha(0.22),
    );
    p.rounded(Rect::new(x - r, y - r, r * 2.0, r * 2.0), r, WHITE);
}
