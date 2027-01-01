//! 读取并跟随系统的 GTK 配色。

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::mpsc::{Receiver, channel};
use std::thread;
use std::time::Duration;

use cpui::{Color, Waker};
use notify::{RecommendedWatcher, RecursiveMode, Watcher};

use crate::look::{BLACK, DARK, LIGHT, Look, WHITE};

/// 一次换色会连着改好几个文件，等它们都写完。
const SETTLE: Duration = Duration::from_millis(150);
/// `@import` 最多套几层。
const DEPTH: usize = 8;

/// 跟着配色文件变化，停止使用时自动结束。
pub struct Follower {
    changes: Receiver<Look>,
    _watcher: RecommendedWatcher,
}

impl Follower {
    /// `config` 是用户的配置目录，一般为 `~/.config`。
    pub fn new(config: PathBuf, waker: Waker) -> Option<Self> {
        let (changed, events) = channel();
        let mut watcher = notify::recommended_watcher(move |event: notify::Result<_>| {
            if event.is_ok_and(|e: notify::Event| !e.kind.is_access()) {
                let _ = changed.send(());
            }
        })
        .ok()?;
        // 系统的深浅色和强调色存在 dconf 里
        for dir in ["gtk-4.0", "gtk-3.0", "dconf"] {
            let _ = watcher.watch(&config.join(dir), RecursiveMode::NonRecursive);
        }
        let (sender, changes) = channel();
        thread::spawn(move || {
            let mut last = None;
            while events.recv().is_ok() {
                while events.recv_timeout(SETTLE).is_ok() {}
                let look = load(&config);
                if last != Some(look) {
                    last = Some(look);
                    if sender.send(look).is_err() {
                        return;
                    }
                    waker.wake();
                }
            }
        });
        Some(Self {
            changes,
            _watcher: watcher,
        })
    }

    pub fn latest(&self) -> Option<Look> {
        self.changes.try_iter().last()
    }
}

/// 优先用 GTK 4 的自定义颜色，其次 GTK 3，都没有就按系统的深浅色和强调色。
pub fn load(config: &Path) -> Look {
    ["gtk-4.0", "gtk-3.0"]
        .iter()
        .find_map(|dir| {
            let mut colors = Colors::default();
            colors.read(&config.join(dir).join("gtk.css"), DEPTH);
            colors.look()
        })
        .unwrap_or_else(from_settings)
}

fn from_settings() -> Look {
    let get = |key: &str| {
        let output = Command::new("gsettings")
            .args(["get", "org.gnome.desktop.interface", key])
            .output();
        output.map_or(String::new(), |o| {
            let text = String::from_utf8_lossy(&o.stdout);
            text.trim().trim_matches('\'').to_owned()
        })
    };
    let dark = match get("color-scheme").as_str() {
        "prefer-dark" => true,
        "prefer-light" => false,
        _ => get("gtk-theme").ends_with("-dark"),
    };
    let base = if dark { DARK } else { LIGHT };
    let accent = match get("accent-color").as_str() {
        "blue" => 0x3584e4,
        "teal" => 0x2190a4,
        "green" => 0x3a944a,
        "yellow" => 0xc88800,
        "orange" => 0xed5b00,
        "red" => 0xe62d42,
        "pink" => 0xd56199,
        "purple" => 0x9141ac,
        "slate" => 0x6f8396,
        _ => return base,
    };
    base.with_accent(Color::hex(accent), WHITE)
}

#[derive(Default)]
struct Colors(HashMap<String, String>);

impl Colors {
    fn read(&mut self, file: &Path, depth: usize) {
        let Ok(css) = fs::read_to_string(file) else {
            return;
        };
        for statement in without_comments(&css).split([';', '{', '}']) {
            let statement = statement.trim();
            if let Some(rest) = statement.strip_prefix("@import") {
                let name = rest.trim().trim_start_matches("url(").trim_end_matches(')');
                let name = name.trim_matches(['"', '\'', ' ']);
                let name = name.trim_start_matches("file://");
                if depth > 0
                    && let Some(dir) = file.parent()
                {
                    self.read(&dir.join(name), depth - 1);
                }
            } else if let Some(rest) = statement.strip_prefix("@define-color") {
                if let Some((name, value)) = rest.trim().split_once(char::is_whitespace) {
                    self.0.insert(name.to_owned(), value.trim().to_owned());
                }
            } else if let Some((name, value)) = statement.split_once(':')
                && let Some(name) = name.strip_prefix("--")
            {
                // libadwaita 的新写法：--accent-bg-color: …
                self.0
                    .insert(name.trim().replace('-', "_"), value.trim().to_owned());
            }
        }
    }

    fn get(&self, name: &str) -> Option<Color> {
        self.value(self.0.get(name)?, DEPTH)
    }

