use std::env;
use std::fs;
use std::path::{Path, PathBuf};

use crate::error::Result;

/// XDG-compliant paths matching legacy `NEMbox/const.py`.
#[derive(Debug, Clone)]
pub struct AppPaths {
    pub conf_dir: PathBuf,
    pub config_path: PathBuf,
    pub cache_dir: PathBuf,
    pub download_dir: PathBuf,
    pub data_dir: PathBuf,
    pub cookie_path: PathBuf,
    pub log_path: PathBuf,
    pub storage_path: PathBuf,
    pub runtime_dir: PathBuf,
    pub socket_path: PathBuf,
    pub lock_path: PathBuf,
}

impl AppPaths {
    pub fn resolve() -> Self {
        let home = env::var_os("HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("."));

        let conf_dir = match env::var_os("XDG_CONFIG_HOME") {
            Some(xdg) if !xdg.is_empty() => PathBuf::from(xdg).join("netease-musicbox"),
            _ => home.join(".netease-musicbox"),
        };
        let config_path = conf_dir.join("config.json");

        let (cache_dir, download_dir) = match env::var_os("XDG_CACHE_HOME") {
            Some(xdg) if !xdg.is_empty() => {
                let c = PathBuf::from(xdg).join("netease-musicbox");
                let dl = c.join("cached");
                (c, dl)
            }
            _ => (conf_dir.clone(), conf_dir.join("cached")),
        };

        let data_dir = match env::var_os("XDG_DATA_HOME") {
            Some(xdg) if !xdg.is_empty() => PathBuf::from(xdg).join("netease-musicbox"),
            _ => conf_dir.clone(),
        };
        let cookie_path = data_dir.join("cookie.txt");
        let log_path = data_dir.join("musicbox.log");
        let storage_path = data_dir.join("database.json");

        let runtime_base = match env::var_os("XDG_RUNTIME_DIR") {
            Some(xdg) if !xdg.is_empty() => PathBuf::from(xdg),
            _ => PathBuf::from("/tmp"),
        };
        let runtime_dir = runtime_base.join("netease-musicbox");
        let uid = rustix::process::getuid().as_raw();
        let socket_path = runtime_dir.join(format!("musicboxd-{uid}.sock"));
        let lock_path = runtime_dir.join(format!("musicboxd-{uid}.lock"));

        Self {
            conf_dir,
            config_path,
            cache_dir,
            download_dir,
            data_dir,
            cookie_path,
            log_path,
            storage_path,
            runtime_dir,
            socket_path,
            lock_path,
        }
    }

    /// Build isolated paths rooted inside `root` (for tests or custom profiles).
    pub fn from_root(root: impl AsRef<Path>) -> Self {
        let r = root.as_ref();
        let conf_dir = r.join("config");
        let cache_dir = r.join("cache");
        let data_dir = r.join("data");
        let runtime_dir = r.join("runtime");
        Self {
            config_path: conf_dir.join("config.json"),
            download_dir: cache_dir.join("cached"),
            cookie_path: data_dir.join("cookie.txt"),
            log_path: data_dir.join("musicbox.log"),
            storage_path: data_dir.join("database.json"),
            socket_path: runtime_dir.join("musicboxd.sock"),
            lock_path: runtime_dir.join("musicboxd.lock"),
            conf_dir,
            cache_dir,
            data_dir,
            runtime_dir,
        }
    }

    pub fn ensure_dirs(&self) -> Result<()> {
        fs::create_dir_all(&self.conf_dir)?;
        fs::create_dir_all(&self.cache_dir)?;
        fs::create_dir_all(&self.download_dir)?;
        fs::create_dir_all(&self.data_dir)?;
        fs::create_dir_all(&self.runtime_dir)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(&self.runtime_dir, fs::Permissions::from_mode(0o700));
        }
        Ok(())
    }
}
