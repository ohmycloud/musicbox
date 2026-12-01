use serde::{Deserialize, Serialize};
use std::collections::HashMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum PlayMode {
    #[default]
    Ordered = 0,
    OrderedLoop = 1,
    SingleLoop = 2,
    Random = 3,
    RandomLoop = 4,
}

impl PlayMode {
    pub fn from_u8(v: u8) -> Self {
        match v % 5 {
            0 => Self::Ordered,
            1 => Self::OrderedLoop,
            2 => Self::SingleLoop,
            3 => Self::Random,
            _ => Self::RandomLoop,
        }
    }

    pub fn as_u8(self) -> u8 {
        self as u8
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Ordered => "ordered",
            Self::OrderedLoop => "ordered-loop",
            Self::SingleLoop => "single-loop",
            Self::Random => "random",
            Self::RandomLoop => "random-loop",
        }
    }

    pub fn label_zh(self) -> &'static str {
        match self {
            Self::Ordered => "顺序播放",
            Self::OrderedLoop => "顺序循环",
            Self::SingleLoop => "单曲循环",
            Self::Random => "随机播放",
            Self::RandomLoop => "随机循环",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "ordered" => Some(Self::Ordered),
            "ordered-loop" => Some(Self::OrderedLoop),
            "single-loop" => Some(Self::SingleLoop),
            "random" => Some(Self::Random),
            "random-loop" => Some(Self::RandomLoop),
            _ => None,
        }
    }

    pub fn next(self) -> Self {
        Self::from_u8(self.as_u8() + 1)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct Song {
    pub song_id: u64,
    #[serde(default)]
    pub song_name: String,
    #[serde(default)]
    pub artist: String,
    #[serde(default)]
    pub album_name: String,
    #[serde(default)]
    pub album_id: serde_json::Value,
    #[serde(default)]
    pub mp3_url: String,
    #[serde(default, rename = "type")]
    pub song_type: String,
    #[serde(default)]
    pub level: String,
    #[serde(default)]
    pub duration: u64,
    #[serde(default)]
    pub quality: String,
    #[serde(default)]
    pub audio_quality: String,
    #[serde(default = "default_neg_one")]
    pub expires: i64,
    #[serde(default)]
    pub get_time: f64,
    #[serde(default)]
    pub free_trial: bool,
    #[serde(default)]
    pub media_duration: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub lyric: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tlyric: Vec<String>,
}

fn default_neg_one() -> i64 {
    -1
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Artist {
    pub artist_id: u64,
    pub artists_name: String,
    #[serde(default)]
    pub alias: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Album {
    pub album_id: u64,
    pub albums_name: String,
    #[serde(default)]
    pub artists_name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Playlist {
    pub playlist_id: u64,
    pub playlist_name: String,
    #[serde(default)]
    pub creator_name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DjRadio {
    pub id: u64,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub dj: serde_json::Value,
    #[serde(flatten)]
    pub extra: HashMap<String, serde_json::Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToplistChart {
    pub index: usize,
    pub name: String,
    pub id: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct SongUrlInfo {
    pub id: u64,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub br: u64,
    #[serde(default, rename = "type")]
    pub song_type: String,
    #[serde(default)]
    pub level: String,
    #[serde(default = "default_neg_one")]
    pub expi: i64,
    #[serde(default)]
    pub time: u64,
    #[serde(default, rename = "freeTrialInfo")]
    pub free_trial_info: Option<serde_json::Value>,
    #[serde(flatten)]
    pub extra: HashMap<String, serde_json::Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct UserInfo {
    #[serde(default)]
    pub username: String,
    #[serde(default)]
    pub password: String,
    #[serde(default)]
    pub user_id: serde_json::Value,
    #[serde(default)]
    pub nickname: String,
}

impl UserInfo {
    pub fn uid_u64(&self) -> Option<u64> {
        match &self.user_id {
            serde_json::Value::Number(n) => n.as_u64(),
            serde_json::Value::String(s) => s.parse().ok(),
            _ => None,
        }
    }

    pub fn is_logged_in(&self) -> bool {
        !self.username.is_empty() || self.uid_u64().is_some()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlayerInfo {
    #[serde(default)]
    pub player_list: Vec<String>,
    #[serde(default)]
    pub player_list_type: String,
    #[serde(default)]
    pub player_list_title: String,
    #[serde(default)]
    pub playing_order: Vec<usize>,
    #[serde(default)]
    pub playing_mode: u8,
    #[serde(default)]
    pub idx: usize,
    #[serde(default)]
    pub ridx: usize,
    #[serde(default)]
    pub random_index: usize,
    #[serde(default = "default_volume")]
    pub playing_volume: u8,
}

fn default_volume() -> u8 {
    60
}

impl Default for PlayerInfo {
    fn default() -> Self {
        Self {
            player_list: Vec::new(),
            player_list_type: String::new(),
            player_list_title: String::new(),
            playing_order: Vec::new(),
            playing_mode: 0,
            idx: 0,
            ridx: 0,
            random_index: 0,
            playing_volume: 60,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct Database {
    #[serde(default)]
    pub user: UserInfo,
    #[serde(default)]
    pub collections: Vec<Song>,
    #[serde(default)]
    pub songs: HashMap<String, Song>,
    #[serde(default)]
    pub player_info: PlayerInfo,
}

pub const QUALITY_LEVELS: &[&str] = &[
    "standard",
    "higher",
    "exhigh",
    "lossless",
    "hires",
    "jyeffect",
    "sky",
    "jymaster",
];

pub const LOSSLESS_LEVELS: &[&str] = &["lossless", "hires", "jymaster"];

pub fn music_quality_to_level(quality: &serde_json::Value) -> String {
    match quality {
        serde_json::Value::Number(n) => match n.as_i64() {
            Some(0) => "exhigh".into(),
            Some(1) => "higher".into(),
            Some(2) => "standard".into(),
            Some(3) => "lossless".into(),
            Some(4) => "hires".into(),
            _ => "exhigh".into(),
        },
        serde_json::Value::String(s) => {
            let norm = s.trim().to_ascii_lowercase();
            match norm.as_str() {
                "0" => "exhigh".into(),
                "1" => "higher".into(),
                "2" => "standard".into(),
                "3" => "lossless".into(),
                "4" => "hires".into(),
                other if QUALITY_LEVELS.contains(&other) => other.into(),
                _ => "exhigh".into(),
            }
        }
        _ => "exhigh".into(),
    }
}

pub fn is_supported_music_quality(quality: &str) -> bool {
    let norm = quality.trim().to_ascii_lowercase();
    matches!(norm.as_str(), "0" | "1" | "2" | "3" | "4") || QUALITY_LEVELS.contains(&norm.as_str())
}

pub fn supported_quality_inputs() -> Vec<&'static str> {
    let mut all = vec!["0", "1", "2", "3", "4"];
    all.extend_from_slice(QUALITY_LEVELS);
    all.sort_unstable();
    all
}

pub fn level_to_encode_type(level: &str) -> &'static str {
    if LOSSLESS_LEVELS.contains(&level) {
        "flac"
    } else {
        "mp3"
    }
}

pub fn is_lossless_level(level: &str) -> bool {
    LOSSLESS_LEVELS.contains(&level.to_ascii_lowercase().as_str())
}
