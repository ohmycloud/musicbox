use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value, json};
use tempfile::NamedTempFile;

use crate::error::Result;
use crate::models::music_quality_to_level;
use crate::paths::AppPaths;

#[derive(Debug, Clone)]
pub struct Config {
    pub path: PathBuf,
    raw: Map<String, Value>,
    defaults: Map<String, Value>,
}

impl Config {
    pub fn load(paths: &AppPaths) -> Result<Self> {
        paths.ensure_dirs()?;
        Self::load_from_path(&paths.config_path)
    }

    pub fn load_from_path(path: impl AsRef<Path>) -> Result<Self> {
        let path = path.as_ref().to_path_buf();
        let defaults = default_config_map();

        if !path.is_file() {
            let cfg = Self {
                path,
                raw: defaults.clone(),
                defaults,
            };
            cfg.save()?;
            return Ok(cfg);
        }

        let content = fs::read_to_string(&path).unwrap_or_default();
        let parsed = serde_json::from_str::<Value>(&content)
            .ok()
            .and_then(|v| v.as_object().cloned());

        match parsed {
            Some(raw) => Ok(Self {
                path,
                raw,
                defaults,
            }),
            None => {
                let cfg = Self {
                    path,
                    raw: defaults.clone(),
                    defaults,
                };
                cfg.save()?;
                Ok(cfg)
            }
        }
    }

    pub fn default_in_memory(path: PathBuf) -> Self {
        let defaults = default_config_map();
        Self {
            path,
            raw: defaults.clone(),
            defaults,
        }
    }

    pub fn save(&self) -> Result<()> {
        if let Some(parent) = self.path.parent() {
            fs::create_dir_all(parent)?;
            let mut tmp = NamedTempFile::new_in(parent)?;
            serde_json::to_writer_pretty(&mut tmp, &Value::Object(self.raw.clone()))?;
            tmp.persist(&self.path).map_err(|e| e.error)?;
        }
        Ok(())
    }

    /// Reads the value of a key, unwrapping `{ "value": ... }` entries as in Python `Config`.
    pub fn get_value(&self, key: &str) -> Option<Value> {
        let entry = self.raw.get(key).or_else(|| self.defaults.get(key))?;
        if let Some(obj) = entry.as_object()
            && let Some(v) = obj.get("value")
        {
            return Some(v.clone());
        }
        Some(entry.clone())
    }

    pub fn list_values(&self) -> BTreeMap<String, Value> {
        let mut out = BTreeMap::new();
        for key in self.raw.keys() {
            if let Some(val) = self.get_value(key) {
                out.insert(key.clone(), val);
            }
        }
        out
    }

    pub fn set_value(&mut self, key: &str, value: Value) {
        if let Some(Value::Object(obj)) = self.raw.get_mut(key) {
            if obj.contains_key("value") {
                obj.insert("value".into(), value);
                return;
            }
        }
        if let Some(Value::Object(def_obj)) = self.defaults.get(key) {
            let mut new_obj = def_obj.clone();
            new_obj.insert("value".into(), value);
            self.raw.insert(key.into(), Value::Object(new_obj));
        } else {
            self.raw.insert(key.into(), value);
        }
    }

    pub fn music_quality_raw(&self) -> Value {
        self.get_value("music_quality").unwrap_or_else(|| json!(0))
    }

    pub fn music_quality_level(&self) -> String {
        music_quality_to_level(&self.music_quality_raw())
    }

    pub fn player_backend(&self) -> String {
        self.get_value("player_backend")
            .and_then(|v| v.as_str().map(str::to_owned))
            .unwrap_or_else(|| "native".into())
    }

    pub fn mpv_parameters(&self) -> Vec<String> {
        self.string_vec("mpv_parameters")
    }

    pub fn mpg123_parameters(&self) -> Vec<String> {
        self.string_vec("mpg123_parameters")
    }

    pub fn aria2c_parameters(&self) -> Vec<String> {
        self.string_vec("aria2c_parameters")
    }

    pub fn cache_enabled(&self) -> bool {
        self.bool_val("cache", false)
    }

    pub fn notifier_enabled(&self) -> bool {
        self.bool_val("notifier", true)
    }

    pub fn translation_enabled(&self) -> bool {
        self.bool_val("translation", true)
    }

    pub fn curses_transparency(&self) -> bool {
        self.bool_val("curses_transparency", false)
    }

    pub fn mouse_movement(&self) -> bool {
        self.bool_val("mouse_movement", false)
    }

    pub fn page_length(&self) -> usize {
        self.get_value("page_length")
            .and_then(|v| v.as_u64())
            .unwrap_or(10) as usize
    }

    pub fn left_margin_ratio(&self) -> u64 {
        self.get_value("left_margin_ratio")
            .and_then(|v| v.as_u64())
            .unwrap_or(5)
    }

    pub fn right_margin_ratio(&self) -> u64 {
        self.get_value("right_margin_ratio")
            .and_then(|v| v.as_u64())
            .unwrap_or(5)
    }

