pub mod app;
pub mod input;
pub mod scroll;
pub mod theme;
pub mod views;

use std::io;

use crossterm::event::{DisableMouseCapture, EnableMouseCapture};
use crossterm::execute;
use crossterm::terminal::{
    EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode,
};
use musicbox_core::AppPaths;
use ratatui::Terminal;
use ratatui::backend::CrosstermBackend;

use crate::app::App;

/// Launches the interactive Ratatui terminal application and guarantees terminal cleanup on exit.
pub async fn run_tui(paths: AppPaths) -> anyhow::Result<()> {
    let mut app = App::new(paths).await?;
    let mouse = app.config.mouse_movement();

    // Route panics (including caught panics from third-party decoders) to tracing logs
    // instead of stderr so raw panic text never corrupts the alternate-screen TUI.
    let prev_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(|info| {
        tracing::error!("panic intercepted while TUI active: {info}");
    }));

    enable_raw_mode()?;
    let mut stdout = io::stdout();
    execute!(stdout, EnterAlternateScreen)?;
    if mouse {
        execute!(stdout, EnableMouseCapture)?;
    }

    let backend = CrosstermBackend::new(stdout);
    let mut terminal = Terminal::new(backend)?;
    terminal.clear()?;

    let res = app.run_loop(&mut terminal).await;

    let _ = disable_raw_mode();
    if mouse {
        let _ = execute!(terminal.backend_mut(), DisableMouseCapture);
    }
    let _ = execute!(terminal.backend_mut(), LeaveAlternateScreen);
    let _ = terminal.show_cursor();
    std::panic::set_hook(prev_hook);

    res
}
