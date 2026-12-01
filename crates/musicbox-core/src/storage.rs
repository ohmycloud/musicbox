use std::fs;
use std::path::{Path, PathBuf};

use tempfile::NamedTempFile;

use crate::error::Result;
use crate::models::{Database, UserInfo};
use crate::paths::AppPaths;

/// Atomic JSON storage matching legacy `NEMbox/storage.py` (`database.json`).
#[derive(Debug, Clone)]
pub struct Storage {
    pub path: PathBuf,
    pub cookie_path: PathBuf,
    pub db: Database,
}

impl Storage {
    pub fn load(paths: &AppPaths) -> Result<Self> {
        paths.ensure_dirs()?;
        Self::load_from_paths(&paths.storage_path, &paths.cookie_path)
    }

    pub fn load_from_paths(
        storage_path: impl AsRef<Path>,
        cookie_path: impl AsRef<Path>,
    ) -> Result<Self> {
        let path = storage_path.as_ref().to_path_buf();
        let cookie_path = cookie_path.as_ref().to_path_buf();
        let db = if path.is_file() {
            match fs::read_to_string(&path) {
                Ok(content) => serde_json::from_str::<Database>(&content).unwrap_or_default(),
                Err(_) => Database::default(),
            }
        } else {
            Database::default()
        };

        let storage = Self {
            path,
            cookie_path,
            db,
        };
        let _ = storage.save();
        Ok(storage)
    }

    pub fn login(&mut self, username: String, user_id: u64, nickname: String) {
        self.db.user = UserInfo {
            username,
            password: String::new(),
            user_id: serde_json::Value::Number(user_id.into()),
            nickname,
        };
    }

    pub fn logout(&mut self) {
        self.db.user = UserInfo::default();
    }

    pub fn reload(&mut self) {
        if let Ok(content) = fs::read_to_string(&self.path)
            && let Ok(db) = serde_json::from_str::<Database>(&content)
        {
            self.db = db;
        }
    }

    pub fn save(&self) -> Result<()> {
        if let Some(parent) = self.path.parent() {
            fs::create_dir_all(parent)?;
            let mut tmp = NamedTempFile::new_in(parent)?;
            serde_json::to_writer(&mut tmp, &self.db)?;
            tmp.persist(&self.path).map_err(|e| e.error)?;
        }
        Ok(())
    }
}