    pub fn keymap(&self) -> BTreeMap<String, String> {
        let mut out = BTreeMap::new();
        if let Some(Value::Object(def_map)) = self
            .defaults
            .get("keymap")
            .and_then(|v| v.get("value"))
        {
            for (k, v) in def_map {
                if let Some(s) = v.as_str() {
                    out.insert(k.clone(), s.to_owned());
                }
            }
        }
        if let Some(Value::Object(map)) = self.get_value("keymap") {
            for (k, v) in map {
                if let Some(s) = v.as_str() {
                    out.insert(k, s.to_owned());
                }
            }
        }
        out
    }

    pub fn colors(&self) -> BTreeMap<String, [u8; 2]> {
        let mut out = BTreeMap::new();
        if let Some(Value::Object(map)) = self.get_value("colors") {
            for (k, v) in map {
                if let Some(arr) = v.as_array()
                    && arr.len() == 2
                    && let (Some(fg), Some(bg)) = (arr[0].as_u64(), arr[1].as_u64())
                {
                    out.insert(k, [fg as u8, bg as u8]);
                }
            }
        }
        out
    }

    fn bool_val(&self, key: &str, default: bool) -> bool {
        self.get_value(key)
            .and_then(|v| v.as_bool())
            .unwrap_or(default)
    }

    fn string_vec(&self, key: &str) -> Vec<String> {
        self.get_value(key)
            .and_then(|v| v.as_array().cloned())
            .map(|arr| {
                arr.into_iter()
                    .filter_map(|v| v.as_str().map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default()
    }
}

fn entry(value: Value, describe: &str) -> Value {
    json!({
        "value": value.clone(),
        "default": value,
        "describe": describe,
    })
}

pub fn default_config_map() -> Map<String, Value> {
    let mut m = Map::new();
    m.insert("version".into(), json!(9));
    m.insert(
        "page_length".into(),
        entry(json!(10), "Entries each page has. Set 0 to adjust automatically."),
    );
    m.insert(
        "cache".into(),
        entry(
            json!(false),
            "A toggle to enable cache function or not. Set value to true to enable it.",
        ),
    );
    m.insert(
        "mpg123_parameters".into(),
        entry(json!([]), "The additional parameters when mpg123 start."),
    );
    m.insert(
        "player_backend".into(),
        entry(
            json!("native"),
            "Select player backend: native (built-in Rust MP3/FLAC), mpv, or mpg123.",
        ),
    );
    m.insert(
        "mpv_parameters".into(),
        entry(json!([]), "The additional parameters when mpv start."),
    );
    m.insert(
        "aria2c_parameters".into(),
        entry(
            json!([]),
            "The additional parameters when aria2c start to download something.",
        ),
    );
    m.insert(
        "music_quality".into(),
        entry(
            json!(0),
            "Select the quality of the music: 0/exhigh, 1/higher, 2/standard, 3/lossless, 4/hires, jymaster.",
        ),
    );
    m.insert(
        "global_play_pause".into(),
        entry(json!("<ctrl><alt>p"), "Global keybind for play/pause."),
    );
    m.insert(
        "global_next".into(),
        entry(json!("<ctrl><alt>j"), "Global keybind for next song."),
    );
    m.insert(
        "global_previous".into(),
        entry(json!("<ctrl><alt>k"), "Global keybind for previous song."),
    );
    m.insert(
        "notifier".into(),
        entry(json!(true), "Notifier when switching songs."),
    );
    m.insert(
        "translation".into(),
        entry(json!(true), "Foreign language lyrics translation."),
    );
    m.insert(
        "osdlyrics".into(),
        entry(json!(false), "Desktop lyrics for musicbox."),
    );
    m.insert(
        "curses_transparency".into(),
        entry(json!(false), "Set true to make terminal background transparent."),
    );
    m.insert(
        "left_margin_ratio".into(),
        entry(json!(5), "Controls the ratio between width and left margin."),
    );
    m.insert(
        "right_margin_ratio".into(),
        entry(json!(5), "Controls the ratio between width and right margin."),
    );
    m.insert(
        "mouse_movement".into(),
        entry(json!(false), "Use mouse or touchpad to move."),
    );
    m.insert(
        "input_timeout".into(),
        entry(json!(500), "The time wait for the next key."),
    );
    m.insert(
        "colors".into(),
        entry(
            json!({
                "pair1": [22, 148],
                "pair2": [231, 24],
                "pair3": [231, 9],
                "pair4": [231, 14],
                "pair5": [231, 237]
            }),
            "xterm-256color theme.",
        ),
    );
    m.insert(
        "keymap".into(),
        json!({
            "value": {
                "down": "j",
                "up": "k",
                "back": "h",
                "forward": "l",
                "prevPage": "u",
                "nextPage": "d",
                "search": "f",
                "prevSong": "[",
                "nextSong": "]",
                "jumpIndex": "G",
                "playPause": " ",
                "shuffle": "?",
                "volume+": "=",
                "volume-": "-",
                "menu": "m",
                "presentHistory": "p",
                "musicInfo": "i",
                "playingMode": "P",
                "enterAlbum": "A",
                "add": "a",
                "djList": "z",
                "star": "s",
                "collection": "c",
                "remove": "r",
                "moveDown": "J",
                "moveUp": "K",
                "like": ",",
                "cache": "C",
                "trashFM": ".",
                "nextFM": "/",
                "quit": "q",
                "quitClear": "w",
                "help": "y",
                "top": "g",
                "bottom": "G",
                "countDown": "t"
            },
            "describe": "Keys and function."
        }),
    );
    m
}
