use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

const MAX_COVER_FILES: usize = 50;
const MAX_COVER_BYTES: u64 = 20 * 1024 * 1024; // 20 MiB

#[derive(Debug, Clone)]
pub struct AppPaths {
    pub runtime_dir: PathBuf,
    pub state_dir: PathBuf,
    pub config_dir: PathBuf,
    pub cache_dir: PathBuf,
}

impl AppPaths {
    pub fn resolve() -> Result<Self, String> {
        let runtime_dir = if let Ok(v) = env::var("YBCM_RUNTIME_DIR") {
            PathBuf::from(v)
        } else if let Ok(v) = env::var("XDG_RUNTIME_DIR") {
            PathBuf::from(v).join("ybcm")
        } else {
            let user = env::var("USER").unwrap_or_else(|_| "default".to_string());
            env::temp_dir().join(format!("ybcm-{user}"))
        };

        let home = env::var("HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|_| env::temp_dir());

        let state_dir = if let Ok(v) = env::var("YBCM_STATE_DIR") {
            PathBuf::from(v)
        } else if let Ok(v) = env::var("XDG_STATE_HOME") {
            PathBuf::from(v).join("ybcm")
        } else {
            home.join(".local/state/ybcm")
        };

        let config_dir = if let Ok(v) = env::var("YBCM_CONFIG_DIR") {
            PathBuf::from(v)
        } else if let Ok(v) = env::var("XDG_CONFIG_HOME") {
            PathBuf::from(v).join("ybcm")
        } else {
            home.join(".config/ybcm")
        };

        let cache_dir = if let Ok(v) = env::var("YBCM_CACHE_DIR") {
            PathBuf::from(v)
        } else if let Ok(v) = env::var("XDG_CACHE_HOME") {
            PathBuf::from(v).join("ybcm")
        } else {
            home.join(".cache/ybcm")
        };

        Ok(Self {
            runtime_dir,
            state_dir,
            config_dir,
            cache_dir,
        })
    }

    pub fn ensure_dirs(&self) -> Result<(), String> {
        for (label, dir) in [
            ("runtime", &self.runtime_dir),
            ("state", &self.state_dir),
            ("config", &self.config_dir),
            ("cache", &self.cache_dir),
            ("covers", &self.covers_dir()),
        ] {
            fs::create_dir_all(dir)
                .map_err(|e| format!("failed to create {label} dir {:?}: {e}", dir))?;
        }
        Ok(())
    }

    pub fn daemon_socket(&self) -> PathBuf {
        self.runtime_dir.join("daemon.sock")
    }

    pub fn mpv_socket(&self) -> PathBuf {
        self.runtime_dir.join("mpv.sock")
    }

    pub fn daemon_pid_file(&self) -> PathBuf {
        self.runtime_dir.join("daemon.pid")
    }

    pub fn state_file(&self) -> PathBuf {
        self.state_dir.join("state.json")
    }

    pub fn search_cache_file(&self) -> PathBuf {
        self.state_dir.join("last_search.json")
    }

    pub fn config_file(&self) -> PathBuf {
        self.config_dir.join("config.json")
    }

    pub fn covers_dir(&self) -> PathBuf {
        self.cache_dir.join("covers")
    }

    pub fn cover_cache_path(&self, key: &str) -> PathBuf {
        let sanitized: String = key
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                    c
                } else {
                    '_'
                }
            })
            .take(64)
            .collect();
        self.covers_dir().join(format!("{sanitized}.img"))
    }

    pub fn prune_cover_cache(&self) {
        prune_dir_lru(&self.covers_dir(), MAX_COVER_FILES, MAX_COVER_BYTES);
    }
}

pub fn prune_dir_lru(dir: &Path, max_files: usize, max_bytes: u64) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut items: Vec<(PathBuf, u64, SystemTime)> = Vec::new();
    let mut total_bytes: u64 = 0;

    for entry in entries.flatten() {
        let path = entry.path();
        if let Ok(meta) = entry.metadata()
            && meta.is_file()
        {
            let size = meta.len();
            let mtime = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
            total_bytes = total_bytes.saturating_add(size);
            items.push((path, size, mtime));
        }
    }

    if items.len() <= max_files && total_bytes <= max_bytes {
        return;
    }

    // Oldest first
    items.sort_by_key(|(_, _, mtime)| *mtime);
    let mut count = items.len();
    for (path, size, _) in items {
        if count <= max_files && total_bytes <= max_bytes {
            break;
        }
        if fs::remove_file(&path).is_ok() {
            count = count.saturating_sub(1);
            total_bytes = total_bytes.saturating_sub(size);
        }
    }
}
