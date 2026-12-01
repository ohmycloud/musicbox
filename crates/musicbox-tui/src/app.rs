use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crossterm::event::{Event, EventStream, KeyCode, KeyEvent, MouseEventKind};
use futures_util::StreamExt;
use musicbox_core::lyric::{SyncedLyrics, build_synced_lyrics};
use musicbox_core::qr::render_qr_ascii;
use musicbox_core::search::fuzzy_filter;
use musicbox_core::{
    Album, AppPaths, Artist, Config, NetEaseApi, PlayMode, Playlist, Song, Storage, ToplistChart,
};
use musicbox_player::{PlaybackState, PlayerEngine, PlayerEvent, PlayerStatus};
use serde_json::Value;
use tokio::sync::mpsc;

use crate::input::{InputParser, UiAction, shortcut_rows};
use crate::theme::Theme;

#[derive(Debug, Clone)]
pub enum MenuItem {
    MainEntry(&'static str),
    Toplist(ToplistChart),
    Artist(Artist),
    ArtistAction { label: String, artist_id: u64, is_albums: bool },
    Album(Album),
    Playlist(Playlist),
    RecommendChoice { title: &'static str, is_classes: bool },
    PlaylistCategory(String),
    PlaylistSubCategory(String),
    Song(Box<Song>),
    DjRadio { id: u64, name: String, dj_name: String },
    SearchCategory { label: &'static str, kind: SearchKind },
    Comment(String),
    HelpRow { key: String, name: String, desc: String },
    FuzzyMatch { display: String, origin_index: usize },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SearchKind {
    Songs,
    Artists,
    Albums,
    DjRadios,
    Playlists,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PageKind {
    Main,
    Toplists,
    Artists,
    ArtistInfo,
    Albums,
    RecommendLists,
    TopPlaylists,
    Playlists,
    PlaylistClasses,
    PlaylistClassDetail,
    Songs,
    FmSongs,
    DjRadios,
    DjPrograms,
    SearchMenu,
    Comments,
    Collection,
    DjList,
    Help,
    FuzzyResult,
}

#[derive(Debug, Clone)]
pub struct PageState {
    pub kind: PageKind,
    pub title: String,
    pub items: Vec<MenuItem>,
    pub selected: usize,
    pub offset: usize,
}

#[derive(Debug, Clone)]
pub enum InputPurpose {
    FuzzySearch,
    RemoteSearch(SearchKind, String),
    CountdownMinutes,
}

#[derive(Debug, Clone)]
pub enum ModalState {
    None,
    Input {
        prompt: String,
        buffer: String,
        purpose: InputPurpose,
    },
    QrLogin {
        qr_ascii: String,
        status: String,
        unikey: String,
    },
}

pub enum BgMessage {
    PageLoaded {
        kind: PageKind,
        title: String,
        items: Vec<MenuItem>,
    },
    QrReady {
        unikey: String,
        qr_ascii: String,
    },
    QrStatus {
        code: i64,
        text: String,
        logged_in_user: Option<(u64, String)>,
    },
    Toast(String),
    FmAppended(Vec<Song>),
    LoadingDone,
}

pub struct App {
    pub api: NetEaseApi,
    pub engine: PlayerEngine,
    pub config: Config,
    pub storage: Storage,
    pub theme: Theme,
    pub parser: InputParser,

    pub page: PageState,
    pub stack: Vec<PageState>,
    pub dj_list: Vec<Song>,
    pub at_playing_list: bool,
    pub loading: bool,
    pub modal: ModalState,
    pub toast: Option<(String, Instant)>,
    pub quit: bool,
    pub step: usize,

    pub status: PlayerStatus,
    pub current_song: Option<Song>,
    pub synced_lyrics: SyncedLyrics,
    pub playinfo_starts: f64,
    pub menu_starts: f64,
    pub countdown_deadline: Option<Instant>,

    bg_tx: mpsc::UnboundedSender<BgMessage>,
    bg_rx: mpsc::UnboundedReceiver<BgMessage>,
}

impl App {
    pub async fn new(paths: AppPaths) -> musicbox_core::Result<Self> {
        let config = Config::load(&paths)?;
        let storage = Storage::load(&paths)?;
        let api = NetEaseApi::new(paths.clone(), config.clone())?;
        let engine = PlayerEngine::new(api.clone(), storage.clone(), config.clone());
        let theme = Theme::from_config(&config);
        let parser = InputParser::new(config.keymap());
        let step = config.page_length().max(1);
        let status = engine.status().await;
        let current_song = engine.current_song().await;
        let synced_lyrics = current_song
            .as_ref()
            .map(|s| build_synced_lyrics(&s.lyric, &s.tlyric, config.translation_enabled()))
            .unwrap_or_default();
        let (bg_tx, bg_rx) = mpsc::unbounded_channel();

        Ok(Self {
            api,
            engine,
            config,
            storage,
            theme,
            parser,
            page: Self::main_page(),
            stack: Vec::new(),
            dj_list: Vec::new(),
            at_playing_list: false,
            loading: false,
            modal: ModalState::None,
            toast: None,
            quit: false,
            step,
            status,
            current_song,
            synced_lyrics,
            playinfo_starts: now_secs(),
            menu_starts: now_secs(),
            countdown_deadline: None,
            bg_tx,
            bg_rx,
        })
    }

    pub fn main_page() -> PageState {
        PageState {
            kind: PageKind::Main,
            title: "网易云音乐".into(),
            items: vec![
                MenuItem::MainEntry("排行榜"),
                MenuItem::MainEntry("艺术家"),
                MenuItem::MainEntry("新碟上架"),
                MenuItem::MainEntry("精选歌单"),
                MenuItem::MainEntry("我的歌单"),
                MenuItem::MainEntry("我的云盘"),
                MenuItem::MainEntry("主播电台"),
                MenuItem::MainEntry("每日推荐歌曲"),
                MenuItem::MainEntry("每日推荐歌单"),
                MenuItem::MainEntry("私人FM"),
                MenuItem::MainEntry("搜索"),
                MenuItem::MainEntry("帮助"),
            ],
            selected: 0,
            offset: 0,
        }
    }

    pub fn show_toast(&mut self, msg: impl Into<String>) {
        self.toast = Some((msg.into(), Instant::now() + Duration::from_secs(4)));
    }

    pub fn active_toast(&self) -> Option<&str> {
        self.toast
            .as_ref()
            .filter(|(_, exp)| Instant::now() < *exp)
            .map(|(s, _)| s.as_str())
    }

    pub fn countdown_remaining_secs(&self) -> Option<u64> {
        self.countdown_deadline
            .map(|d| d.saturating_duration_since(Instant::now()).as_secs())
    }

    pub async fn run_loop<B: ratatui::backend::Backend>(
        &mut self,
        terminal: &mut ratatui::Terminal<B>,
    ) -> anyhow::Result<()> {
        let mut events = EventStream::new();
        let mut player_rx = self.engine.subscribe();
        let mut tick = tokio::time::interval(Duration::from_millis(150));

        while !self.quit {
            if let Some(deadline) = self.countdown_deadline
                && Instant::now() >= deadline
            {
                self.quit = true;
                break;
            }

            terminal.draw(|f| crate::views::render(f, self))?;

            tokio::select! {
                _ = tick.tick() => {
                    self.status = self.engine.status().await;
                }
                Some(bg) = self.bg_rx.recv() => {
                    self.handle_bg_message(bg).await;
                }
                Ok(pe) = player_rx.recv() => {
                    self.handle_player_event(pe).await;
                }
                Some(Ok(ev)) = events.next() => {
                    self.handle_term_event(ev).await;
                }
            }
        }

        let _ = self.engine.stop().await;
        self.storage.save().ok();
        Ok(())
    }

    async fn handle_player_event(&mut self, ev: PlayerEvent) {
        match ev {
            PlayerEvent::TrackChanged { song_id } => {
                self.current_song = self.engine.current_song().await;
                self.playinfo_starts = self.engine.playinfo_starts().await;
                self.status = self.engine.status().await;
                if let Some(ref song) = self.current_song {
                    self.synced_lyrics = build_synced_lyrics(
                        &song.lyric,
                        &song.tlyric,
                        self.config.translation_enabled(),
                    );
                }
                if self.at_playing_list {
                    self.sync_playing_list_view().await;
                } else if let Some(sid) = song_id
                    && let Some(pos) = self.page.items.iter().position(|item| {
                        matches!(item, MenuItem::Song(s) if s.song_id == sid)
                    })
                {
                    self.page.selected = pos;
                    self.menu_starts = now_secs();
                    self.sync_offset();
                }
            }
            PlayerEvent::LyricsLoaded { .. } => {
                self.current_song = self.engine.current_song().await;
                if let Some(ref song) = self.current_song {
                    self.synced_lyrics = build_synced_lyrics(
                        &song.lyric,
                        &song.tlyric,
                        self.config.translation_enabled(),
                    );
                }
            }
            PlayerEvent::StateChanged(st) => {
                self.status.state = st;
                self.playinfo_starts = self.engine.playinfo_starts().await;
            }
            PlayerEvent::Progress { position, length } => {
                self.status.position = position;
                self.status.length = length;
            }
            PlayerEvent::QueueEnded => {
                if self.page.kind == PageKind::FmSongs {
                    self.fetch_more_fm();
                }
            }
            PlayerEvent::Notice(msg) => {
                self.show_toast(msg);
            }
        }
    }

    async fn handle_bg_message(&mut self, msg: BgMessage) {
        match msg {
            BgMessage::PageLoaded { kind, title, items } => {
                self.loading = false;
                self.stack.push(self.page.clone());
                self.at_playing_list = false;
                self.page = PageState {
                    kind,
                    title,
                    items,
                    selected: 0,
                    offset: 0,
                };
            }
            BgMessage::QrReady { unikey, qr_ascii } => {
                self.loading = false;
                self.modal = ModalState::QrLogin {
                    qr_ascii,
                    status: "等待网易云音乐 App 扫码...".into(),
                    unikey: unikey.clone(),
                };
                self.spawn_qr_poller(unikey);
            }
            BgMessage::QrStatus {
                code,
                text,
                logged_in_user,
            } => {
                if let ModalState::QrLogin { status, .. } = &mut self.modal {
                    *status = text.clone();
                }
                if code == 803 {
                    if let Some((uid, nick)) = logged_in_user {
                        self.storage.login(nick.clone(), uid, nick.clone());
                        let _ = self.storage.save();
                        self.show_toast(format!("登录成功: {nick}"));
                    }
                    self.modal = ModalState::None;
                } else if code == 800 {
                    self.show_toast("二维码已过期，请按 Enter 重试或按 q 取消");
                }
            }
            BgMessage::Toast(msg) => {
                self.loading = false;
                self.show_toast(msg);
            }
            BgMessage::FmAppended(songs) => {
                self.loading = false;
                if !songs.is_empty() {
                    self.engine.append_songs(songs).await;
                    if self.page.kind == PageKind::FmSongs {
                        self.sync_playing_list_view().await;
                    }
                    if self.status.state != PlaybackState::Playing {
                        let _ = self.engine.play_or_resume().await;
                    }
                }
            }
            BgMessage::LoadingDone => {
                self.loading = false;
            }
        }
    }

    async fn handle_term_event(&mut self, ev: Event) {
        match ev {
            Event::Key(key) => {
                if !matches!(self.modal, ModalState::None) {
                    self.handle_modal_key(key).await;
                    return;
                }
                if let Some(action) = self.parser.feed(key) {
                    self.handle_action(action).await;
                }
            }
            Event::Mouse(m) if self.config.mouse_movement() => match m.kind {
                MouseEventKind::ScrollDown => self.move_selection(1),
                MouseEventKind::ScrollUp => self.move_selection(-1),
                _ => {}
            },
            _ => {}
        }
    }

    async fn handle_modal_key(&mut self, key: KeyEvent) {
        match &mut self.modal {
            ModalState::Input { buffer, .. } => match key.code {
                KeyCode::Esc => {
                    self.modal = ModalState::None;
                }
                KeyCode::Backspace => {
                    buffer.pop();
                }
                KeyCode::Char(c) => {
                    if buffer.chars().count() < 60 {
                        buffer.push(c);
                    }
                }
                KeyCode::Enter => {
                    let modal = std::mem::replace(&mut self.modal, ModalState::None);
                    if let ModalState::Input { buffer, purpose, .. } = modal {
                        self.submit_input(buffer, purpose).await;
                    }
                }
                _ => {}
            },
            ModalState::QrLogin { .. } => match key.code {
                KeyCode::Esc | KeyCode::Char('q') | KeyCode::Char('Q') => {
                    self.modal = ModalState::None;
                }
                KeyCode::Enter => {
                    self.start_qr_login();
                }
                _ => {}
            },
            ModalState::None => {}
        }
    }

    async fn submit_input(&mut self, raw: String, purpose: InputPurpose) {
        let query = raw.trim().to_owned();
        if query.is_empty() {
            return;
        }
        match purpose {
            InputPurpose::CountdownMinutes => match query.parse::<u64>() {
                Ok(mins) if mins > 0 => {
                    self.countdown_deadline =
                        Some(Instant::now() + Duration::from_secs(mins * 60));
                    self.show_toast(format!("已设置 {mins} 分钟后定时退出"));
                }
                _ => self.show_toast("请输入正整数分钟数"),
            },
            InputPurpose::FuzzySearch => {
                let indices = fuzzy_filter(
                    &query,
                    &self.page.items,
                    menu_item_search_text,
                    (self.step * 2).max(20),
                );
                if indices.is_empty() {
                    self.show_toast(format!("未找到匹配「{query}」的条目"));
                    return;
                }
                let matched_items: Vec<MenuItem> = indices
                    .into_iter()
                    .map(|idx| MenuItem::FuzzyMatch {
                        display: menu_item_display(&self.page.items[idx]),
                        origin_index: idx,
                    })
                    .collect();
                self.stack.push(self.page.clone());
                self.page = PageState {
                    kind: PageKind::FuzzyResult,
                    title: format!("{} > 模糊搜索: {query}", self.page.title),
                    items: matched_items,
                    selected: 0,
                    offset: 0,
                };
            }
            InputPurpose::RemoteSearch(kind, label) => {
                self.loading = true;
                let api = self.api.clone();
                let tx = self.bg_tx.clone();
                tokio::spawn(async move {
                    let (stype, cat_key, page_kind) = match kind {
                        SearchKind::Songs => (1, "songs", PageKind::Songs),
                        SearchKind::Artists => (100, "artists", PageKind::Artists),
                        SearchKind::Albums => (10, "albums", PageKind::Albums),
                        SearchKind::Playlists => (1000, "playlists", PageKind::Playlists),
                        SearchKind::DjRadios => (1009, "djRadios", PageKind::DjRadios),
                    };
                    let res = api.search(&query, stype, 0, 50).await;
                    let raw_list = res
                        .get(cat_key)
                        .and_then(Value::as_array)
                        .cloned()
                        .unwrap_or_default();
                    let items: Vec<MenuItem> = match kind {
                        SearchKind::Songs => api
                            .dig_songs(&raw_list, false)
                            .await
                            .into_iter()
                            .map(|s| MenuItem::Song(Box::new(s)))
                            .collect(),
                        SearchKind::Artists => NetEaseApi::dig_artists(&raw_list)
                            .into_iter()
                            .map(MenuItem::Artist)
                            .collect(),
                        SearchKind::Albums => NetEaseApi::dig_albums(&raw_list)
                            .into_iter()
                            .map(MenuItem::Album)
                            .collect(),
                        SearchKind::Playlists => NetEaseApi::dig_playlists(&raw_list)
                            .into_iter()
                            .map(MenuItem::Playlist)
                            .collect(),
                        SearchKind::DjRadios => raw_list
                            .iter()
                            .filter_map(parse_dj_radio_item)
                            .collect(),
                    };
                    if items.is_empty() {
                        let _ = tx.send(BgMessage::Toast(format!("未搜到「{query}」相关内容")));
                    } else {
                        let _ = tx.send(BgMessage::PageLoaded {
                            kind: page_kind,
                            title: format!("{label}: {query}"),
                            items,
                        });
                    }
                });
            }
        }
    }

    async fn handle_action(&mut self, action: UiAction) {
        match action {
            UiAction::MoveDown(n) => self.move_selection(n as isize),
            UiAction::MoveUp(n) => self.move_selection(-(n as isize)),
            UiAction::NextPage => self.move_selection(self.step as isize),
            UiAction::PrevPage => self.move_selection(-(self.step as isize)),
            UiAction::JumpTop => {
                self.page.selected = 0;
                self.page.offset = 0;
            }
            UiAction::JumpBottomOrIndex(opt_idx) => {
                if !self.page.items.is_empty() {
                    let target = match opt_idx {
                        Some(n) => n.min(self.page.items.len() - 1),
                        None => self.page.items.len() - 1,
                    };
                    self.page.selected = target;
                    self.sync_offset();
                }
            }
            UiAction::Back => {
                if let Some(prev) = self.stack.pop() {
                    self.page = prev;
                    self.at_playing_list = false;
                }
            }
            UiAction::MainMenu => {
                self.stack.clear();
                self.at_playing_list = false;
                self.page = Self::main_page();
            }
            UiAction::Forward => self.dispatch_enter().await,
            UiAction::PlayPause => self.handle_space().await,
            UiAction::NextSong(n) => {
                if let Err(e) = self.engine.next(n).await {
                    self.show_toast(e.to_string());
                }
            }
            UiAction::PrevSong(n) => {
                if let Err(e) = self.engine.prev(n).await {
                    self.show_toast(e.to_string());
                }
            }
            UiAction::Shuffle => {
                if let Err(e) = self.engine.shuffle().await {
                    self.show_toast(e.to_string());
                }
            }
            UiAction::VolumeUp => {
                let _ = self.engine.tune_volume(5).await;
            }
            UiAction::VolumeDown => {
                let _ = self.engine.tune_volume(-5).await;
            }
            UiAction::PlayingMode => {
                if let Ok(st) = self.engine.cycle_mode().await {
                    self.status = st;
                    let label = PlayMode::parse(&self.status.mode)
                        .map(PlayMode::label_zh)
                        .unwrap_or("顺序播放");
                    self.show_toast(format!("播放模式: {label}"));
                }
            }
            UiAction::FuzzySearch => {
                self.modal = ModalState::Input {
                    prompt: "模糊搜索：".into(),
                    buffer: String::new(),
                    purpose: InputPurpose::FuzzySearch,
                };
            }
            UiAction::CountDown => {
                self.modal = ModalState::Input {
                    prompt: "定时退出（分钟）：".into(),
                    buffer: String::new(),
                    purpose: InputPurpose::CountdownMinutes,
                };
            }
            UiAction::PresentHistory => {
                self.open_playing_list().await;
            }
            UiAction::MusicInfo => {
                if let Some(ref song) = self.current_song {
                    self.show_toast(format!(
                        "{} — {} 《{}》 [{}]",
                        song.song_name, song.artist, song.album_name, song.quality
                    ));
                } else {
                    self.show_toast("当前没有正在播放的歌曲");
                }
            }
            UiAction::EnterAlbum => {
                let album_info = self
                    .selected_song()
                    .or_else(|| self.current_song.clone())
                    .and_then(|s| {
                        let id = s
                            .album_id
                            .as_u64()
                            .or_else(|| s.album_id.as_str().and_then(|st| st.parse().ok()))?;
                        Some((id, s.album_name))
                    });
                if let Some((album_id, album_name)) = album_info {
                    self.loading = true;
                    let api = self.api.clone();
                    let tx = self.bg_tx.clone();
                    tokio::spawn(async move {
                        let raw = api.album_songs(album_id).await;
                        let songs = api.dig_songs(&raw, false).await;
                        let _ = tx.send(BgMessage::PageLoaded {
                            kind: PageKind::Songs,
                            title: format!("网易云音乐 > 专辑: {album_name}"),
                            items: songs.into_iter().map(|s| MenuItem::Song(Box::new(s))).collect(),
                        });
                    });
                }
            }
            UiAction::AddDj => {
                if let Some(song) = self.selected_song() {
                    let name = song.song_name.clone();
                    self.dj_list.push(song);
                    self.show_toast(format!("已添加到打碟列表: {name}"));
                }
            }
            UiAction::DjList => {
                self.stack.push(self.page.clone());
                self.at_playing_list = false;
                self.page = PageState {
                    kind: PageKind::DjList,
                    title: "网易云音乐 > 打碟列表".into(),
                    items: self.dj_list.iter().cloned().map(|s| MenuItem::Song(Box::new(s))).collect(),
                    selected: 0,
                    offset: 0,
                };
            }
            UiAction::Star => {
                if let Some(song) = self.selected_song() {
                    if !self
                        .storage
                        .db
                        .collections
                        .iter()
                        .any(|c| c.song_id == song.song_id)
                    {
                        let name = song.song_name.clone();
                        self.storage.db.collections.push(song);
                        let _ = self.storage.save();
                        self.show_toast(format!("已本地收藏: {name}"));
                    } else {
                        self.show_toast("已在本地收藏列表中");
                    }
                }
            }
            UiAction::Collection => {
                self.stack.push(self.page.clone());
                self.at_playing_list = false;
                self.page = PageState {
                    kind: PageKind::Collection,
                    title: "网易云音乐 > 本地收藏".into(),
                    items: self
                        .storage
                        .db
                        .collections
                        .iter()
                        .cloned()
                        .map(|s| MenuItem::Song(Box::new(s)))
                        .collect(),
                    selected: 0,
                    offset: 0,
                };
            }
            UiAction::Remove => {
                let idx = self.page.selected;
                if self.page.kind == PageKind::Collection
                    && idx < self.storage.db.collections.len()
                {
                    self.storage.db.collections.remove(idx);
                    let _ = self.storage.save();
                    self.page.items.remove(idx);
                    self.clamp_selection();
                } else if self.page.kind == PageKind::DjList && idx < self.dj_list.len() {
                    self.dj_list.remove(idx);
                    self.page.items.remove(idx);
                    self.clamp_selection();
                }
            }
            UiAction::ItemMoveDown => {
                let idx = self.page.selected;
                if idx + 1 < self.page.items.len() {
                    if self.page.kind == PageKind::Collection {
                        self.storage.db.collections.swap(idx, idx + 1);
                        let _ = self.storage.save();
                        self.page.items.swap(idx, idx + 1);
                        self.page.selected += 1;
                    } else if self.page.kind == PageKind::DjList {
                        self.dj_list.swap(idx, idx + 1);
                        self.page.items.swap(idx, idx + 1);
                        self.page.selected += 1;
                    }
                }
            }
            UiAction::ItemMoveUp => {
                let idx = self.page.selected;
                if idx > 0 && idx < self.page.items.len() {
                    if self.page.kind == PageKind::Collection {
                        self.storage.db.collections.swap(idx, idx - 1);
                        let _ = self.storage.save();
                        self.page.items.swap(idx, idx - 1);
                        self.page.selected -= 1;
                    } else if self.page.kind == PageKind::DjList {
                        self.dj_list.swap(idx, idx - 1);
                        self.page.items.swap(idx, idx - 1);
                        self.page.selected -= 1;
                    }
                }
            }
            UiAction::Like => {
                if let Some(song) = self.current_song.clone().or_else(|| self.selected_song()) {
                    let api = self.api.clone();
                    let tx = self.bg_tx.clone();
                    let is_fm = self.page.kind == PageKind::FmSongs;
                    tokio::spawn(async move {
                        let ok = if is_fm {
                            api.fm_like(song.song_id, true).await
                        } else {
                            api.song_like(song.song_id, true).await
                        };
                        let msg = if ok {
                            format!("已红心: {}", song.song_name)
                        } else {
                            "红心失败（请确认已登录）".into()
                        };
                        let _ = tx.send(BgMessage::Toast(msg));
                    });
                }
            }
            UiAction::Cache => {
                if let Some(song) = self.selected_song().or_else(|| self.current_song.clone()) {
                    let name = song.song_name.clone();
                    self.engine.cache_song(song).await;
                    self.show_toast(format!("开始缓存到本地: {name}"));
                }
            }
            UiAction::TrashFm => {
                if self.page.kind == PageKind::FmSongs
                    && let Some(song) = self.current_song.clone()
                {
                    let api = self.api.clone();
                    let tx = self.bg_tx.clone();
                    tokio::spawn(async move {
                        let _ = api.fm_trash(song.song_id).await;
                        let _ = tx.send(BgMessage::Toast(format!("已移出 FM: {}", song.song_name)));
                    });
                    let _ = self.engine.next(1).await;
                }
            }
            UiAction::NextFm => {
                if self.page.kind == PageKind::FmSongs {
                    self.fetch_more_fm();
                }
            }
            UiAction::Help => {
                self.stack.push(self.page.clone());
                self.page = PageState {
                    kind: PageKind::Help,
                    title: "网易云音乐 > 帮助".into(),
                    items: shortcut_rows()
                        .into_iter()
                        .map(|[k, n, d]| MenuItem::HelpRow {
                            key: k.into(),
                            name: n.into(),
                            desc: d.into(),
                        })
                        .collect(),
                    selected: 0,
                    offset: 0,
                };
            }
            UiAction::Quit => {
                self.quit = true;
            }
            UiAction::QuitClear => {
                self.api.logout().await;
                self.storage.logout();
                let _ = self.storage.save();
                self.quit = true;
            }
        }
    }

    fn selected_song(&self) -> Option<Song> {
        match self.page.items.get(self.page.selected) {
            Some(MenuItem::Song(s)) => Some((**s).clone()),
            _ => None,
        }
    }

    fn move_selection(&mut self, delta: isize) {
        let len = self.page.items.len();
        if len == 0 {
            return;
        }
        let cur = self.page.selected as isize;
        let next = (cur + delta).rem_euclid(len as isize) as usize;
        self.page.selected = next;
        self.menu_starts = now_secs();
        self.sync_offset();
    }

    fn clamp_selection(&mut self) {
        if self.page.items.is_empty() {
            self.page.selected = 0;
            self.page.offset = 0;
        } else if self.page.selected >= self.page.items.len() {
            self.page.selected = self.page.items.len() - 1;
            self.sync_offset();
        }
    }

    fn sync_offset(&mut self) {
        if self.step == 0 {
            return;
        }
        self.page.offset = (self.page.selected / self.step) * self.step;
    }

    async fn open_playing_list(&mut self) {
        let (_, title, songs, idx) = self.engine.queue_songs().await;
        if songs.is_empty() {
            self.show_toast("当前播放列表为空");
            return;
        }
        if !self.at_playing_list {
            self.stack.push(self.page.clone());
            self.at_playing_list = true;
        }
        self.page = PageState {
            kind: PageKind::Songs,
            title: if title.is_empty() {
                "当前播放列表".into()
            } else {
                title
            },
            items: songs.into_iter().map(|s| MenuItem::Song(Box::new(s))).collect(),
            selected: idx,
            offset: 0,
        };
        self.clamp_selection();
        self.sync_offset();
    }

    async fn sync_playing_list_view(&mut self) {
        let (_, title, songs, idx) = self.engine.queue_songs().await;
        if songs.is_empty() {
            return;
        }
        self.page.title = title;
        self.page.items = songs.into_iter().map(|s| MenuItem::Song(Box::new(s))).collect();
        self.page.selected = idx;
        self.menu_starts = now_secs();
        self.clamp_selection();
        self.sync_offset();
    }

    async fn handle_space(&mut self) {
        if self.page.kind == PageKind::FuzzyResult {
            if let Some(MenuItem::FuzzyMatch { origin_index, .. }) =
                self.page.items.get(self.page.selected).cloned()
                && let Some(prev) = self.stack.pop()
            {
                self.page = prev;
                self.page.selected = origin_index;
                self.clamp_selection();
                Box::pin(self.handle_space()).await;
            }
            return;
        }

        let is_playable_page = matches!(
            self.page.kind,
            PageKind::Songs
                | PageKind::FmSongs
                | PageKind::DjPrograms
                | PageKind::Collection
                | PageKind::DjList
        );
        if is_playable_page && !self.page.items.is_empty() {
            let songs: Vec<Song> = self
                .page
                .items
                .iter()
                .filter_map(|i| match i {
                    MenuItem::Song(s) => Some((**s).clone()),
                    _ => None,
                })
                .collect();
            if songs.is_empty() {
                let _ = self.engine.toggle().await;
                return;
            }
            let same_song = self.current_song.as_ref().map(|s| s.song_id)
                == songs.get(self.page.selected).map(|s| s.song_id);
            if same_song && self.at_playing_list {
                let _ = self.engine.toggle().await;
            } else {
                let list_type = if self.page.kind == PageKind::FmSongs {
                    "fmsongs"
                } else {
                    "songs"
                };
                self.engine
                    .new_player_list(list_type, self.page.title.clone(), songs)
                    .await;
                self.at_playing_list = true;
                if let Err(e) = self.engine.play_or_pause(self.page.selected, false).await {
                    self.show_toast(e.to_string());
                }
            }
        } else {
            let _ = self.engine.toggle().await;
        }
    }

    async fn dispatch_enter(&mut self) {
        let Some(item) = self.page.items.get(self.page.selected).cloned() else {
            return;
        };

        match item {
            MenuItem::MainEntry(_) => self.enter_main_channel(self.page.selected).await,
            MenuItem::FuzzyMatch { origin_index, .. } => {
                if let Some(prev) = self.stack.pop() {
                    self.page = prev;
                    self.page.selected = origin_index;
                    self.clamp_selection();
                }
            }
            MenuItem::Toplist(chart) => {
                self.loading = true;
                let api = self.api.clone();
                let tx = self.bg_tx.clone();
                let title = format!("{} > {}", self.page.title, chart.name);
                tokio::spawn(async move {
                    let tracks = api.playlist_songlist(chart.id).await;
                    let songs = api.dig_songs(&tracks, false).await;
                    let _ = tx.send(BgMessage::PageLoaded {
                        kind: PageKind::Songs,
                        title,
                        items: songs.into_iter().map(|s| MenuItem::Song(Box::new(s))).collect(),
                    });
                });
            }
            MenuItem::Artist(artist) => {
                self.stack.push(self.page.clone());
                self.page = PageState {
                    kind: PageKind::ArtistInfo,
                    title: format!("{} > {}", self.page.title, artist.artists_name),
                    items: vec![
                        MenuItem::ArtistAction {
                            label: format!("{}的热门歌曲", artist.artists_name),
                            artist_id: artist.artist_id,
                            is_albums: false,
                        },
                        MenuItem::ArtistAction {
                            label: format!("{}的所有专辑", artist.artists_name),
                            artist_id: artist.artist_id,
                            is_albums: true,
                        },
                    ],
                    selected: 0,
                    offset: 0,
                };
            }
            MenuItem::ArtistAction {
                label,
                artist_id,
                is_albums,
            } => {
                self.loading = true;
                let api = self.api.clone();
                let tx = self.bg_tx.clone();
                let title = format!("{} > {label}", self.page.title);
                tokio::spawn(async move {
                    if is_albums {
                        let raw = api.artist_albums(artist_id, 0, 50).await;
                        let albums = NetEaseApi::dig_albums(&raw);
                        let _ = tx.send(BgMessage::PageLoaded {
                            kind: PageKind::Albums,
                            title,
                            items: albums.into_iter().map(MenuItem::Album).collect(),
                        });
                    } else {
                        let raw = api.artist_hot_songs(artist_id).await;
                        let songs = api.dig_songs(&raw, false).await;
                        let _ = tx.send(BgMessage::PageLoaded {
                            kind: PageKind::Songs,
                            title,
                            items: songs.into_iter().map(|s| MenuItem::Song(Box::new(s))).collect(),
                        });
                    }
                });
            }
            MenuItem::Album(album) => {
                self.loading = true;
                let api = self.api.clone();
                let tx = self.bg_tx.clone();
                let title = format!("{} > {}", self.page.title, album.albums_name);
                tokio::spawn(async move {
                    let raw = api.album_songs(album.album_id).await;
                    let songs = api.dig_songs(&raw, false).await;
                    let _ = tx.send(BgMessage::PageLoaded {
                        kind: PageKind::Songs,
                        title,
                        items: songs.into_iter().map(|s| MenuItem::Song(Box::new(s))).collect(),
                    });
                });
            }
            MenuItem::Playlist(pl) => {
                self.loading = true;
                let api = self.api.clone();
                let tx = self.bg_tx.clone();
                let title = format!("{} > {}", self.page.title, pl.playlist_name);
                tokio::spawn(async move {
                    let tracks = api.playlist_songlist(pl.playlist_id).await;
                    let songs = api.dig_songs(&tracks, false).await;
                    let _ = tx.send(BgMessage::PageLoaded {
                        kind: PageKind::Songs,
                        title,
                        items: songs.into_iter().map(|s| MenuItem::Song(Box::new(s))).collect(),
                    });
                });
            }
            MenuItem::RecommendChoice { title, is_classes } => {
                self.loading = true;
                let api = self.api.clone();
                let tx = self.bg_tx.clone();
                let full_title = format!("{} > {title}", self.page.title);
                tokio::spawn(async move {
                    if is_classes {
                        let classes = api.playlist_classes().await;
                        let items = classes
                            .into_iter()
                            .map(|(cat, _)| MenuItem::PlaylistCategory(cat))
                            .collect();
                        let _ = tx.send(BgMessage::PageLoaded {
                            kind: PageKind::PlaylistClasses,
                            title: full_title,
                            items,
                        });
                    } else {
                        let raw = api.top_playlists("全部", "hot", 0, 50).await;
                        let pls = NetEaseApi::dig_playlists(&raw);
                        let _ = tx.send(BgMessage::PageLoaded {
                            kind: PageKind::TopPlaylists,
                            title: full_title,
                            items: pls.into_iter().map(MenuItem::Playlist).collect(),
                        });
                    }
                });
            }
            MenuItem::PlaylistCategory(cat) => {
                self.loading = true;
                let api = self.api.clone();
                let tx = self.bg_tx.clone();
                let full_title = format!("{} > {cat}", self.page.title);
                tokio::spawn(async move {
                    let classes = api.playlist_classes().await;
                    let subs = classes
                        .into_iter()
                        .find(|(c, _)| c == &cat)
                        .map(|(_, s)| s)
                        .unwrap_or_default();
                    let _ = tx.send(BgMessage::PageLoaded {
                        kind: PageKind::PlaylistClassDetail,
                        title: full_title,
                        items: subs
                            .into_iter()
                            .map(MenuItem::PlaylistSubCategory)
                            .collect(),
                    });
                });
            }
            MenuItem::PlaylistSubCategory(sub) => {
                self.loading = true;
                let api = self.api.clone();
                let tx = self.bg_tx.clone();
                let full_title = format!("{} > {sub}", self.page.title);
                tokio::spawn(async move {
                    let raw = api.top_playlists(&sub, "hot", 0, 50).await;
                    let pls = NetEaseApi::dig_playlists(&raw);
                    let _ = tx.send(BgMessage::PageLoaded {
                        kind: PageKind::TopPlaylists,
                        title: full_title,
                        items: pls.into_iter().map(MenuItem::Playlist).collect(),
                    });
                });
            }
            MenuItem::DjRadio { id, name, .. } => {
                self.loading = true;
                let api = self.api.clone();
                let tx = self.bg_tx.clone();
                let full_title = format!("{} > {name}", self.page.title);
                tokio::spawn(async move {
                    let progs = api.all_dj_programs(id).await;
                    let songs = api.dig_songs(&progs, true).await;
                    let _ = tx.send(BgMessage::PageLoaded {
                        kind: PageKind::DjPrograms,
                        title: full_title,
                        items: songs.into_iter().map(|s| MenuItem::Song(Box::new(s))).collect(),
                    });
                });
            }
            MenuItem::Song(song) => {
                // Enter on a song shows its comments (matching Python menu.py:1167)
                self.loading = true;
                let api = self.api.clone();
                let tx = self.bg_tx.clone();
                let title = format!("网易云音乐 > 评论: {}", song.song_name);
                tokio::spawn(async move {
                    let res = api.song_comments(song.song_id, 0, 100).await;
                    let mut items = Vec::new();
                    if let Some(hot) = res.get("hotComments").and_then(Value::as_array) {
                        for c in hot {
                            items.push(MenuItem::Comment(format_comment(c, true)));
                        }
                    }
                    if let Some(normal) = res.get("comments").and_then(Value::as_array) {
                        for c in normal {
                            items.push(MenuItem::Comment(format_comment(c, false)));
                        }
                    }
                    let _ = tx.send(BgMessage::PageLoaded {
                        kind: PageKind::Comments,
                        title,
                        items,
                    });
                });
            }
            MenuItem::SearchCategory { label, kind } => {
                self.modal = ModalState::Input {
                    prompt: format!("搜索{label}："),
                    buffer: String::new(),
                    purpose: InputPurpose::RemoteSearch(kind, format!("{label}搜索列表")),
                };
            }
            MenuItem::Comment(_) | MenuItem::HelpRow { .. } => {}
        }
    }

    async fn enter_main_channel(&mut self, idx: usize) {
        let api = self.api.clone();
        let tx = self.bg_tx.clone();

        match idx {
            0 => {
                self.loading = true;
                tokio::spawn(async move {
                    let charts = api.toplists().await;
                    let _ = tx.send(BgMessage::PageLoaded {
                        kind: PageKind::Toplists,
                        title: "网易云音乐 > 排行榜".into(),
                        items: charts.into_iter().map(MenuItem::Toplist).collect(),
                    });
                });
            }
            1 => {
                self.loading = true;
                tokio::spawn(async move {
                    let raw = api.top_artists(0, 100).await;
                    let artists = NetEaseApi::dig_artists(&raw);
                    let _ = tx.send(BgMessage::PageLoaded {
                        kind: PageKind::Artists,
                        title: "网易云音乐 > 艺术家".into(),
                        items: artists.into_iter().map(MenuItem::Artist).collect(),
                    });
                });
            }
            2 => {
                self.loading = true;
                tokio::spawn(async move {
                    let raw = api.new_albums(0, 50).await;
                    let albums = NetEaseApi::dig_albums(&raw);
                    let _ = tx.send(BgMessage::PageLoaded {
                        kind: PageKind::Albums,
                        title: "网易云音乐 > 新碟上架".into(),
                        items: albums.into_iter().map(MenuItem::Album).collect(),
                    });
                });
            }
            3 => {
                self.stack.push(self.page.clone());
                self.page = PageState {
                    kind: PageKind::RecommendLists,
                    title: "网易云音乐 > 精选歌单".into(),
                    items: vec![
                        MenuItem::RecommendChoice {
                            title: "全站置顶",
                            is_classes: false,
                        },
                        MenuItem::RecommendChoice {
                            title: "分类精选",
                            is_classes: true,
                        },
                    ],
                    selected: 0,
                    offset: 0,
                };
            }
            4 => {
                let Some(uid) = self.storage.db.user.uid_u64() else {
                    self.start_qr_login();
                    return;
                };
                let nick = self.storage.db.user.nickname.clone();
                self.loading = true;
                tokio::spawn(async move {
                    let raw = api.user_playlist(uid, 0, 50).await;
                    let pls = NetEaseApi::dig_playlists(&raw);
                    let _ = tx.send(BgMessage::PageLoaded {
                        kind: PageKind::TopPlaylists,
                        title: format!("网易云音乐 > {nick} 的歌单"),
                        items: pls.into_iter().map(MenuItem::Playlist).collect(),
                    });
                });
            }
            5 => {
                if !self.storage.db.user.is_logged_in() {
                    self.start_qr_login();
                    return;
                }
                let nick = self.storage.db.user.nickname.clone();
                self.loading = true;
                tokio::spawn(async move {
                    let raw = api.user_cloud(0, 100).await;
                    let songs = api.dig_cloud_songs(&raw).await;
                    let _ = tx.send(BgMessage::PageLoaded {
                        kind: PageKind::Songs,
                        title: format!("网易云音乐 > {nick} 的云盘"),
                        items: songs.into_iter().map(|s| MenuItem::Song(Box::new(s))).collect(),
                    });
                });
            }
            6 => {
                self.loading = true;
                tokio::spawn(async move {
                    let raw = api.dj_radios(0, 50).await;
                    let items = raw.iter().filter_map(parse_dj_radio_item).collect();
                    let _ = tx.send(BgMessage::PageLoaded {
                        kind: PageKind::DjRadios,
                        title: "网易云音乐 > 主播电台".into(),
                        items,
                    });
                });
            }
            7 => {
                if !self.storage.db.user.is_logged_in() {
                    self.start_qr_login();
                    return;
                }
                self.loading = true;
                tokio::spawn(async move {
                    let raw = api.recommend_playlist(0, 30).await;
                    let songs = api.dig_songs(&raw, false).await;
                    let _ = tx.send(BgMessage::PageLoaded {
                        kind: PageKind::Songs,
                        title: "网易云音乐 > 每日推荐歌曲".into(),
                        items: songs.into_iter().map(|s| MenuItem::Song(Box::new(s))).collect(),
                    });
                });
            }
            8 => {
                if !self.storage.db.user.is_logged_in() {
                    self.start_qr_login();
                    return;
                }
                self.loading = true;
                tokio::spawn(async move {
                    let raw = api.recommend_resource().await;
                    let pls = NetEaseApi::dig_playlists(&raw);
                    let _ = tx.send(BgMessage::PageLoaded {
                        kind: PageKind::TopPlaylists,
                        title: "网易云音乐 > 每日推荐歌单".into(),
                        items: pls.into_iter().map(MenuItem::Playlist).collect(),
                    });
                });
            }
            9 => {
                if !self.storage.db.user.is_logged_in() {
                    self.start_qr_login();
                    return;
                }
                self.loading = true;
                tokio::spawn(async move {
                    let raw = api.personal_fm().await;
                    let songs = api.dig_songs(&raw, false).await;
                    let _ = tx.send(BgMessage::PageLoaded {
                        kind: PageKind::FmSongs,
                        title: "网易云音乐 > 私人FM".into(),
                        items: songs.into_iter().map(|s| MenuItem::Song(Box::new(s))).collect(),
                    });
                });
            }
            10 => {
                self.stack.push(self.page.clone());
                self.page = PageState {
                    kind: PageKind::SearchMenu,
                    title: "网易云音乐 > 搜索".into(),
                    items: vec![
                        MenuItem::SearchCategory {
                            label: "精选歌单",
                            kind: SearchKind::Playlists,
                        },
                        MenuItem::SearchCategory {
                            label: "歌曲",
                            kind: SearchKind::Songs,
                        },
                        MenuItem::SearchCategory {
                            label: "艺术家",
                            kind: SearchKind::Artists,
                        },
                        MenuItem::SearchCategory {
                            label: "专辑",
                            kind: SearchKind::Albums,
                        },
                        MenuItem::SearchCategory {
                            label: "主播电台",
                            kind: SearchKind::DjRadios,
                        },
                    ],
                    selected: 0,
                    offset: 0,
                };
            }
            11 => {
                self.stack.push(self.page.clone());
                self.page = PageState {
                    kind: PageKind::Help,
                    title: "网易云音乐 > 帮助".into(),
                    items: shortcut_rows()
                        .into_iter()
                        .map(|[k, n, d]| MenuItem::HelpRow {
                            key: k.into(),
                            name: n.into(),
                            desc: d.into(),
                        })
                        .collect(),
                    selected: 0,
                    offset: 0,
                };
            }
            _ => {}
        }
    }

    fn fetch_more_fm(&mut self) {
        let api = self.api.clone();
        let tx = self.bg_tx.clone();
        tokio::spawn(async move {
            let raw = api.personal_fm().await;
            let songs = api.dig_songs(&raw, false).await;
            let _ = tx.send(BgMessage::FmAppended(songs));
        });
    }

    fn start_qr_login(&mut self) {
        self.loading = true;
        let api = self.api.clone();
        let tx = self.bg_tx.clone();
        tokio::spawn(async move {
            let Some(unikey) = api.login_qr_key().await else {
                let _ = tx.send(BgMessage::Toast("获取登录二维码失败，请检查网络/代理".into()));
                return;
            };
            let url = NetEaseApi::login_qr_url(&unikey);
            match render_qr_ascii(&url) {
                Ok(qr_ascii) => {
                    let _ = tx.send(BgMessage::QrReady { unikey, qr_ascii });
                }
                Err(e) => {
                    let _ = tx.send(BgMessage::Toast(format!("二维码生成失败: {e}")));
                }
            }
        });
    }

    fn spawn_qr_poller(&self, unikey: String) {
        let api = self.api.clone();
        let tx = self.bg_tx.clone();
        tokio::spawn(async move {
            let deadline = Instant::now() + Duration::from_secs(300);
            while Instant::now() < deadline {
                let resp = api.login_qr_check(&unikey).await;
                let code = resp.get("code").and_then(Value::as_i64).unwrap_or(-1);
                match code {
                    803 => {
                        let info = api.get_account_info().await;
                        let uid = info
                            .get("account")
                            .and_then(|a| a.get("id"))
                            .and_then(Value::as_u64)
                            .unwrap_or(0);
                        let nick = info
                            .get("profile")
                            .and_then(|p| p.get("nickname"))
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_owned();
                        let _ = tx.send(BgMessage::QrStatus {
                            code,
                            text: format!("登录成功: {nick}"),
                            logged_in_user: Some((uid, nick)),
                        });
                        return;
                    }
                    800 => {
                        let _ = tx.send(BgMessage::QrStatus {
                            code,
                            text: "二维码已过期".into(),
                            logged_in_user: None,
                        });
                        return;
                    }
                    802 => {
                        let _ = tx.send(BgMessage::QrStatus {
                            code,
                            text: "已扫码，请在手机上点击确认".into(),
                            logged_in_user: None,
                        });
                    }
                    801 => {
                        let _ = tx.send(BgMessage::QrStatus {
                            code,
                            text: "等待扫码...".into(),
                            logged_in_user: None,
                        });
                    }
                    _ => {}
                }
                tokio::time::sleep(Duration::from_secs(2)).await;
            }
        });
    }
}

fn now_secs() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

fn format_comment(c: &Value, is_hot: bool) -> String {
    let likes = c.get("likedCount").and_then(Value::as_u64).unwrap_or(0);
    let nick = c
        .get("user")
        .and_then(|u| u.get("nickname"))
        .and_then(Value::as_str)
        .unwrap_or("?");
    let content = c.get("content").and_then(Value::as_str).unwrap_or("");
    if is_hot {
        format!("(热评 {likes}♥) {nick}: {content}")
    } else {
        format!("({likes}♥) {nick}: {content}")
    }
}

fn parse_dj_radio_item(v: &Value) -> Option<MenuItem> {
    let id = v.get("id")?.as_u64()?;
    let name = v.get("name")?.as_str()?.to_owned();
    let dj_name = v
        .get("dj")
        .and_then(|d| d.get("nickname"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned();
    Some(MenuItem::DjRadio { id, name, dj_name })
}

pub fn menu_item_display(item: &MenuItem) -> String {
    match item {
        MenuItem::MainEntry(s) => (*s).to_owned(),
        MenuItem::Toplist(c) => c.name.clone(),
        MenuItem::Artist(a) => {
            if a.alias.is_empty() {
                a.artists_name.clone()
            } else {
                format!("{} ({})", a.artists_name, a.alias)
            }
        }
        MenuItem::ArtistAction { label, .. } => label.clone(),
        MenuItem::Album(a) => format!("{}   -   {}", a.albums_name, a.artists_name),
        MenuItem::Playlist(p) => {
            if p.creator_name.is_empty() {
                p.playlist_name.clone()
            } else {
                format!("{}   -   {}", p.playlist_name, p.creator_name)
            }
        }
        MenuItem::RecommendChoice { title, .. } => (*title).to_owned(),
        MenuItem::PlaylistCategory(s) | MenuItem::PlaylistSubCategory(s) => s.clone(),
        MenuItem::Song(s) => format!("{}   -   {}  < {} >", s.song_name, s.artist, s.album_name),
        MenuItem::DjRadio { name, dj_name, .. } => {
            if dj_name.is_empty() {
                name.clone()
            } else {
                format!("{name}   -   {dj_name}")
            }
        }
        MenuItem::SearchCategory { label, .. } => (*label).to_owned(),
        MenuItem::Comment(s) => s.replace('\n', " "),
        MenuItem::HelpRow { key, name, desc } => format!("{key:<14} {name:<18} {desc}"),
        MenuItem::FuzzyMatch { display, .. } => display.clone(),
    }
}

fn menu_item_search_text(item: &MenuItem) -> String {
    menu_item_display(item)
}
