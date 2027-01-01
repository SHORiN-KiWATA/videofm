use std::env;
use std::fs;
use std::path::PathBuf;

#[derive(Debug, Clone)]
pub struct AppPaths {
    pub runtime_dir: PathBuf,
    pub state_dir: PathBuf,
    pub config_dir: PathBuf,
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

        Ok(Self {
            runtime_dir,
            state_dir,
            config_dir,
        })
    }

    pub fn ensure_dirs(&self) -> Result<(), String> {
        fs::create_dir_all(&self.runtime_dir)
            .map_err(|e| format!("failed to create runtime dir {:?}: {e}", self.runtime_dir))?;
        fs::create_dir_all(&self.state_dir)
            .map_err(|e| format!("failed to create state dir {:?}: {e}", self.state_dir))?;
        fs::create_dir_all(&self.config_dir)
            .map_err(|e| format!("failed to create config dir {:?}: {e}", self.config_dir))?;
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
}
