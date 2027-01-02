//! 保存文件用的目录和文件名。

use std::fs;
use std::path::{Path, PathBuf};

use crate::Track;

/// 用户的下载目录。`config` 是配置目录，一般是 `~/.config`。
pub fn downloads(config: &Path) -> PathBuf {
    let home = std::env::home_dir().unwrap_or_default();
    let list = fs::read_to_string(config.join("user-dirs.dirs")).unwrap_or_default();
    let chosen = list.lines().find_map(|line| {
        let value = line.trim().strip_prefix("XDG_DOWNLOAD_DIR=")?;
        let value = value.trim_matches('"');
        Some(match value.strip_prefix("$HOME") {
            Some(rest) => home.join(rest.trim_start_matches('/')),
            None => PathBuf::from(value),
        })
    });
    chosen
        .filter(|path| path.is_absolute())
        .unwrap_or_else(|| home.join("Downloads"))
}

/// 用标题作文件名，不含扩展名。`part` 是分集的标题。
pub fn stem(track: &Track, part: Option<&str>) -> String {
    let mut name = track.title.clone();
    if let Some(part) = part {
        name += &format!(" P{:02} {part}", track.part + 1);
    }
    let safe = name.chars().map(|c| match c {
        '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => '_',
        c if c.is_control() => ' ',
        c => c,
    });
    // 文件名最多 255 字节，给扩展名和序号留些余地
    let mut short = String::new();
    for c in safe {
        if short.len() + c.len_utf8() > 200 {
            break;
        }
        short.push(c);
    }
    match short.trim_matches([' ', '.']) {
        "" => track.id.clone(),
        name => name.to_owned(),
    }
}

/// 目录里还没有用过的文件名，已经有了就在后面加序号。
pub fn unused(folder: &Path, stem: &str, extension: &str) -> PathBuf {
    let first = folder.join(format!("{stem}.{extension}"));
    std::iter::once(first)
        .chain((1..).map(|n| folder.join(format!("{stem} ({n}).{extension}"))))
        .find(|path| !path.exists())
        .expect("序号用不完")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Source;

    #[test]
    fn names_are_safe() {
        let mut track = Track {
            id: "id".into(),
            source: Source::Bilibili,
            title: "../a/b: \"c\"?".into(),
            artist: String::new(),
            duration: 1,
            part: 1,
            online: None,
            collection: None,
            url: String::new(),
            cover_url: String::new(),
        };
        assert_eq!(stem(&track, None), "_a_b_ _c__");
        assert!(stem(&track, Some("下")).ends_with(" P02 下"));
        track.title = "长".repeat(200);
        assert!(stem(&track, None).len() <= 200);
        track.title = "..".into();
        assert_eq!(stem(&track, None), "id");
    }
}
