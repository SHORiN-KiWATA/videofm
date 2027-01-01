//! 托盘图标。由后台显示，所以关掉窗口后也在。

use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::thread;

use ksni::blocking::TrayMethods;
use ksni::menu::StandardItem;
use ksni::{Icon, MenuItem, ToolTip};
use videofm_core::protocol::Request;
use videofm_daemon::{Handle, Now};

const ICON_SIZE: i32 = 48;
const MAX_TITLE: usize = 24;

struct Tray {
    handle: Handle,
    exe: PathBuf,
    now: Now,
    icon: Icon,
}

/// 显示托盘图标。桌面没有托盘时照常运行，以后出现了再显示。
pub fn show(handle: Handle, exe: PathBuf) {
    let mut data = videofm_gui::icon();
    for pixel in data.chunks_exact_mut(4) {
        // RGBA 换成 ARGB
        pixel.rotate_right(1);
    }
    let tray = Tray {
        handle: handle.clone(),
        exe,
        now: Now::default(),
        icon: Icon {
            width: ICON_SIZE,
            height: ICON_SIZE,
            data,
        },
    };
    thread::spawn(move || {
        let tray = match tray.assume_sni_available(true).spawn() {
            Ok(tray) => tray,
            Err(e) => return eprintln!("无法显示托盘图标：{e}"),
        };
        for now in handle.observe() {
            tray.update(|tray| tray.now = now);
        }
    });
}

impl Tray {
    /// 打开窗口，已经开着就叫到前面。
    fn open(&self) {
        let mut command = Command::new(&self.exe);
        command
            .arg("gui")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .env_remove("DESKTOP_STARTUP_ID")
            .env_remove("XDG_ACTIVATION_TOKEN")
            .process_group(0);
        if let Some(token) = ksni::current_xdg_activation_token() {
            command.env("XDG_ACTIVATION_TOKEN", token);
        }
        match command.spawn() {
            Ok(mut window) => {
                thread::spawn(move || window.wait());
            }
            Err(e) => eprintln!("无法打开窗口：{e}"),
        }
    }

    fn title(&self) -> Option<String> {
        let title = self.now.title.as_ref()?;
        let mut short: String = title.chars().take(MAX_TITLE).collect();
        if short.len() < title.len() {
            short.push('…');
        }
        Some(short)
    }
}

fn item(label: &str, act: impl Fn(&Tray) + Send + 'static) -> MenuItem<Tray> {
    StandardItem {
        // 下划线在菜单里表示快捷键
        label: label.replace('_', "__"),
        activate: Box::new(move |tray: &mut Tray| act(tray)),
        ..StandardItem::default()
    }
    .into()
}

impl ksni::Tray for Tray {
    fn id(&self) -> String {
        "videofm".into()
    }

    fn title(&self) -> String {
        videofm_gui::NAME.into()
    }

    fn icon_name(&self) -> String {
        "videofm".into()
    }

    fn icon_pixmap(&self) -> Vec<Icon> {
        vec![self.icon.clone()]
    }

    fn tool_tip(&self) -> ToolTip {
        ToolTip {
            title: videofm_gui::NAME.into(),
            description: self.title().unwrap_or_default(),
            ..ToolTip::default()
        }
    }

    fn activate(&mut self, _x: i32, _y: i32) {
        self.open();
    }

    fn secondary_activate(&mut self, _x: i32, _y: i32) {
        self.handle.request(Request::Toggle);
    }

    fn menu(&self) -> Vec<MenuItem<Self>> {
        let mut menu = Vec::new();
        if let Some(title) = self.title() {
            menu.push(
                StandardItem {
                    label: title.replace('_', "__"),
                    enabled: false,
                    ..StandardItem::default()
                }
                .into(),
            );
            menu.push(MenuItem::Separator);
        }
        let toggle = if self.now.playing { "暂停" } else { "播放" };
        menu.extend([
            item("打开窗口", Tray::open),
            item(toggle, |tray| {
                tray.handle.request(Request::Toggle);
            }),
            item("下一首", |tray| {
                tray.handle.request(Request::Next);
            }),
            MenuItem::Separator,
            item("退出", |tray| {
                tray.handle.request(Request::Quit);
            }),
        ]);
        menu
    }
}
