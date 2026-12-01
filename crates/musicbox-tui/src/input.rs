use std::collections::BTreeMap;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UiAction {
    MoveDown(usize),
    MoveUp(usize),
    Back,
    Forward,
    PrevPage,
    NextPage,
    FuzzySearch,
    PrevSong(usize),
    NextSong(usize),
    JumpTop,
    JumpBottomOrIndex(Option<usize>),
    PlayPause,
    Shuffle,
    VolumeUp,
    VolumeDown,
    MainMenu,
    PresentHistory,
    MusicInfo,
    PlayingMode,
    EnterAlbum,
    AddDj,
    DjList,
    Star,
    Collection,
    Remove,
    ItemMoveDown,
    ItemMoveUp,
    Like,
    Cache,
    TrashFm,
    NextFm,
    Quit,
    QuitClear,
    Help,
    CountDown,
}

/// Finite-state key parser supporting Vim numeric prefixes (`23j`, `3]`, `12G`) and custom keymaps.
#[derive(Debug, Clone)]
pub struct InputParser {
    keymap: BTreeMap<String, String>,
    num_buf: String,
}

impl InputParser {
    pub fn new(keymap: BTreeMap<String, String>) -> Self {
        Self {
            keymap,
            num_buf: String::new(),
        }
    }

    pub fn pending_prefix(&self) -> &str {
        &self.num_buf
    }

    pub fn clear_prefix(&mut self) {
        self.num_buf.clear();
    }

    fn take_count(&mut self) -> Option<usize> {
        if self.num_buf.is_empty() {
            return None;
        }
        let n = self.num_buf.parse::<usize>().ok();
        self.num_buf.clear();
        n
    }

    fn matches_key(&self, action: &str, ch: char) -> bool {
        self.keymap
            .get(action)
            .and_then(|s| s.chars().next())
            == Some(ch)
    }

    pub fn feed(&mut self, key: KeyEvent) -> Option<UiAction> {
        if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('c') {
            self.num_buf.clear();
            return Some(UiAction::Quit);
        }

        match key.code {
            KeyCode::Esc => {
                self.num_buf.clear();
                Some(UiAction::Back)
            }
            KeyCode::Enter => {
                let n = self.take_count();
                if let Some(idx) = n {
                    Some(UiAction::JumpBottomOrIndex(Some(idx)))
                } else {
                    Some(UiAction::Forward)
                }
            }
            KeyCode::Down => {
                let n = self.take_count().unwrap_or(1).max(1);
                Some(UiAction::MoveDown(n))
            }
            KeyCode::Up => {
                let n = self.take_count().unwrap_or(1).max(1);
                Some(UiAction::MoveUp(n))
            }
            KeyCode::Left => {
                self.num_buf.clear();
                Some(UiAction::Back)
            }
            KeyCode::Right => {
                self.num_buf.clear();
                Some(UiAction::Forward)
            }
            KeyCode::PageDown => {
                self.num_buf.clear();
                Some(UiAction::NextPage)
            }
            KeyCode::PageUp => {
                self.num_buf.clear();
                Some(UiAction::PrevPage)
            }
            KeyCode::Char(c) if c.is_ascii_digit() => {
                if self.num_buf.len() < 6 {
                    self.num_buf.push(c);
                }
                None
            }
            KeyCode::Char(c) => {
                let count = self.take_count();
                let n = count.unwrap_or(1).max(1);
                if self.matches_key("down", c) {
                    Some(UiAction::MoveDown(n))
                } else if self.matches_key("up", c) {
                    Some(UiAction::MoveUp(n))
                } else if self.matches_key("back", c) {
                    Some(UiAction::Back)
                } else if self.matches_key("forward", c) {
                    Some(UiAction::Forward)
                } else if self.matches_key("prevPage", c) {
                    Some(UiAction::PrevPage)
                } else if self.matches_key("nextPage", c) {
                    Some(UiAction::NextPage)
                } else if self.matches_key("search", c) {
                    Some(UiAction::FuzzySearch)
                } else if self.matches_key("prevSong", c) {
                    Some(UiAction::PrevSong(n))
                } else if self.matches_key("nextSong", c) {
                    Some(UiAction::NextSong(n))
                } else if self.matches_key("top", c) {
                    Some(UiAction::JumpTop)
                } else if self.matches_key("bottom", c) || self.matches_key("jumpIndex", c) {
                    Some(UiAction::JumpBottomOrIndex(count))
                } else if self.matches_key("playPause", c) {
                    Some(UiAction::PlayPause)
                } else if self.matches_key("shuffle", c) {
                    Some(UiAction::Shuffle)
                } else if self.matches_key("volume+", c) || c == '=' || c == '+' {
                    Some(UiAction::VolumeUp)
                } else if self.matches_key("volume-", c) {
                    Some(UiAction::VolumeDown)
                } else if self.matches_key("menu", c) {
                    Some(UiAction::MainMenu)
                } else if self.matches_key("presentHistory", c) {
                    Some(UiAction::PresentHistory)
                } else if self.matches_key("musicInfo", c) {
                    Some(UiAction::MusicInfo)
                } else if self.matches_key("playingMode", c) {
                    Some(UiAction::PlayingMode)
                } else if self.matches_key("enterAlbum", c) {
                    Some(UiAction::EnterAlbum)
                } else if self.matches_key("add", c) {
                    Some(UiAction::AddDj)
                } else if self.matches_key("djList", c) {
                    Some(UiAction::DjList)
                } else if self.matches_key("star", c) {
                    Some(UiAction::Star)
                } else if self.matches_key("collection", c) {
                    Some(UiAction::Collection)
                } else if self.matches_key("remove", c) {
                    Some(UiAction::Remove)
                } else if self.matches_key("moveDown", c) {
                    Some(UiAction::ItemMoveDown)
                } else if self.matches_key("moveUp", c) {
                    Some(UiAction::ItemMoveUp)
                } else if self.matches_key("like", c) {
                    Some(UiAction::Like)
                } else if self.matches_key("cache", c) {
                    Some(UiAction::Cache)
                } else if self.matches_key("trashFM", c) {
                    Some(UiAction::TrashFm)
                } else if self.matches_key("nextFM", c) {
                    Some(UiAction::NextFm)
                } else if self.matches_key("quit", c) {
                    Some(UiAction::Quit)
                } else if self.matches_key("quitClear", c) {
                    Some(UiAction::QuitClear)
                } else if self.matches_key("help", c) {
                    Some(UiAction::Help)
                } else if self.matches_key("countDown", c) {
                    Some(UiAction::CountDown)
                } else {
                    None
                }
            }
            _ => None,
        }
    }
}

