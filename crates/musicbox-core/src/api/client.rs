use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::{Arc, RwLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use moka::future::Cache;
use rand::Rng;
use reqwest::header::{self, HeaderMap, HeaderValue};
use serde_json::{Map, Value, json};
use tracing::{debug, error};

use crate::api::cookie_jar::MozillaCookieJar;
use crate::api::parse::{
    media_duration_seconds, parse_albums, parse_artists, parse_cloud_songs, parse_playlists,
    parse_songs,
};
use crate::config::Config;
use crate::crypto::{
    anonymous_username, eapi_encrypt, eapi_response_decrypt, encrypted_request,
};
use crate::error::Result;
use crate::lyric::parse_raw_lyric_lines;
use crate::models::{
    Album, Artist, Playlist, Song, SongUrlInfo, ToplistChart, level_to_encode_type,
    music_quality_to_level,
};
use crate::paths::AppPaths;
use crate::storage::Storage;

pub const BASE_URL: &str = "https://music.163.com";
pub const EAPI_BASE_URL: &str = "https://interface.music.163.com";
pub const DEFAULT_TIMEOUT_SECS: u64 = 10;

pub fn default_playlist_classes() -> Vec<(String, Vec<String>)> {
    vec![
        (
            "语种".into(),
            vec!["华语", "欧美", "日语", "韩语", "粤语", "小语种"]
                .into_iter()
                .map(str::to_owned)
                .collect(),
        ),
        (
            "风格".into(),
            vec![
                "流行", "摇滚", "民谣", "电子", "舞曲", "说唱", "轻音乐", "爵士", "乡村",
                "R&B/Soul", "古典", "民族", "英伦", "金属", "朋克", "蓝调", "雷鬼", "世界音乐",
                "拉丁", "另类/独立", "New Age", "古风", "后摇", "Bossa Nova",
            ]
            .into_iter()
            .map(str::to_owned)
            .collect(),
        ),
        (
            "场景".into(),
            vec![
                "清晨", "夜晚", "学习", "工作", "午休", "下午茶", "地铁", "驾车", "运动", "旅行",
                "散步", "酒吧",
            ]
            .into_iter()
            .map(str::to_owned)
            .collect(),
        ),
        (
            "情感".into(),
            vec![
                "怀旧", "清新", "浪漫", "性感", "伤感", "治愈", "放松", "孤独", "感动", "兴奋",
                "快乐", "安静", "思念",
            ]
            .into_iter()
            .map(str::to_owned)
            .collect(),
        ),
        (
            "主题".into(),
            vec![
                "影视原声", "ACG", "儿童", "校园", "游戏", "70后", "80后", "90后", "网络歌曲",
                "KTV", "经典", "翻唱", "吉他", "钢琴", "器乐", "榜单", "00后",
            ]
            .into_iter()
            .map(str::to_owned)
            .collect(),
        ),
    ]
}

pub type PlaylistClasses = Vec<(String, Vec<String>)>;

#[derive(Clone)]
pub struct NetEaseApi {
    http: reqwest::Client,
    cookie_jar: Arc<MozillaCookieJar>,
    cache: Cache<String, Value>,
    base_url: String,
    eapi_base_url: String,
    device_id: String,
    cn_ip: String,
    config: Arc<RwLock<Config>>,
    paths: AppPaths,
    toplists_cache: Arc<RwLock<Option<Vec<ToplistChart>>>>,
    playlist_classes_cache: Arc<RwLock<Option<PlaylistClasses>>>,
}

impl NetEaseApi {
    pub fn new(paths: AppPaths, config: Config) -> Result<Self> {
        Self::with_base_urls(paths, config, BASE_URL.to_owned(), EAPI_BASE_URL.to_owned())
    }

    pub fn with_base_urls(
        paths: AppPaths,
        config: Config,
        base_url: String,
        eapi_base_url: String,
    ) -> Result<Self> {
        paths.ensure_dirs()?;
        let cookie_jar = Arc::new(MozillaCookieJar::load(&paths.cookie_path));
        if cookie_jar.has_any_expired() {
            cookie_jar.clear();
            if let Ok(mut storage) = Storage::load(&paths) {
                storage.logout();
                let _ = storage.save();
            }
        }

        let device_id = cookie_jar
            .get("deviceId")
            .filter(|s| !s.is_empty())
            .unwrap_or_else(Self::gen_device_id);
        let cn_ip = Self::cn_ip_for_device(&device_id);

        let mut default_headers = HeaderMap::new();
        default_headers.insert(header::ACCEPT, HeaderValue::from_static("*/*"));
        default_headers.insert(
            header::ACCEPT_LANGUAGE,
            HeaderValue::from_static("zh-CN,zh;q=0.8,gl;q=0.6,zh-TW;q=0.4"),
        );
        default_headers.insert(
            header::REFERER,
            HeaderValue::from_static("https://music.163.com"),
        );
        default_headers.insert(
            header::USER_AGENT,
            HeaderValue::from_static(
                "Mozilla/5.0 (Macintosh; Intel Mac OS X 11_1_0) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/88.0.4324.87 Safari/537.36",
            ),
        );
        if let Ok(ip_hv) = HeaderValue::from_str(&cn_ip) {
            default_headers.insert("X-Real-IP", ip_hv.clone());
            default_headers.insert("X-Forwarded-For", ip_hv);
        }

        let http = reqwest::Client::builder()
            .cookie_provider(cookie_jar.clone())
            .default_headers(default_headers)
            .timeout(Duration::from_secs(DEFAULT_TIMEOUT_SECS))
            .build()?;

        let cache = Cache::builder()
            .max_capacity(512)
            .time_to_live(Duration::from_secs(3600))
            .build();

        Ok(Self {
            http,
            cookie_jar,
            cache,
            base_url,
            eapi_base_url,
            device_id,
            cn_ip,
            config: Arc::new(RwLock::new(config)),
            paths,
            toplists_cache: Arc::new(RwLock::new(None)),
            playlist_classes_cache: Arc::new(RwLock::new(None)),
        })
    }

    pub fn http_client(&self) -> &reqwest::Client {
        &self.http
    }

    pub fn paths(&self) -> &AppPaths {
        &self.paths
    }

    pub fn config_snapshot(&self) -> Config {
        self.config
            .read()
            .map(|c| c.clone())
            .unwrap_or_else(|_| Config::default_in_memory(self.paths.config_path.clone()))
    }

    pub fn reload_config(&self) {
        if let Ok(cfg) = Config::load(&self.paths)
            && let Ok(mut guard) = self.config.write()
        {
            *guard = cfg;
        }
    }

    pub fn gen_device_id() -> String {
        const HEX: &[u8] = b"0123456789ABCDEF";
        let mut rng = rand::thread_rng();
        (0..52)
            .map(|_| HEX[rng.gen_range(0..16)] as char)
            .collect()
    }

    pub fn cn_ip_for_device(device_id: &str) -> String {
        let prefix = if device_id.len() >= 8 {
            &device_id[..8]
        } else {
            device_id
        };
        let seed = u64::from_str_radix(prefix, 16).unwrap_or(0);
        format!(
            "116.{}.{}.{}",
            25 + (seed % 70),
            1 + ((seed / 70) % 255),
            1 + ((seed / (70 * 255)) % 255)
        )
    }

    fn now_secs() -> f64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs_f64())
            .unwrap_or(0.0)
    }

    fn now_millis() -> u128 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or(0)
    }

    fn ensure_anon_cookies(&self) {
        let nuid = self.cookie_jar.get("_ntes_nuid").unwrap_or_else(|| {
            let mut bytes = [0u8; 32];
            rand::RngCore::fill_bytes(&mut rand::thread_rng(), &mut bytes);
            hex::encode(bytes)
        });
        let wnmcid = self.cookie_jar.get("WNMCID").unwrap_or_else(|| {
            let mut rng = rand::thread_rng();
            let rand6: String = (0..6)
                .map(|_| (b'a' + rng.gen_range(0..26)) as char)
                .collect();
            format!("{rand6}.{}.01.0", Self::now_millis())
        });
        let nnid = format!("{nuid},{}", Self::now_millis());
        let defaults = [
            ("deviceId", self.device_id.as_str()),
            ("os", "pc"),
            ("appver", "3.1.17.204416"),
            ("osver", "Microsoft-Windows-10-Professional-build-19045-64bit"),
            ("channel", "netease"),
            ("__remember_me", "true"),
            ("_ntes_nuid", nuid.as_str()),
            ("_ntes_nnid", nnid.as_str()),
            ("WNMCID", wnmcid.as_str()),
            ("WEVNSM", "1.0.0"),
        ];
        for (name, value) in defaults {
            if self.cookie_jar.get(name).is_none() {
                self.cookie_jar.set(name, value);
            }
        }
    }

    fn eapi_header_cookie(&self) -> Map<String, Value> {
        let csrf = self.cookie_jar.get("__csrf").unwrap_or_default();
        let buildver: String = (Self::now_secs() as u64).to_string().chars().take(10).collect();
        let req_id = format!(
            "{}_{:04}",
            Self::now_millis(),
            rand::thread_rng().gen_range(0..=9999)
        );
        let mut header = Map::new();
        header.insert("osver".into(), json!("16.2"));
        header.insert("deviceId".into(), json!(self.device_id));
        header.insert("os".into(), json!("iphone"));
        header.insert("appver".into(), json!("9.0.90"));
        header.insert("versioncode".into(), json!("140"));
        header.insert("mobilename".into(), json!(""));
        header.insert("buildver".into(), json!(buildver));
        header.insert("resolution".into(), json!("1920x1080"));
        header.insert("__csrf".into(), json!(csrf));
        header.insert("channel".into(), json!("distribution"));
        header.insert("requestId".into(), json!(req_id));

        if let Some(music_u) = self.cookie_jar.get("MUSIC_U").filter(|s| !s.is_empty()) {
            header.insert("MUSIC_U".into(), json!(music_u));
        } else if let Some(music_a) = self.cookie_jar.get("MUSIC_A").filter(|s| !s.is_empty()) {
            header.insert("MUSIC_A".into(), json!(music_a));
        }
        if let Some(nmtid) = self.cookie_jar.get("NMTID").filter(|s| !s.is_empty()) {
            header.insert("NMTID".into(), json!(nmtid));
        }
        header
    }

    fn is_cacheable_path(path: &str) -> bool {
        !path.contains("login")
            && !path.contains("logout")
            && !path.contains("like")
            && !path.contains("trash")
            && !path.contains("radio/get")
            && !path.contains("account")
            && !path.contains("player/url")
            && !path.contains("register/anonimous")
    }

    pub async fn weapi_request(&self, path: &str, mut params: Map<String, Value>) -> Value {
        let cache_key = if Self::is_cacheable_path(path) {
            let key = format!("weapi:{path}:{}", serde_json::to_string(&params).unwrap_or_default());
            if let Some(cached) = self.cache.get(&key).await {
                return cached;
            }
            Some(key)
        } else {
            None
        };

        let csrf = self.cookie_jar.get("__csrf").unwrap_or_default();
        params.insert("csrf_token".into(), Value::String(csrf));

        let form = match encrypted_request(&Value::Object(params)) {
            Ok(f) => f,
            Err(e) => {
                error!("weapi encrypt error on {path}: {e}");
                return json!({"code": -1});
            }
        };

        let endpoint = format!("{}{path}", self.base_url);
        let resp = match self
            .http
            .post(&endpoint)
            .form(&[
                ("params", form.params.as_str()),
                ("encSecKey", form.enc_sec_key.as_str()),
            ])
            .send()
            .await
        {
            Ok(r) => r,
            Err(e) => {
                error!("weapi request {path} failed: {e}");
                return json!({"code": -1});
            }
        };

        match resp.json::<Value>().await {
            Ok(val) => {
                if let Some(key) = cache_key
                    && val.get("code").and_then(Value::as_i64) == Some(200)
                {
                    self.cache.insert(key, val.clone()).await;
                }
                val
            }
            Err(e) => {
                error!("weapi json decode {path} failed: {e}");
                json!({"code": -1})
            }
        }
    }

    pub async fn eapi_request(&self, path: &str, params: Map<String, Value>) -> Value {
        let api_path = if path.starts_with("/api/") {
            path.to_owned()
        } else {
            format!("/api{path}")
        };
        let cache_key = if Self::is_cacheable_path(&api_path) {
            let key = format!(
                "eapi:{api_path}:{}",
                serde_json::to_string(&params).unwrap_or_default()
            );
            if let Some(cached) = self.cache.get(&key).await {
                return cached;
            }
            Some(key)
        } else {
            None
        };

        let suffix = api_path.strip_prefix("/api/").unwrap_or(&api_path);
        let endpoint = format!("{}/eapi/{suffix}", self.eapi_base_url);

        let had_nmtid = self.cookie_jar.get("NMTID").is_some();
        let header_map = self.eapi_header_cookie();
        let cookie_str = header_map
            .iter()
            .filter_map(|(k, v)| match v {
                Value::String(s) => Some(format!("{k}={s}")),
                Value::Number(n) => Some(format!("{k}={n}")),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("; ");

        let mut payload = params;
        payload.insert("e_r".into(), Value::Bool(true));
        payload.insert("header".into(), Value::Object(header_map));

        let form = match eapi_encrypt(&api_path, &Value::Object(payload)) {
            Ok(f) => f,
            Err(e) => {
                error!("eapi encrypt error on {api_path}: {e}");
                return json!({"code": -1});
            }
        };

        let resp = match self
            .http
            .post(&endpoint)
            .header(
                header::USER_AGENT,
                "NeteaseMusic 9.0.90/5038 (iPhone; iOS 16.2; zh_CN)",
            )
            .header(header::COOKIE, cookie_str)
            .header("X-Real-IP", &self.cn_ip)
            .header("X-Forwarded-For", &self.cn_ip)
            .form(&[("params", form.params.as_str())])
            .send()
            .await
        {
            Ok(r) => r,
            Err(e) => {
                error!("eapi request {api_path} failed: {e}");
                return json!({"code": -1});
            }
        };

        if !had_nmtid && self.cookie_jar.get("NMTID").is_some() {
            if let Err(e) = self.cookie_jar.save() {
                tracing::warn!("failed to persist EAPI NMTID: {e}");
            }
        }

        let bytes = match resp.bytes().await {
            Ok(b) if !b.is_empty() => b,
            Ok(_) => return json!({"code": -1}),
            Err(e) => {
                error!("eapi read bytes {api_path} failed: {e}");
                return json!({"code": -1});
            }
        };

        let val = match serde_json::from_slice::<Value>(&bytes) {
            Ok(v) => v,
            Err(_) => match eapi_response_decrypt(&bytes) {
                Ok(v) => v,
                Err(e) => {
                    error!("eapi decrypt {api_path} failed: {e}");
                    return json!({"code": -1});
                }
            },
        };

        if let Some(key) = cache_key
            && val.get("code").and_then(Value::as_i64) == Some(200)
        {
            self.cache.insert(key, val.clone()).await;
        }
        val
    }

    // ---- Auth & Account ----

    pub async fn register_anonimous(&self) -> Value {
        self.ensure_anon_cookies();
        let username = anonymous_username(&self.device_id);
        let mut p = Map::new();
        p.insert("username".into(), json!(username));
        let data = self.weapi_request("/weapi/register/anonimous", p).await;
        let _ = self.cookie_jar.save();
        data
    }

    pub async fn login_qr_key(&self) -> Option<String> {
        self.cookie_jar.reload();
        self.ensure_anon_cookies();
        let _ = self.cookie_jar.save();
        let mut p = Map::new();
        p.insert("type".into(), json!(3));
        let data = self.weapi_request("/weapi/login/qrcode/unikey", p).await;
        data.get("unikey")
            .and_then(Value::as_str)
            .or_else(|| {
                data.get("data")
                    .and_then(|d| d.get("unikey"))
                    .and_then(Value::as_str)
            })
            .map(str::to_owned)
    }

    pub fn login_qr_url(unikey: &str) -> String {
        format!("https://music.163.com/login?codekey={unikey}")
    }

    pub async fn login_qr_check(&self, unikey: &str) -> Value {
        self.cookie_jar.reload();
        self.ensure_anon_cookies();
        let _ = self.cookie_jar.save();
        let mut p = Map::new();
        p.insert("type".into(), json!(3));
        p.insert("key".into(), json!(unikey));
        let data = self
            .weapi_request("/weapi/login/qrcode/client/login", p)
            .await;
        if data.get("code").and_then(Value::as_i64) == Some(803) {
            if let Some(cookie_str) = data.get("cookie").and_then(Value::as_str) {
                self.cookie_jar.apply_cookie_string(cookie_str);
            }
            let _ = self.cookie_jar.save();
        }
        data
    }

    pub async fn get_account_info(&self) -> Value {
        let data = self
            .weapi_request("/weapi/nuser/account/get", Map::new())
            .await;
        if data.get("account").is_some_and(|v| !v.is_null())
            || data.get("profile").is_some_and(|v| !v.is_null())
        {
            return data;
        }
        self.weapi_request("/weapi/w/nuser/account/get", Map::new())
            .await
    }

    pub async fn logout(&self) {
        let resp = self.eapi_request("/api/logout", Map::new()).await;
        if resp.get("code").and_then(Value::as_i64) != Some(200) {
            debug!("logout api returned: {resp}");
        }
        self.cookie_jar.clear();
        let _ = self.cookie_jar.save();
        if let Ok(mut storage) = Storage::load(&self.paths) {
            storage.logout();
            let _ = storage.save();
        }
    }

    // ---- Discovery & Catalog ----

    pub async fn fetch_toplists(&self) -> Vec<ToplistChart> {
        let endpoint = format!("{}/api/toplist", self.base_url);
        let resp = match self.http.get(&endpoint).send().await {
            Ok(r) => r,
            Err(e) => {
                error!("fetch_toplists failed: {e}");
                return Vec::new();
            }
        };
        let data: Value = match resp.json().await {
            Ok(v) => v,
            Err(e) => {
                error!("fetch_toplists json failed: {e}");
                return Vec::new();
            }
        };
        let charts: Vec<ToplistChart> = data
            .get("list")
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(|item| {
                        let id = item.get("id")?.as_u64()?;
                        let name = item.get("name")?.as_str()?.to_owned();
                        Some((name, id))
                    })
                    .enumerate()
                    .map(|(index, (name, id))| ToplistChart { index, name, id })
                    .collect()
            })
            .unwrap_or_default();
        if !charts.is_empty()
            && let Ok(mut guard) = self.toplists_cache.write()
        {
            *guard = Some(charts.clone());
        }
        charts
    }

    pub async fn toplists(&self) -> Vec<ToplistChart> {
        if let Ok(guard) = self.toplists_cache.read()
            && let Some(cached) = guard.as_ref()
        {
            return cached.clone();
        }
        self.fetch_toplists().await
    }

    pub async fn top_songlist(&self, idx: usize) -> Vec<Value> {
        let charts = self.toplists().await;
        let Some(chart) = charts.get(idx) else {
            return Vec::new();
        };
        self.playlist_songlist(chart.id).await
    }

    pub async fn search(&self, keywords: &str, stype: u32, offset: u32, limit: u32) -> Value {
        let mut p = Map::new();
        p.insert("s".into(), json!(keywords));
        p.insert("type".into(), json!(stype));
        p.insert("offset".into(), json!(offset));
        p.insert("total".into(), json!("true"));
        p.insert("limit".into(), json!(limit));
        self.weapi_request("/weapi/search/get", p)
            .await
            .get("result")
            .cloned()
            .unwrap_or_else(|| json!({}))
    }

    pub async fn user_playlist(&self, uid: u64, offset: u32, limit: u32) -> Vec<Value> {
        let mut p = Map::new();
        p.insert("uid".into(), json!(uid));
        p.insert("offset".into(), json!(offset));
        p.insert("limit".into(), json!(limit));
        self.weapi_request("/weapi/user/playlist", p)
            .await
            .get("playlist")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
    }

    pub async fn user_cloud(&self, offset: u32, limit: u32) -> Vec<Value> {
        let mut p = Map::new();
        p.insert("offset".into(), json!(offset));
        p.insert("limit".into(), json!(limit));
        self.weapi_request("/weapi/v1/cloud/get", p)
            .await
            .get("data")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
    }

    pub async fn recommend_resource(&self) -> Vec<Value> {
        self.weapi_request("/weapi/v1/discovery/recommend/resource", Map::new())
            .await
            .get("recommend")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
    }

    pub async fn recommend_playlist(&self, offset: usize, limit: usize) -> Vec<Value> {
        let mut p = Map::new();
        p.insert("afresh".into(), json!(false));
        let data = self
            .weapi_request("/weapi/v3/discovery/recommend/songs", p)
            .await;
        let songs = data
            .get("recommend")
            .and_then(Value::as_array)
            .or_else(|| {
                data.get("data")
                    .and_then(|d| d.get("dailySongs"))
                    .and_then(Value::as_array)
            })
            .cloned()
            .unwrap_or_default();
        if limit == 0 {
            songs.into_iter().skip(offset).collect()
        } else {
            songs.into_iter().skip(offset).take(limit).collect()
        }
    }

    pub async fn personal_fm(&self) -> Vec<Value> {
        self.weapi_request("/weapi/v1/radio/get", Map::new())
            .await
            .get("data")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
    }

    pub async fn song_like(&self, song_id: u64, like: bool) -> bool {
        let mut uid = Storage::load(&self.paths)
            .ok()
            .and_then(|s| s.db.user.uid_u64());
        if uid.is_none() {
            uid = self
                .get_account_info()
                .await
                .get("account")
                .and_then(|a| a.get("id"))
                .and_then(Value::as_u64);
        }
        let Some(user_id) = uid else {
            return false;
        };
        let mut p = Map::new();
        p.insert("trackId".into(), json!(song_id));
        p.insert("userid".into(), json!(user_id));
        p.insert("like".into(), json!(like));
        self.eapi_request("/api/song/like", p)
            .await
            .get("code")
            .and_then(Value::as_i64)
            == Some(200)
    }

    pub async fn fm_like(&self, song_id: u64, like: bool) -> bool {
        let mut p = Map::new();
        p.insert("alg".into(), json!("itembased"));
        p.insert("trackId".into(), json!(song_id));
        p.insert("like".into(), json!(if like { "true" } else { "false" }));
        p.insert("time".into(), json!(25));
        self.weapi_request("/weapi/radio/like", p)
            .await
            .get("code")
            .and_then(Value::as_i64)
            == Some(200)
    }

    pub async fn fm_trash(&self, song_id: u64) -> bool {
        let mut p = Map::new();
        p.insert("songId".into(), json!(song_id));
        p.insert("alg".into(), json!("RT"));
        p.insert("time".into(), json!(25));
        self.weapi_request("/weapi/radio/trash/add", p)
            .await
            .get("code")
            .and_then(Value::as_i64)
            == Some(200)
    }

    pub async fn new_albums(&self, offset: u32, limit: u32) -> Vec<Value> {
        let mut p = Map::new();
        p.insert("area".into(), json!("ALL"));
        p.insert("offset".into(), json!(offset));
        p.insert("total".into(), json!(true));
        p.insert("limit".into(), json!(limit));
        self.weapi_request("/weapi/album/new", p)
            .await
            .get("albums")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
    }

    pub async fn top_playlists(&self, category: &str, order: &str, offset: u32, limit: u32) -> Vec<Value> {
        let mut p = Map::new();
        p.insert("cat".into(), json!(category));
        p.insert("order".into(), json!(order));
        p.insert("offset".into(), json!(offset));
        p.insert("total".into(), json!("true"));
        p.insert("limit".into(), json!(limit));
        self.weapi_request("/weapi/playlist/list", p)
            .await
            .get("playlists")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
    }

    pub async fn playlist_classes(&self) -> Vec<(String, Vec<String>)> {
        if let Ok(guard) = self.playlist_classes_cache.read()
            && let Some(cached) = guard.as_ref()
        {
            return cached.clone();
        }
        let data = self
            .weapi_request("/weapi/playlist/catalogue", Map::new())
            .await;
        let parsed = Self::parse_playlist_classes(&data);
        let result = if parsed.is_empty() {
            default_playlist_classes()
        } else {
            parsed
        };
        if let Ok(mut guard) = self.playlist_classes_cache.write() {
            *guard = Some(result.clone());
        }
        result
    }

    fn parse_playlist_classes(data: &Value) -> Vec<(String, Vec<String>)> {
        if data.get("code").and_then(Value::as_i64) != Some(200) {
            return Vec::new();
        }
        let Some(cats) = data.get("categories").and_then(Value::as_object) else {
            return Vec::new();
        };
        let Some(subs) = data.get("sub").and_then(Value::as_array) else {
            return Vec::new();
        };

        let mut ordered_cats: Vec<(i64, String, String)> = cats
            .iter()
            .filter_map(|(k, v)| {
                let name = v.as_str()?.to_owned();
                if name.is_empty() {
                    return None;
                }
                let sort_key = k.parse::<i64>().unwrap_or(i64::MAX);
                Some((sort_key, k.clone(), name))
            })
            .collect();
        ordered_cats.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));

        let id_to_name: HashMap<String, String> = ordered_cats
            .iter()
            .map(|(_, id, name)| (id.clone(), name.clone()))
            .collect();

        let mut groups: BTreeMap<usize, (String, Vec<String>, HashSet<String>)> = BTreeMap::new();
        let mut name_to_pos: HashMap<String, usize> = HashMap::new();
        for (pos, (_, _, name)) in ordered_cats.into_iter().enumerate() {
            name_to_pos.insert(name.clone(), pos);
            groups.insert(pos, (name, Vec::new(), HashSet::new()));
        }

        for item in subs {
            let cat_key = match item.get("category") {
                Some(Value::Number(n)) => n.to_string(),
                Some(Value::String(s)) => s.clone(),
                _ => continue,
            };
            let Some(cat_name) = id_to_name.get(&cat_key) else {
                continue;
            };
            let Some(sub_name) = item.get("name").and_then(Value::as_str) else {
                continue;
            };
            if sub_name.is_empty() {
                continue;
            }
            if let Some(&pos) = name_to_pos.get(cat_name)
                && let Some((_, list, seen)) = groups.get_mut(&pos)
                && seen.insert(sub_name.to_owned())
            {
                list.push(sub_name.to_owned());
            }
        }

        let out: Vec<(String, Vec<String>)> = groups
            .into_values()
            .map(|(k, v, _)| (k, v))
            .collect();
        if out.iter().any(|(_, v)| !v.is_empty()) {
            out
        } else {
            Vec::new()
        }
    }

    pub async fn playlist_songlist(&self, playlist_id: u64) -> Vec<Value> {
        let mut p = Map::new();
        p.insert("id".into(), json!(playlist_id));
        p.insert("n".into(), json!(100_000));
        p.insert("s".into(), json!(8));
        self.eapi_request("/api/v6/playlist/detail", p)
            .await
            .get("playlist")
            .and_then(|pl| pl.get("trackIds"))
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
    }

    pub async fn top_artists(&self, offset: u32, limit: u32) -> Vec<Value> {
        let mut p = Map::new();
        p.insert("offset".into(), json!(offset));
        p.insert("total".into(), json!(true));
        p.insert("limit".into(), json!(limit));
        self.weapi_request("/weapi/artist/top", p)
            .await
            .get("artists")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
    }

    pub async fn artist_hot_songs(&self, artist_id: u64) -> Vec<Value> {
        self.weapi_request(&format!("/weapi/v1/artist/{artist_id}"), Map::new())
            .await
            .get("hotSongs")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
    }

    pub async fn artist_albums(&self, artist_id: u64, offset: u32, limit: u32) -> Vec<Value> {
        let mut p = Map::new();
        p.insert("offset".into(), json!(offset));
        p.insert("total".into(), json!(true));
        p.insert("limit".into(), json!(limit));
        self.weapi_request(&format!("/weapi/artist/albums/{artist_id}"), p)
            .await
            .get("hotAlbums")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
    }

    pub async fn album_songs(&self, album_id: u64) -> Vec<Value> {
        self.weapi_request(&format!("/weapi/v1/album/{album_id}"), Map::new())
            .await
            .get("songs")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
    }

    pub async fn song_comments(&self, music_id: u64, offset: u32, limit: u32) -> Value {
        let mut p = Map::new();
        p.insert("rid".into(), json!(music_id));
        p.insert("offset".into(), json!(offset));
        p.insert("total".into(), json!("false"));
        p.insert("limit".into(), json!(limit));
        self.weapi_request(
            &format!("/weapi/v1/resource/comments/R_SO_4_{music_id}/"),
            p,
        )
        .await
    }

    pub async fn songs_detail(&self, ids: &[u64]) -> Vec<Value> {
        if ids.is_empty() {
            return Vec::new();
        }
        let c_vec: Vec<Value> = ids.iter().map(|id| json!({"id": id})).collect();
        let mut p = Map::new();
        p.insert(
            "c".into(),
            Value::String(serde_json::to_string(&c_vec).unwrap_or_default()),
        );
        p.insert(
            "ids".into(),
            Value::String(serde_json::to_string(ids).unwrap_or_default()),
        );
        self.weapi_request("/weapi/v3/song/detail", p)
            .await
            .get("songs")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
    }

    pub async fn songs_url_with_quality(
        &self,
        ids: &[u64],
        quality_override: Option<&str>,
    ) -> Vec<Value> {
        if ids.is_empty() {
            return Vec::new();
        }
        let level = match quality_override {
            Some(q) => music_quality_to_level(&Value::String(q.to_owned())),
            None => self.config_snapshot().music_quality_level(),
        };
        let ids_json = serde_json::to_string(ids).unwrap_or_else(|_| "[]".into());
        let mut p = Map::new();
        p.insert("ids".into(), Value::String(ids_json));
        p.insert("level".into(), Value::String(level.clone()));
        p.insert("encodeType".into(), json!(level_to_encode_type(&level)));

        let result = self
            .eapi_request("/api/song/enhance/player/url/v1", p)
            .await
            .get("data")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        if !result.is_empty() {
            return result;
        }

        let br = match level.as_str() {
            "exhigh" => 320_000,
            "higher" => 192_000,
            "standard" => 128_000,
            "lossless" | "hires" | "jymaster" => 999_000,
            _ => 320_000,
        };
        let mut fallback = Map::new();
        fallback.insert("ids".into(), json!(ids));
        fallback.insert("br".into(), json!(br));
        self.weapi_request("/weapi/song/enhance/player/url", fallback)
            .await
            .get("data")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
    }

    pub async fn songs_url(&self, ids: &[u64]) -> Vec<Value> {
        self.songs_url_with_quality(ids, None).await
    }

    pub async fn songs_url_typed(
        &self,
        ids: &[u64],
        quality_override: Option<&str>,
    ) -> Vec<SongUrlInfo> {
        self.songs_url_with_quality(ids, quality_override)
            .await
            .into_iter()
            .filter_map(|v| serde_json::from_value(v).ok())
            .collect()
    }

    async fn song_lyric_data(&self, music_id: u64) -> Value {
        let mut p = Map::new();
        p.insert("id".into(), json!(music_id));
        p.insert("cp".into(), json!(false));
        for k in ["tv", "lv", "rv", "kv", "yv", "ytv", "yrv"] {
            p.insert(k.into(), json!(0));
        }
        self.eapi_request("/api/song/lyric/v1", p).await
    }

    pub async fn song_lyrics_both(&self, music_id: u64) -> (Vec<String>, Vec<String>) {
        let data = self.song_lyric_data(music_id).await;
        let lrc = data
            .get("lrc")
            .and_then(|l| l.get("lyric"))
            .and_then(Value::as_str)
            .map(parse_raw_lyric_lines)
            .unwrap_or_default();
        let tlrc = data
            .get("tlyric")
            .and_then(|l| l.get("lyric"))
            .and_then(Value::as_str)
            .map(parse_raw_lyric_lines)
            .unwrap_or_default();
        (lrc, tlrc)
    }

    pub async fn dj_radios(&self, offset: u32, limit: u32) -> Vec<Value> {
        let mut p = Map::new();
        p.insert("limit".into(), json!(limit));
        p.insert("offset".into(), json!(offset));
        self.weapi_request("/weapi/djradio/hot/v1", p)
            .await
            .get("djRadios")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
    }

    pub async fn dj_programs(&self, radio_id: u64, asc: bool, offset: u32, limit: u32) -> Vec<Value> {
        let mut p = Map::new();
        p.insert("asc".into(), json!(asc));
        p.insert("radioId".into(), json!(radio_id));
        p.insert("offset".into(), json!(offset));
        p.insert("limit".into(), json!(limit));
        self.weapi_request("/weapi/dj/program/byradio", p)
            .await
            .get("programs")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(|prog| prog.get("mainSong").cloned())
                    .collect()
            })
            .unwrap_or_default()
    }

    pub async fn all_dj_programs(&self, radio_id: u64) -> Vec<Value> {
        let mut all = Vec::new();
        let mut offset = 0;
        let limit = 500;
        loop {
            let batch = self.dj_programs(radio_id, false, offset, limit).await;
            if batch.is_empty() {
                break;
            }
            let count = batch.len();
            all.extend(batch);
            if count < limit as usize {
                break;
            }
            offset += limit;
        }
        all
    }

    // ---- Aggregation Helpers (dig_info) ----

    pub async fn dig_songs(&self, raw_data: &[Value], is_dj_programs: bool) -> Vec<Song> {
        if raw_data.is_empty() {
            return Vec::new();
        }
        let sids: Vec<u64> = raw_data
            .iter()
            .filter_map(|x| x.get("id").and_then(Value::as_u64))
            .collect();
        if sids.is_empty() {
            return Vec::new();
        }

        let mut urls = Vec::new();
        for chunk in sids.chunks(350) {
            urls.extend(self.songs_url(chunk).await);
        }

        let mut sds = Vec::new();
        if is_dj_programs {
            sds.extend(raw_data.iter().cloned());
        } else {
            for chunk in sids.chunks(500) {
                sds.extend(self.songs_detail(chunk).await);
            }
            let detail_ids: HashSet<u64> = sds
                .iter()
                .filter_map(|s| s.get("id").and_then(Value::as_u64))
                .collect();
            for song in raw_data {
                if let Some(id) = song.get("id").and_then(Value::as_u64)
                    && !detail_ids.contains(&id)
                    && song.get("name").and_then(Value::as_str).is_some()
                {
                    sds.push(song.clone());
                }
            }
        }

        let mut url_map: HashMap<u64, &Value> = HashMap::with_capacity(urls.len());
        for u in &urls {
            if let Some(id) = u.get("id").and_then(Value::as_u64) {
                url_map.insert(id, u);
            }
        }

        let now = Self::now_secs();
        let mut enriched = Vec::with_capacity(sds.len());
        for mut s in sds {
            let Some(id) = s.get("id").and_then(Value::as_u64) else {
                continue;
            };
            let Some(u) = url_map.get(&id) else {
                error!("can't get song url, id: {id}");
                continue;
            };
            if let Some(obj) = s.as_object_mut() {
                obj.insert("url".into(), u.get("url").cloned().unwrap_or(Value::Null));
                obj.insert("br".into(), u.get("br").cloned().unwrap_or(json!(0)));
                obj.insert("type".into(), u.get("type").cloned().unwrap_or(json!("")));
                obj.insert("level".into(), u.get("level").cloned().unwrap_or(json!("")));
                obj.insert("expires".into(), u.get("expi").cloned().unwrap_or(json!(-1)));
                obj.insert("get_time".into(), json!(now));
                let free_trial = u
                    .get("freeTrialInfo")
                    .is_some_and(|v| !v.is_null() && v != &Value::Bool(false));
                obj.insert("free_trial".into(), json!(free_trial));
                obj.insert("media_duration".into(), json!(media_duration_seconds(u)));
            }
            enriched.push(s);
        }

        parse_songs(&enriched)
    }

    pub async fn dig_cloud_songs(&self, raw_data: &[Value]) -> Vec<Song> {
        let extracted = parse_cloud_songs(raw_data);
        self.dig_songs(&extracted, false).await
    }

    pub async fn dig_songs_by_ids(&self, ids: &[u64]) -> Vec<Song> {
        let raw: Vec<Value> = ids.iter().map(|id| json!({"id": id})).collect();
        self.dig_songs(&raw, false).await
    }

    pub async fn refresh_urls(&self, ids: &[u64]) -> Vec<RefreshedUrl> {
        let mut urls_info = Vec::new();
        for chunk in ids.chunks(350) {
            urls_info.extend(self.songs_url(chunk).await);
        }
        let now = Self::now_secs();
        urls_info
            .into_iter()
            .filter_map(|u| {
                let song_id = u.get("id")?.as_u64()?;
                let mp3_url = u
                    .get("url")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_owned();
                Some(RefreshedUrl {
                    song_id,
                    mp3_url,
                    song_type: u.get("type").and_then(Value::as_str).unwrap_or("").to_owned(),
                    level: u.get("level").and_then(Value::as_str).unwrap_or("").to_owned(),
                    expires: u.get("expi").and_then(Value::as_i64).unwrap_or(-1),
                    get_time: now,
                    free_trial: u
                        .get("freeTrialInfo")
                        .is_some_and(|v| !v.is_null() && v != &Value::Bool(false)),
                    media_duration: media_duration_seconds(&u),
                })
            })
            .collect()
    }

    pub fn dig_artists(raw: &[Value]) -> Vec<Artist> {
        parse_artists(raw)
    }

    pub fn dig_albums(raw: &[Value]) -> Vec<Album> {
        parse_albums(raw)
    }

    pub fn dig_playlists(raw: &[Value]) -> Vec<Playlist> {
        parse_playlists(raw)
    }
}

#[derive(Debug, Clone)]
pub struct RefreshedUrl {
    pub song_id: u64,
    pub mp3_url: String,
    pub song_type: String,
    pub level: String,
    pub expires: i64,
    pub get_time: f64,
    pub free_trial: bool,
    pub media_duration: u64,
}