    fn value(&self, text: &str, depth: usize) -> Option<Color> {
        let text = text.trim();
        let depth = depth.checked_sub(1)?;
        if let Some(hex) = text.strip_prefix('#') {
            return parse_hex(hex);
        }
        if let Some(name) = text.strip_prefix('@') {
            return self.value(self.0.get(name)?, depth);
        }
        let (function, rest) = text.split_once('(')?;
        let args = arguments(rest.strip_suffix(')')?);
        let number = |i: usize| args.get(i)?.trim().parse::<f32>().ok();
        let color = |i: usize| self.value(args.get(i)?, depth);
        match function.trim() {
            "rgb" | "rgba" => Some(Color {
                r: number(0)? / 255.0,
                g: number(1)? / 255.0,
                b: number(2)? / 255.0,
                a: number(3).unwrap_or(1.0),
            }),
            "var" => {
                let name = args.first()?.trim().strip_prefix("--")?.replace('-', "_");
                self.value(self.0.get(&name)?, depth)
            }
            "alpha" => color(0).and_then(|c| Some(c.alpha(c.a * number(1)?))),
            "mix" => Some(color(0)?.mix(color(1)?, number(2)?)),
            "shade" => {
                let (color, by) = (color(0)?, number(1)?);
                Some(match by < 1.0 {
                    true => color.mix(BLACK, 1.0 - by),
                    false => color.mix(WHITE, (by - 1.0).min(1.0)),
                })
            }
            _ => None,
        }
    }

    fn look(&self) -> Option<Look> {
        let pick = |names: &[&str]| names.iter().find_map(|n| self.get(n));
        let window = pick(&["window_bg_color", "theme_bg_color"])?.alpha(1.0);
        let ink = pick(&["window_fg_color", "theme_fg_color"])?;
        let base = if luminance(window) < luminance(ink) {
            DARK
        } else {
            LIGHT
        };
        let popover = pick(&["popover_bg_color"]).unwrap_or(window).alpha(1.0);
        let look = base.with_surface(window, popover, ink);
        let accent = pick(&["accent_bg_color", "accent_color", "theme_selected_bg_color"]);
        Some(match accent {
            Some(accent) => {
                let on = pick(&["accent_fg_color", "theme_selected_fg_color"]);
                let readable = match luminance(accent) > 0.45 {
                    true => BLACK,
                    false => WHITE,
                };
                look.with_accent(accent.alpha(1.0), on.unwrap_or(readable))
            }
            None => look,
        })
    }
}

fn luminance(c: Color) -> f32 {
    0.2126 * c.r + 0.7152 * c.g + 0.0722 * c.b
}

fn parse_hex(hex: &str) -> Option<Color> {
    let digits: Vec<u32> = hex.chars().map(|c| c.to_digit(16)).collect::<Option<_>>()?;
    let part = |i: usize| match digits.len() {
        3 | 4 => digits.get(i).map(|d| d * 17),
        6 | 8 => Some(digits.get(i * 2)? * 16 + digits.get(i * 2 + 1)?),
        _ => None,
    };
    let unit = |n: u32| n as f32 / 255.0;
    Some(Color {
        r: unit(part(0)?),
        g: unit(part(1)?),
        b: unit(part(2)?),
        a: part(3).map_or(1.0, unit),
    })
}

/// 按最外层的逗号分开。
fn arguments(text: &str) -> Vec<&str> {
    let (mut depth, mut start, mut out) = (0, 0, Vec::new());
    for (i, c) in text.char_indices() {
        match c {
            '(' => depth += 1,
            ')' => depth -= 1,
            ',' if depth == 0 => {
                out.push(&text[start..i]);
                start = i + 1;
            }
            _ => {}
        }
    }
    out.push(&text[start..]);
    out
}

fn without_comments(css: &str) -> String {
    let mut out = String::with_capacity(css.len());
    let mut rest = css;
    while let Some(start) = rest.find("/*") {
        out.push_str(&rest[..start]);
        rest = rest[start..].split_once("*/").map_or("", |(_, r)| r);
    }
    out + rest
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_imports_references_and_functions() {
        let dir = std::env::temp_dir().join(format!("videofm-gtk-{}", std::process::id()));
        fs::create_dir_all(dir.join("gtk-4.0")).unwrap();
        let write = |name: &str, text: &str| fs::write(dir.join("gtk-4.0").join(name), text);
        write(
            "gtk.css",
            "/* @define-color window_bg_color red; */ @import url(\"colors.css\");",
        )
        .unwrap();
        write(
            "colors.css",
            "@define-color base #221f17;\n@define-color window_bg_color @base;
             @define-color window_fg_color rgb(233, 226, 212);
             @define-color accent_bg_color mix(@base, #fff, 0.5);",
        )
        .unwrap();
        let look = load(&dir);
        assert!(look.dark);
        assert_eq!(look.ink, Color::hex(0xe9e2d4));
        assert_eq!(look.accent, Color::hex(0x221f17).mix(WHITE, 0.5));

        write(
            "colors.css",
            ":root { --window-bg-color: #fafafa; --window-fg-color: rgba(0,0,0,0.8); }",
        )
        .unwrap();
        assert!(!load(&dir).dark);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn survives_loops_and_nonsense() {
        let mut colors = Colors::default();
        for (name, value) in [("a", "@b"), ("b", "@a"), ("c", "#12"), ("d", "mix(@a)")] {
            colors.0.insert(name.into(), value.into());
            assert_eq!(colors.get(name), None);
        }
    }
}