pub fn shortcut_rows() -> Vec<[&'static str; 3]> {
    vec![
        ["j / ↓", "Down", "下移（支持 <num>j）"],
        ["k / ↑", "Up", "上移（支持 <num>k）"],
        ["h / ←", "Back", "后退"],
        ["l / → / Enter", "Forward", "前进 / 进入"],
        ["u / PgUp", "Prev Page", "上一页"],
        ["d / PgDn", "Next Page", "下一页"],
        ["f", "Search", "当前列表模糊搜索"],
        ["[ / ]", "Prev / Next", "上一曲 / 下一曲（支持 <num>[ / ]）"],
        ["g / G", "Top / Bottom", "首项 / 尾项（支持 <num>G 跳转）"],
        ["Space", "Play / Pause", "播放 / 暂停"],
        ["?", "Shuffle", "手气不错"],
        ["= / -", "Volume +/-", "音量增减"],
        ["m", "Menu", "返回主菜单"],
        ["p", "Playing List", "当前 / 历史播放列表"],
        ["i", "Music Info", "当前音乐信息"],
        ["P", "Play Mode", "切换播放模式"],
        ["A", "Enter Album", "进入当前歌曲专辑"],
        ["a / z", "DJ Add / List", "添加到打碟 / 查看打碟列表"],
        ["s / c", "Star / Collection", "本地收藏 / 收藏列表"],
        ["r / J / K", "Edit List", "删除 / 下移 / 上移条目"],
        ["C", "Cache", "缓存歌曲到本地"],
        [",", "Like", "红心喜爱"],
        [". / /", "FM Trash / Next", "FM 垃圾桶 / 下一首 FM"],
        ["t", "Countdown", "定时退出（分钟）"],
        ["y", "Help", "帮助"],
        ["q / w", "Quit / Clear", "退出 / 退出并登出"],
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use musicbox_core::Config;
    use std::path::PathBuf;

    #[test]
    fn test_vim_numeric_prefix() {
        let cfg = Config::default_in_memory(PathBuf::from("config.json"));
        let mut parser = InputParser::new(cfg.keymap());
        assert_eq!(
            parser.feed(KeyEvent::new(KeyCode::Char('2'), KeyModifiers::NONE)),
            None
        );
        assert_eq!(
            parser.feed(KeyEvent::new(KeyCode::Char('3'), KeyModifiers::NONE)),
            None
        );
        assert_eq!(parser.pending_prefix(), "23");
        assert_eq!(
            parser.feed(KeyEvent::new(KeyCode::Char('j'), KeyModifiers::NONE)),
            Some(UiAction::MoveDown(23))
        );
        assert_eq!(parser.pending_prefix(), "");
    }
}
