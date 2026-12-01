use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use musicbox_core::{
    Config, NetEaseApi, PlayMode, Song, Storage, is_lossless_level,
};
use rand::seq::SliceRandom;
use serde::{Deserialize, Serialize};
use tokio::sync::{Mutex, broadcast};
use tracing::{debug, warn};

use crate::backend::mpg123::Mpg123Backend;
use crate::backend::mpv::MpvBackend;
use crate::backend::native::NativeBackend;
use crate::backend::{AudioBackend, BackendEvent, TrackSource};
use crate::downloader::download_song_to_dir;
use crate::error::{PlayerError, Result};
use crate::notify::send_notification;

/// Allowed slack between catalog duration and played position when judging full EOF vs trial/truncation.
pub const EARLY_END_SLACK_SECONDS: f64 = 15.0;

pub fn playback_reached_song_end(
    played_seconds: f64,
    catalog_duration: u64,
    free_trial: bool,
) -> bool {
    if free_trial && (catalog_duration == 0 || played_seconds + 3.0 < catalog_duration as f64) {
        return false;
    }
    catalog_duration == 0 || played_seconds + EARLY_END_SLACK_SECONDS >= catalog_duration as f64
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PlaybackState {
    Playing,
    Paused,
    Stopped,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SongSummary {
    pub id: u64,
    pub name: String,
    pub artist: String,
    pub album: String,
    pub duration: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlayerStatus {
    pub state: PlaybackState,
    pub song: Option<SongSummary>,
    pub position: f64,
    pub length: u64,
    pub volume: u8,
    pub mode: String,
    pub backend: String,
    pub queue_index: usize,
    pub queue_size: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QueueItem {
    pub index: usize,
    pub song_id: u64,
    pub name: String,
    pub artist: String,
    pub current: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QueueList {
    pub items: Vec<QueueItem>,
    pub index: usize,
    pub size: usize,
}

#[derive(Debug, Clone)]
pub enum PlayerEvent {
    TrackChanged { song_id: Option<u64> },
    StateChanged(PlaybackState),
    Progress { position: f64, length: u64 },
    LyricsLoaded { song_id: u64 },
    QueueEnded,
    Notice(String),
}

struct InnerState {
    storage: Storage,
    config: Config,
    backend: Box<dyn AudioBackend>,
    backend_name: String,
    playing_flag: bool,
    playback_token: u64,
    process_location: f64,
    process_length: u64,
    incomplete_replay_id: Option<u64>,
    playinfo_starts: f64,
}

#[derive(Clone)]
pub struct PlayerEngine {
    api: NetEaseApi,
    inner: Arc<Mutex<InnerState>>,
    events_tx: broadcast::Sender<PlayerEvent>,
}

impl PlayerEngine {
    pub fn new(api: NetEaseApi, storage: Storage, config: Config) -> Self {
        let (events_tx, _) = broadcast::channel(128);
        let initial_backend: Box<dyn AudioBackend> =
            Box::new(NativeBackend::new(api.http_client().clone()));
        let backend_name = initial_backend.name().to_owned();

        let inner = Arc::new(Mutex::new(InnerState {
            storage,
            config,
            backend: initial_backend,
            backend_name,
            playing_flag: false,
            playback_token: 0,
            process_location: 0.0,
            process_length: 0,
            incomplete_replay_id: None,
            playinfo_starts: now_secs(),
        }));

        Self {
            api,
            inner,
            events_tx,
        }
    }

    pub fn subscribe(&self) -> broadcast::Receiver<PlayerEvent> {
        self.events_tx.subscribe()
    }

    pub fn api(&self) -> &NetEaseApi {
        &self.api
    }

    fn is_flac_url(url: &str) -> bool {
        let base = url.split('?').next().unwrap_or("").to_ascii_lowercase();
        base.ends_with(".flac") || base.contains(".flac/")
    }

    fn is_flac_song(song: &Song, url: &str) -> bool {
        song.song_type.eq_ignore_ascii_case("flac")
            || is_lossless_level(&song.level)
            || Self::is_flac_url(url)
    }

    fn choose_backend_name(config: &Config, song: &Song, url: &str) -> &'static str {
        match config.player_backend().to_ascii_lowercase().as_str() {
            "mpv" => "mpv",
            "mpg123" => {
                if Self::is_flac_song(song, url) {
                    "mpv"
                } else {
                    "mpg123"
                }
            }
            _ => "native",
        }
    }

    fn make_backend(&self, kind: &str, config: &Config) -> Box<dyn AudioBackend> {
        match kind {
            "mpv" => Box::new(MpvBackend::new(config.mpv_parameters())),
            "mpg123" => Box::new(Mpg123Backend::new(config.mpg123_parameters())),
            _ => Box::new(NativeBackend::new(self.api.http_client().clone())),
        }
    }

    fn spawn_backend_watcher(&self, mut rx: broadcast::Receiver<BackendEvent>) {
        let engine = self.clone();
        tokio::spawn(async move {
            loop {
                match rx.recv().await {
                    Ok(BackendEvent::Progress {
                        token,
                        position_secs,
                        duration_secs,
                    }) => {
                        let mut st = engine.inner.lock().await;
                        if st.playback_token != token {
                            return;
                        }
                        st.process_location = position_secs;
                        if duration_secs > 0 {
                            st.process_length = duration_secs;
                        }
                        let len = st.process_length;
                        drop(st);
                        let _ = engine.events_tx.send(PlayerEvent::Progress {
                            position: position_secs,
                            length: len,
                        });
                    }
                    Ok(BackendEvent::AudioQuality { token, label }) => {
                        let mut st = engine.inner.lock().await;
                        if st.playback_token != token {
                            return;
                        }
                        if let Some(sid) = current_song_id_from_state(&st)
                            && let Some(song) = st.storage.db.songs.get_mut(&sid)
                        {
                            song.audio_quality = label;
                        }
                    }
                    Ok(BackendEvent::Eof { token, played_secs }) => {
                        engine.on_backend_eof(token, played_secs).await;
                        return;
                    }
                    Ok(BackendEvent::Error { token, message }) => {
                        engine.on_backend_error(token, message).await;
                        return;
                    }
                    Err(broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(broadcast::error::RecvError::Closed) => return,
                }
            }
        });
    }

    async fn on_backend_eof(&self, token: u64, played_secs: f64) {
        let (song_opt, playing, mode) = {
            let st = self.inner.lock().await;
            if st.playback_token != token {
                return;
            }
            (
                current_song_from_state(&st),
                st.playing_flag,
                PlayMode::from_u8(st.storage.db.player_info.playing_mode),
            )
        };
        if !playing {
            return;
        }
        let Some(song) = song_opt else {
            return;
        };

        if playback_reached_song_end(played_secs, song.duration, song.free_trial) {
            let _ = self.next(1).await;
            return;
        }

        // Track ended early: if it's a copyright/VIP preview (free_trial or <= 60s),
        // or URL refresh doesn't yield a full track, automatically advance to next song.
        let is_short_preview = song.free_trial
            || played_secs <= 60.0
            || (song.media_duration > 0 && song.media_duration <= 60);

        if !is_short_preview {
            let should_retry = {
                let mut st = self.inner.lock().await;
                if st.incomplete_replay_id != Some(song.song_id) {
                    st.incomplete_replay_id = Some(song.song_id);
                    true
                } else {
                    false
                }
            };

            if should_retry && self.refresh_urls().await {
                let refreshed = {
                    let st = self.inner.lock().await;
                    current_song_from_state(&st)
                };
                if let Some(ref s) = refreshed
                    && !s.free_trial
                    && (s.media_duration as f64) >= played_secs + EARLY_END_SLACK_SECONDS
                    && playback_reached_song_end(s.media_duration as f64, s.duration, false)
                {
                    let _ = Box::pin(self.replay()).await;
                    return;
                }
            }
        }

        warn!(
            "preview/short track ended id={} name={} played={:.1}s catalog={} media={} free_trial={}; advancing",
            song.song_id,
            song.song_name,
            played_secs,
            song.duration,
            song.media_duration,
            song.free_trial
        );
        let msg = format!("《{}》试听结束（版权限制），自动切换下一首", song.song_name);
        self.notify_if_enabled("MusicBox", &msg).await;
        let _ = self.events_tx.send(PlayerEvent::Notice(msg));

        if mode == PlayMode::SingleLoop {
            // Avoid infinite-looping a 30s copyright preview in single-loop mode
            self.advance_on_playback_failure().await;
        } else {
            let _ = Box::pin(self.next(1)).await;
        }
    }

    async fn on_backend_error(&self, token: u64, message: String) {
        let (song_opt, playing) = {
            let st = self.inner.lock().await;
            if st.playback_token != token {
                return;
            }
            (current_song_from_state(&st), st.playing_flag)
        };
        if !playing {
            return;
        }
        warn!("playback backend error: {message}");

        if let Some(song) = song_opt
            && song.expires >= 0
            && song.get_time > 0.0
            && now_secs() - song.get_time >= song.expires as f64
            && self.refresh_urls().await
        {
            let _ = Box::pin(self.replay()).await;
            return;
        }

        self.notify_if_enabled("MusicBox", "版权限制或网络异常，无法播放此歌曲")
            .await;
        self.advance_on_playback_failure().await;
    }

    async fn advance_on_playback_failure(&self) {
        let (list_len, current_id) = {
            let st = self.inner.lock().await;
            (
                st.storage.db.player_info.player_list.len(),
                current_song_from_state(&st).map(|s| s.song_id),
            )
        };
        if list_len <= 1 {
            let _ = self.stop().await;
            return;
        }
        let _ = self.stop().await;
        self.advance_idx_next().await;
        let new_id = {
            let st = self.inner.lock().await;
            current_song_from_state(&st).map(|s| s.song_id)
        };
        if new_id.is_none() || new_id == current_id {
            let _ = self.stop().await;
            return;
        }
        let _ = Box::pin(self.replay()).await;
    }

    async fn notify_if_enabled(&self, summary: &str, body: &str) {
        let enabled = self.inner.lock().await.config.notifier_enabled();
        if enabled {
            send_notification(summary, body);
        }
    }

    pub async fn refresh_urls(&self) -> bool {
        let ids: Vec<u64> = {
            let st = self.inner.lock().await;
            st.storage
                .db
                .player_info
                .player_list
                .iter()
                .filter_map(|s| s.parse::<u64>().ok())
                .collect()
        };
        if ids.is_empty() {
            return false;
        }
        let refreshed = self.api.refresh_urls(&ids).await;
        if refreshed.is_empty() {
            return false;
        }
        let mut st = self.inner.lock().await;
        for item in refreshed {
            let key = item.song_id.to_string();
            if let Some(song) = st.storage.db.songs.get_mut(&key) {
                song.mp3_url = item.mp3_url;
                song.song_type = item.song_type;
                song.level = item.level;
                song.expires = item.expires;
                song.get_time = item.get_time;
                song.free_trial = item.free_trial;
                song.media_duration = item.media_duration;
            }
        }
        let has_url = current_song_from_state(&st).is_some_and(|s| !s.mp3_url.is_empty());
        let _ = st.storage.save();
        has_url
    }

    // ---- Queue & Playback Controls ----

    pub async fn status(&self) -> PlayerStatus {
        let st = self.inner.lock().await;
        let pi = &st.storage.db.player_info;
        let song = current_song_from_state(&st);
        let alive = st.backend.is_alive();
        let state = if pi.player_list.is_empty() || pi.idx >= pi.player_list.len() {
            PlaybackState::Stopped
        } else if alive {
            if st.playing_flag {
                PlaybackState::Playing
            } else {
                PlaybackState::Paused
            }
        } else {
            PlaybackState::Stopped
        };

        PlayerStatus {
            state,
            song: song.map(|s| SongSummary {
                id: s.song_id,
                name: s.song_name,
                artist: s.artist,
                album: s.album_name,
                duration: s.duration,
            }),
            position: (st.process_location * 10.0).round() / 10.0,
            length: st.process_length,
            volume: pi.playing_volume,
            mode: PlayMode::from_u8(pi.playing_mode).as_str().to_owned(),
            backend: st.backend_name.clone(),
            queue_index: pi.idx,
            queue_size: pi.player_list.len(),
        }
    }

    pub async fn current_song(&self) -> Option<Song> {
        let st = self.inner.lock().await;
        current_song_from_state(&st)
    }

    pub async fn playinfo_starts(&self) -> f64 {
        self.inner.lock().await.playinfo_starts
    }

    pub async fn new_player_list(
        &self,
        list_type: impl Into<String>,
        title: impl Into<String>,
        songs: Vec<Song>,
    ) {
        let mut st = self.inner.lock().await;
        st.storage.db.player_info.player_list_type = list_type.into();
        st.storage.db.player_info.player_list_title = title.into();
        st.storage.db.player_info.player_list.clear();
        st.storage.db.player_info.playing_order.clear();
        st.storage.db.player_info.random_index = 0;
        for song in songs {
            let sid = song.song_id.to_string();
            st.storage.db.player_info.player_list.push(sid.clone());
            st.storage.db.songs.insert(sid, song);
        }
        let _ = st.storage.save();
    }

    pub async fn append_songs(&self, songs: Vec<Song>) {
        let mut st = self.inner.lock().await;
        for song in songs {
            let sid = song.song_id.to_string();
            st.storage.db.player_info.player_list.push(sid.clone());
            st.storage.db.songs.insert(sid, song);
        }
        let _ = st.storage.save();
    }

    pub async fn queue_list(&self) -> QueueList {
        let st = self.inner.lock().await;
        let pi = &st.storage.db.player_info;
        let items = pi
            .player_list
            .iter()
            .enumerate()
            .map(|(index, sid)| {
                let song = st.storage.db.songs.get(sid);
                QueueItem {
                    index,
                    song_id: song
                        .map(|s| s.song_id)
                        .unwrap_or_else(|| sid.parse().unwrap_or(0)),
                    name: song.map(|s| s.song_name.clone()).unwrap_or_default(),
                    artist: song.map(|s| s.artist.clone()).unwrap_or_default(),
                    current: index == pi.idx,
                }
            })
            .collect();
        QueueList {
            items,
            index: pi.idx,
            size: pi.player_list.len(),
        }
    }

    pub async fn queue_songs(&self) -> (String, String, Vec<Song>, usize) {
        let st = self.inner.lock().await;
        let pi = &st.storage.db.player_info;
        let songs = pi
            .player_list
            .iter()
            .filter_map(|sid| st.storage.db.songs.get(sid).cloned())
            .collect();
        (
            pi.player_list_type.clone(),
            pi.player_list_title.clone(),
            songs,
            pi.idx,
        )
    }

    pub async fn queue_clear(&self) -> QueueList {
        let _ = self.stop().await;
        self.new_player_list("", "", Vec::new()).await;
        {
            let mut st = self.inner.lock().await;
            st.storage.db.player_info.idx = 0;
            let _ = st.storage.save();
        }
        self.queue_list().await
    }

    pub async fn play_song_id(&self, song_id: u64) -> Result<PlayerStatus> {
        let songs = self.api.dig_songs_by_ids(&[song_id]).await;
        if songs.is_empty() {
            return Err(PlayerError::Api(format!("歌曲 {song_id} 不可播放")));
        }
        self.new_player_list("songs", format!("song-{song_id}"), songs)
            .await;
        self.stop().await?;
        {
            let mut st = self.inner.lock().await;
            st.storage.db.player_info.idx = 0;
        }
        self.replay().await?;
        Ok(self.status().await)
    }

    pub async fn play_playlist(&self, playlist_id: u64) -> Result<PlayerStatus> {
        let track_ids = self.api.playlist_songlist(playlist_id).await;
        let songs = self.api.dig_songs(&track_ids, false).await;
        if songs.is_empty() {
            return Err(PlayerError::Api(format!(
                "歌单 {playlist_id} 为空或不存在"
            )));
        }
        self.new_player_list("songs", format!("playlist-{playlist_id}"), songs)
            .await;
        self.stop().await?;
        {
            let mut st = self.inner.lock().await;
            st.storage.db.player_info.idx = 0;
        }
        self.replay().await?;
        Ok(self.status().await)
    }

    pub async fn play_index(&self, index: usize) -> Result<PlayerStatus> {
        let len = self.inner.lock().await.storage.db.player_info.player_list.len();
        if index >= len {
            return Err(PlayerError::InvalidIndex(index));
        }
        self.stop().await?;
        {
            let mut st = self.inner.lock().await;
            st.storage.db.player_info.idx = index;
        }
        self.replay().await?;
        Ok(self.status().await)
    }

    pub async fn play_or_pause(&self, idx: usize, switch_flag: bool) -> Result<PlayerStatus> {
        let (is_empty, cur_idx, alive) = {
            let st = self.inner.lock().await;
            (
                st.storage.db.player_info.player_list.is_empty(),
                st.storage.db.player_info.idx,
                st.backend.is_alive(),
            )
        };
        if is_empty {
            return Err(PlayerError::EmptyQueue);
        }
        if cur_idx == idx && switch_flag {
            if !alive {
                self.replay().await?;
            } else {
                self.toggle().await?;
            }
        } else {
            self.stop().await?;
            {
                let mut st = self.inner.lock().await;
                st.storage.db.player_info.idx = idx;
            }
            self.replay().await?;
        }
        Ok(self.status().await)
    }

    pub async fn play_or_resume(&self) -> Result<PlayerStatus> {
        let (is_empty, alive, playing) = {
            let st = self.inner.lock().await;
            (
                st.storage.db.player_info.player_list.is_empty(),
                st.backend.is_alive(),
                st.playing_flag,
            )
        };
        if is_empty {
            return Err(PlayerError::EmptyQueue);
        }
        if !alive {
            self.replay().await?;
        } else if !playing {
            self.resume().await?;
        }
        Ok(self.status().await)
    }

    pub async fn replay(&self) -> Result<()> {
        let (song_opt, volume, config) = {
            let mut st = self.inner.lock().await;
            let pi = &st.storage.db.player_info;
            if pi.idx >= pi.player_list.len() {
                let _ = st.backend.stop().await;
                st.playing_flag = false;
                let _ = self.events_tx.send(PlayerEvent::QueueEnded);
                return Ok(());
            }
            (
                current_song_from_state(&st),
                pi.playing_volume,
                st.config.clone(),
            )
        };

        let Some(song) = song_opt else {
            return Ok(());
        };

        let (url_or_path, is_local) = match &song.cache {
            Some(path) if Path::new(path).is_file() => (path.clone(), true),
            _ => (song.mp3_url.clone(), false),
        };
        if url_or_path.is_empty() {
            self.notify_if_enabled("MusicBox", "版权限制，无法播放此歌曲")
                .await;
            self.advance_on_playback_failure().await;
            return Ok(());
        }

        let desired_backend = Self::choose_backend_name(&config, &song, &url_or_path);

        let (token, rx) = {
            let mut st = self.inner.lock().await;
            let _ = st.backend.stop().await;
            st.playback_token += 1;
            let token = st.playback_token;
            st.playing_flag = true;
            st.process_location = 0.0;
            st.process_length = song.duration.max(1);
            st.playinfo_starts = now_secs();
            st.incomplete_replay_id = None;

            if st.backend_name != desired_backend {
                st.backend = self.make_backend(desired_backend, &config);
                st.backend_name = desired_backend.to_owned();
            }

            let source = TrackSource {
                url_or_path: url_or_path.clone(),
                is_local_file: is_local,
                duration_secs: song.duration,
                token,
            };

            let play_res = st.backend.play(source.clone(), volume).await;
            if let Err(err) = play_res {
                // Graceful fallback to pure-Rust native backend if mpv/mpg123 isn't installed
                if st.backend_name != "native" {
                    warn!(
                        "backend {} failed ({err}), falling back to native Rust audio",
                        st.backend_name
                    );
                    st.backend = self.make_backend("native", &config);
                    st.backend_name = "native".into();
                    st.backend.play(source, volume).await?;
                } else {
                    st.playing_flag = false;
                    return Err(err);
                }
            }
            let rx = st.backend.subscribe();
            let _ = st.storage.save();
            (token, rx)
        };

        let _ = token;
        self.spawn_backend_watcher(rx);

        let body = format!("正在播放: {}\n{} - {}", song.song_name, song.artist, song.album_name);
        self.notify_if_enabled("NetEase MusicBox", &body).await;
        let _ = self.events_tx.send(PlayerEvent::TrackChanged {
            song_id: Some(song.song_id),
        });
        let _ = self
            .events_tx
            .send(PlayerEvent::StateChanged(PlaybackState::Playing));

        // Fetch lyrics asynchronously
        self.spawn_lyric_fetch(song.song_id);

        // Optional local cache download
        if !is_local && config.cache_enabled() {
            self.spawn_cache_download(song);
        }

        Ok(())
    }

    fn spawn_lyric_fetch(&self, song_id: u64) {
        let engine = self.clone();
        tokio::spawn(async move {
            let needs_fetch = {
                let st = engine.inner.lock().await;
                st.storage
                    .db
                    .songs
                    .get(&song_id.to_string())
                    .is_some_and(|s| s.lyric.is_empty())
            };
            if !needs_fetch {
                return;
            }
            let (lrc, tlrc) = engine.api.song_lyrics_both(song_id).await;
            let mut st = engine.inner.lock().await;
            if let Some(song) = st.storage.db.songs.get_mut(&song_id.to_string()) {
                song.lyric = lrc;
                song.tlyric = tlrc;
            }
            let _ = st.storage.save();
            drop(st);
            let _ = engine
                .events_tx
                .send(PlayerEvent::LyricsLoaded { song_id });
        });
    }

    fn spawn_cache_download(&self, song: Song) {
        let engine = self.clone();
        tokio::spawn(async move {
            let dest = engine.api.paths().download_dir.clone();
            match download_song_to_dir(engine.api.http_client(), &song, &dest, " - ").await {
                Ok(path) => {
                    let mut st = engine.inner.lock().await;
                    if let Some(s) = st.storage.db.songs.get_mut(&song.song_id.to_string()) {
                        s.cache = Some(path.to_string_lossy().to_string());
                    }
                    let _ = st.storage.save();
                    debug!("cached song {} -> {}", song.song_id, path.display());
                }
                Err(e) => warn!("cache download failed for {}: {e}", song.song_id),
            }
        });
    }

    pub async fn cache_song(&self, song: Song) {
        self.spawn_cache_download(song);
    }

    pub async fn pause(&self) -> Result<PlayerStatus> {
        let mut st = self.inner.lock().await;
        if st.backend.is_alive() && st.playing_flag {
            st.playing_flag = false;
            st.playinfo_starts = now_secs();
            let _ = st.backend.pause().await;
            let _ = self
                .events_tx
                .send(PlayerEvent::StateChanged(PlaybackState::Paused));
        }
        drop(st);
        Ok(self.status().await)
    }

    pub async fn resume(&self) -> Result<PlayerStatus> {
        let (alive, playing, is_empty) = {
            let st = self.inner.lock().await;
            (
                st.backend.is_alive(),
                st.playing_flag,
                st.storage.db.player_info.player_list.is_empty(),
            )
        };
        if !alive {
            if !is_empty {
                self.replay().await?;
            }
        } else if !playing {
            let mut st = self.inner.lock().await;
            st.playing_flag = true;
            st.playinfo_starts = now_secs();
            let _ = st.backend.resume().await;
            let _ = self
                .events_tx
                .send(PlayerEvent::StateChanged(PlaybackState::Playing));
        }
        Ok(self.status().await)
    }

    pub async fn toggle(&self) -> Result<PlayerStatus> {
        let (alive, playing, is_empty) = {
            let st = self.inner.lock().await;
            (
                st.backend.is_alive(),
                st.playing_flag,
                st.storage.db.player_info.player_list.is_empty(),
            )
        };
        if !alive {
            if !is_empty {
                self.replay().await?;
            }
        } else if playing {
            self.pause().await?;
        } else {
            self.resume().await?;
        }
        Ok(self.status().await)
    }

    pub async fn stop(&self) -> Result<PlayerStatus> {
        {
            let mut st = self.inner.lock().await;
            st.playback_token += 1;
            st.playing_flag = false;
            let _ = st.backend.stop().await;
            let _ = st.storage.save();
        }
        let _ = self
            .events_tx
            .send(PlayerEvent::StateChanged(PlaybackState::Stopped));
        Ok(self.status().await)
    }

    async fn advance_idx_next(&self) {
        let mut st = self.inner.lock().await;
        let pi = &mut st.storage.db.player_info;
        let len = pi.player_list.len();
        if len == 0 || pi.idx >= len {
            return;
        }
        match PlayMode::from_u8(pi.playing_mode) {
            PlayMode::Ordered => {
                if pi.idx < len {
                    pi.idx += 1;
                }
            }
            PlayMode::OrderedLoop => {
                pi.idx = (pi.idx + 1) % len;
            }
            PlayMode::SingleLoop => {}
            PlayMode::Random | PlayMode::RandomLoop => {
                if need_to_shuffle(pi) {
                    shuffle_order(pi);
                    if let Some(pos) = pi.playing_order.iter().position(|&x| x == pi.idx) {
                        pi.playing_order.swap(0, pos);
                    }
                }
                let order_len = pi.playing_order.len();
                pi.random_index += 1;
                if PlayMode::from_u8(pi.playing_mode) == PlayMode::RandomLoop {
                    pi.random_index %= order_len;
                }
                if pi.random_index >= order_len {
                    pi.idx = len;
                } else {
                    pi.idx = pi.playing_order[pi.random_index];
                }
            }
        }
    }

    async fn advance_idx_prev(&self) {
        let mut st = self.inner.lock().await;
        let pi = &mut st.storage.db.player_info;
        let len = pi.player_list.len();
        if len == 0 || pi.idx >= len {
            return;
        }
        match PlayMode::from_u8(pi.playing_mode) {
            PlayMode::Ordered => {
                pi.idx = pi.idx.saturating_sub(1);
            }
            PlayMode::OrderedLoop => {
                pi.idx = (pi.idx + len - 1) % len;
            }
            PlayMode::SingleLoop => {}
            PlayMode::Random | PlayMode::RandomLoop => {
                if need_to_shuffle(pi) {
                    shuffle_order(pi);
                }
                let order_len = pi.playing_order.len();
                if pi.random_index == 0 {
                    if PlayMode::from_u8(pi.playing_mode) == PlayMode::RandomLoop {
                        pi.random_index = order_len - 1;
                    }
                } else {
                    pi.random_index -= 1;
                }
                pi.idx = pi.playing_order[pi.random_index];
            }
        }
    }

    pub async fn next(&self, count: usize) -> Result<PlayerStatus> {
        if self.inner.lock().await.storage.db.player_info.player_list.is_empty() {
            return Err(PlayerError::EmptyQueue);
        }
        for _ in 0..count.max(1) {
            self.stop().await?;
            self.advance_idx_next().await;
        }
        self.replay().await?;
        Ok(self.status().await)
    }

    pub async fn prev(&self, count: usize) -> Result<PlayerStatus> {
        if self.inner.lock().await.storage.db.player_info.player_list.is_empty() {
            return Err(PlayerError::EmptyQueue);
        }
        for _ in 0..count.max(1) {
            self.stop().await?;
            self.advance_idx_prev().await;
        }
        self.replay().await?;
        Ok(self.status().await)
    }

    pub async fn shuffle(&self) -> Result<PlayerStatus> {
        self.stop().await?;
        {
            let mut st = self.inner.lock().await;
            let pi = &mut st.storage.db.player_info;
            if pi.player_list.is_empty() {
                return Err(PlayerError::EmptyQueue);
            }
            pi.playing_mode = PlayMode::Random.as_u8();
            shuffle_order(pi);
            pi.idx = pi.playing_order[0];
        }
        self.replay().await?;
        Ok(self.status().await)
    }

    pub async fn set_volume(&self, volume: i32) -> Result<PlayerStatus> {
        let clamped = volume.clamp(0, 100) as u8;
        {
            let mut st = self.inner.lock().await;
            st.storage.db.player_info.playing_volume = clamped;
            if st.backend.is_alive() {
                let _ = st.backend.set_volume(clamped).await;
            }
            let _ = st.storage.save();
        }
        Ok(self.status().await)
    }

    pub async fn tune_volume(&self, delta: i32) -> Result<PlayerStatus> {
        let cur = self.inner.lock().await.storage.db.player_info.playing_volume as i32;
        self.set_volume(cur + delta).await
    }

    pub async fn set_mode(&self, mode: PlayMode) -> Result<PlayerStatus> {
        {
            let mut st = self.inner.lock().await;
            st.storage.db.player_info.playing_mode = mode.as_u8();
            let _ = st.storage.save();
        }
        Ok(self.status().await)
    }

    pub async fn cycle_mode(&self) -> Result<PlayerStatus> {
        let next = {
            let st = self.inner.lock().await;
            PlayMode::from_u8(st.storage.db.player_info.playing_mode).next()
        };
        self.set_mode(next).await
    }

    pub async fn seek(&self, seconds: i64, relative: bool) -> Result<PlayerStatus> {
        let mut st = self.inner.lock().await;
        if !st.backend.is_alive() {
            return Err(PlayerError::NoActiveTrack);
        }
        if !st.backend.supports_seek() {
            return Err(PlayerError::NotSupported(format!(
                "{} 后端不支持 seek",
                st.backend_name
            )));
        }
        let target_secs = if relative {
            (st.process_location + seconds as f64)
                .clamp(0.0, st.process_length.max(1) as f64)
        } else {
            (seconds.max(0) as f64).min(st.process_length.max(1) as f64)
        };
        let new_pos = st
            .backend
            .seek(Duration::from_secs_f64(target_secs), false)
            .await?;
        st.process_location = new_pos;
        drop(st);
        Ok(self.status().await)
    }

    pub async fn current_lyrics(&self) -> Result<(u64, String, Vec<String>, Vec<String>)> {
        let song = self.current_song().await.ok_or(PlayerError::NoActiveTrack)?;
        let (lrc, tlrc) = if !song.lyric.is_empty() {
            (song.lyric, song.tlyric)
        } else {
            self.api.song_lyrics_both(song.song_id).await
        };
        Ok((song.song_id, song.song_name, lrc, tlrc))
    }

    pub async fn save_storage(&self) {
        let st = self.inner.lock().await;
        let _ = st.storage.save();
    }
}

fn now_secs() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

fn current_song_id_from_state(st: &InnerState) -> Option<String> {
    let pi = &st.storage.db.player_info;
    pi.player_list.get(pi.idx).cloned()
}

fn current_song_from_state(st: &InnerState) -> Option<Song> {
    let sid = current_song_id_from_state(st)?;
    st.storage.db.songs.get(&sid).cloned()
}

fn need_to_shuffle(pi: &musicbox_core::PlayerInfo) -> bool {
    pi.random_index >= pi.playing_order.len()
        || pi.playing_order.get(pi.random_index) != Some(&pi.idx)
}

fn shuffle_order(pi: &mut musicbox_core::PlayerInfo) {
    pi.playing_order = (0..pi.player_list.len()).collect();
    pi.playing_order.shuffle(&mut rand::thread_rng());
    pi.random_index = 0;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_playback_reached_song_end_logic() {
        // Complete song within 15s slack
        assert!(playback_reached_song_end(230.0, 240, false));
        // Early truncation (e.g. 45s played of 240s track)
        assert!(!playback_reached_song_end(45.0, 240, false));
        // Free trial shorter than full song
        assert!(!playback_reached_song_end(30.0, 240, true));
        // Free trial with unknown catalog duration
        assert!(!playback_reached_song_end(30.0, 0, true));
        // Unknown catalog duration, non-trial
        assert!(playback_reached_song_end(10.0, 0, false));
    }
}
