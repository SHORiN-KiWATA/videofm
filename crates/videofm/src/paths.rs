//! 各类文件放在哪里。

use std::env;
use std::io;
use std::path::PathBuf;
use std::time::UNIX_EPOCH;

pub struct Paths {
    pub config: PathBuf,
    pub data: PathBuf,
    pub cache: PathBuf,
    pub runtime: PathBuf,
    /// 改名前的配置、数据和运行目录。
    pub old: [PathBuf; 3],
    /// 用户的配置目录，系统配色从这里读取。
    pub user_config: PathBuf,
    /// 当前程序文件。启动时就取，被升级替换后再取会带上「已删除」的标记。
    pub exe: PathBuf,
    /// 当前程序文件的修改时间，用来比较新旧。启动时就取，之后文件可能被升级替换。
    pub stamp: u128,
}

impl Paths {
    pub fn new() -> io::Result<Self> {
        let config = base("XDG_CONFIG_HOME", ".config")?;
        let data = base("XDG_DATA_HOME", ".local/share")?;
        let cache = base("XDG_CACHE_HOME", ".cache")?;
        let runtime = match absolute("XDG_RUNTIME_DIR") {
            Some(dir) => dir,
            None => base("XDG_STATE_HOME", ".local/state")?,
        };
        Ok(Self {
            old: [&config, &data, &runtime].map(|dir| dir.join("ybfm")),
            config: config.join("videofm"),
            user_config: config,
            data: data.join("videofm"),
            cache: cache.join("videofm"),
            runtime: runtime.join("videofm"),
            exe: env::current_exe()?,
            stamp: stamp()?,
        })
    }

    pub fn socket(&self) -> PathBuf {
        self.runtime.join("daemon.sock")
    }

    pub fn covers(&self) -> PathBuf {
        self.cache.join("covers")
    }

    pub fn lock(&self) -> PathBuf {
        self.runtime.join("daemon.lock")
    }

    /// 正在运行的后台的 `stamp`。
    pub fn build(&self) -> PathBuf {
        self.runtime.join("daemon.build")
    }

    pub fn log(&self) -> PathBuf {
        self.runtime.join("daemon.log")
    }
}

fn stamp() -> io::Result<u128> {
    let modified = env::current_exe()?.metadata()?.modified()?;
    Ok(modified
        .duration_since(UNIX_EPOCH)
        .map_err(io::Error::other)?
        .as_nanos())
}

fn absolute(name: &str) -> Option<PathBuf> {
    env::var_os(name)
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
}

fn base(name: &str, fallback: &str) -> io::Result<PathBuf> {
    absolute(name)
        .or_else(|| env::home_dir().map(|home| home.join(fallback)))
        .ok_or_else(|| io::Error::other("未找到用户目录"))
}
