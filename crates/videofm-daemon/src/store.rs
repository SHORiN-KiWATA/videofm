//! 收藏、设置、历史和登录信息的存取。

use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize, de::DeserializeOwned};
use videofm_core::protocol::TrackId;
use videofm_core::{Favorite, Settings, Track};

use crate::session::Session;

/// Bilibili 的登录信息。`cookie` 等同于密码，不能出现在日志和状态里。
#[derive(Clone, Serialize, Deserialize)]
pub struct Account {
    pub name: String,
    pub cookie: String,
}

pub struct Store {
    settings: PathBuf,
    favorites: PathBuf,
    searches: PathBuf,
    played: PathBuf,
    disliked: PathBuf,
    account: PathBuf,
    browser: PathBuf,
    session: PathBuf,
    albums: PathBuf,
}

impl Store {
    pub fn new(config_dir: &Path, data_dir: &Path) -> Self {
        Self {
            settings: config_dir.join("settings.json"),
            favorites: data_dir.join("favorites.json"),
            searches: data_dir.join("searches.json"),
            played: data_dir.join("played.json"),
            disliked: data_dir.join("disliked.json"),
            account: data_dir.join("bilibili.json"),
            browser: data_dir.join("youtube.json"),
            session: data_dir.join("session.json"),
            albums: data_dir.join("collections"),
        }
    }

    pub fn load(&self) -> io::Result<(Settings, Vec<Favorite>)> {
        let settings = read(&self.settings)?.unwrap_or_default();
        Ok((settings, read(&self.favorites)?.unwrap_or_default()))
    }

    pub fn load_searches(&self) -> io::Result<Vec<String>> {
        Ok(read(&self.searches)?.unwrap_or_default())
    }

    pub fn save_searches(&self, searches: &[String]) -> io::Result<()> {
        write(&self.searches, searches)
    }

    pub fn load_played(&self) -> io::Result<Vec<Track>> {
        Ok(read(&self.played)?.unwrap_or_default())
    }

    pub fn save_played(&self, played: &[Track]) -> io::Result<()> {
        write(&self.played, played)
    }

    /// 旧版只记了编号，标题等是空的。
    pub fn load_disliked(&self) -> io::Result<Vec<Track>> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Saved {
            Full(Track),
            Id(TrackId),
        }
        let saved: Vec<Saved> = read(&self.disliked)?.unwrap_or_default();
        let fill = |saved| match saved {
            Saved::Full(track) => track,
            Saved::Id(TrackId { source, id }) => Track {
                id,
                source,
                title: String::new(),
                artist: String::new(),
                duration: 0,
                url: String::new(),
                cover_url: String::new(),
                part: 0,
                online: None,
                collection: None,
            },
        };
        Ok(saved.into_iter().map(fill).collect())
    }

    pub fn save_disliked(&self, disliked: &[Track]) -> io::Result<()> {
        write(&self.disliked, disliked)
    }

    pub fn load_account(&self) -> io::Result<Option<Account>> {
        read(&self.account)
    }

    pub fn save_account(&self, account: Option<&Account>) -> io::Result<()> {
        match account {
            Some(account) => write_with(&self.account, account, true),
            None => remove(&self.account),
        }
    }

    /// 用哪个浏览器里的 YouTube 登录。
    pub fn load_browser(&self) -> io::Result<Option<String>> {
        read(&self.browser)
    }

    pub fn save_browser(&self, browser: Option<&str>) -> io::Result<()> {
        match browser {
            Some(browser) => write(&self.browser, browser),
            None => remove(&self.browser),
        }
    }

    pub fn load_session(&self) -> io::Result<Option<Session>> {
        read(&self.session)
    }

    pub fn save_session(&self, session: &Session) -> io::Result<()> {
        write(&self.session, session)
    }

    /// 合集 `id` 里的视频存在哪里。编号用作文件名，不认识的写法一律不存。
    fn album(&self, id: &str) -> Option<PathBuf> {
        let number = id.strip_prefix("season/")?;
        let valid = !number.is_empty() && number.bytes().all(|b| b.is_ascii_digit());
        valid.then(|| self.albums.join(format!("season-{number}.json")))
    }

    pub fn load_album(&self, id: &str) -> io::Result<Option<Vec<Track>>> {
        self.album(id).map_or(Ok(None), |path| read(&path))
    }

    pub fn save_album(&self, id: &str, videos: &[Track]) -> io::Result<()> {
        self.album(id).map_or(Ok(()), |path| write(&path, videos))
    }

    pub fn remove_album(&self, id: &str) -> io::Result<()> {
        self.album(id).map_or(Ok(()), |path| remove(&path))
    }

    pub fn save_settings(&self, settings: &Settings) -> io::Result<()> {
        write(&self.settings, settings)
    }

    pub fn save_favorites(&self, favorites: &[Favorite]) -> io::Result<()> {
        write(&self.favorites, favorites)
    }
}

fn remove(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

/// 读不懂的文件改名留底，免得随后被覆盖。其他读取错误直接报出来。
fn read<T: DeserializeOwned>(path: &Path) -> io::Result<Option<T>> {
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    match serde_json::from_slice(&bytes) {
        Ok(value) => Ok(Some(value)),
        Err(e) => {
            let mut backup = path.with_extension("broken.json");
            let mut n = 1;
            while backup.exists() {
                n += 1;
                backup = path.with_extension(format!("broken{n}.json"));
            }
            fs::rename(path, &backup)?;
            eprintln!(
                "{} 无法识别（{e}），已改名为 {}",
                path.display(),
                backup.display()
            );
            Ok(None)
        }
    }
}

fn write<T: Serialize + ?Sized>(path: &Path, value: &T) -> io::Result<()> {
    write_with(path, value, false)
}

/// 先写临时文件再改名，中途断电也不会丢掉旧内容。`private` 表示只让本用户读写。
fn write_with<T: Serialize + ?Sized>(path: &Path, value: &T, private: bool) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let temp = path.with_extension("tmp");
    let mut options = fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    if private {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    #[cfg(not(unix))]
    let _ = private;
    let mut file = options.open(&temp)?;
    file.write_all(&serde_json::to_vec_pretty(value)?)?;
    file.sync_all()?;
    fs::rename(temp, path)
}
