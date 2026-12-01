use musicbox_core::Config;
use ratatui::style::{Color, Modifier, Style};

/// Minimalist color theme faithfully matching the classic Python MusicBox TUI palette:
/// - Transparent terminal background (`Color::Reset`) so it blends naturally with any terminal theme
/// - Pair 1 (Green): Progress bar, breadcrumb title, loading indicator
/// - Pair 2 (Cyan): Selected menu item (`-> i. ...`), without heavy reversed background blocks
/// - Pair 3 (Red): Play/pause status + quality badge, active lyric line
/// - Pair 4 (Yellow): Playing song title, artist, and album
/// - Normal / Dim: Unselected menu items & upcoming lyric line
#[derive(Debug, Clone)]
pub struct Theme {
    pub progress: Style,
    pub breadcrumb: Style,
    pub item_normal: Style,
    pub item_selected: Style,
    pub play_badge: Style,
    pub play_title: Style,
    pub lyric_now: Style,
    pub lyric_next: Style,
    pub hint: Style,
}

impl Theme {
    pub fn from_config(config: &Config) -> Self {
        let _ = config;
        // Classic ANSI terminal colors inherit the terminal's own calibrated theme
        // (matching Python curses `use_default_colors()` transparent appearance).
        Self {
            progress: Style::default().fg(Color::Green),
            breadcrumb: Style::default().fg(Color::Green),
            item_normal: Style::default().fg(Color::Reset),
            item_selected: Style::default().fg(Color::Cyan),
            play_badge: Style::default().fg(Color::Red),
            play_title: Style::default().fg(Color::Yellow),
            lyric_now: Style::default().fg(Color::Red),
            lyric_next: Style::default().fg(Color::Reset).add_modifier(Modifier::DIM),
            hint: Style::default().fg(Color::Reset).add_modifier(Modifier::DIM),
        }
    }
}
