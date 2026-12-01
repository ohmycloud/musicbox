use std::time::{SystemTime, UNIX_EPOCH};

use musicbox_core::PlayMode;
use musicbox_player::PlaybackState;
use ratatui::Frame;
use ratatui::layout::{Alignment, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Clear, Paragraph, Wrap};
use unicode_width::UnicodeWidthStr;

use crate::app::{App, MenuItem, ModalState, PageKind, menu_item_display};
use crate::scroll::{marquee_slice, pad_to_width, truncate_width};

struct LayoutMetrics {
    width: usize,
    height: usize,
    startcol: usize,
    indented_startcol: usize,
    endcol: usize,
    content_width: usize,
}

impl LayoutMetrics {
    fn compute(area: Rect, left_ratio: u64, right_ratio: u64) -> Self {
        let width = area.width as usize;
        let height = area.height as usize;

        let startcol = if left_ratio == 0 {
            3
        } else {
            // Keep comfortable left margin (~14-18%) while maximizing table room
            (width as f64 / left_ratio as f64).min(24.0) as usize
        };
        let startcol = startcol.max(3);
        let indented_startcol = startcol.saturating_sub(3);

        let endcol = if right_ratio == 0 {
            width
        } else {
            let right_pad = (width as f64 / right_ratio as f64).min(24.0) as usize;
            width.saturating_sub(right_pad).max(startcol + 20).min(width)
        };
        let content_width = endcol.saturating_sub(startcol).max(20);

        Self {
            width,
            height,
            startcol,
            indented_startcol,
            endcol,
            content_width,
        }
    }
}

fn draw_line(frame: &mut Frame, row: usize, col: usize, spans: Vec<Span<'_>>, max_w: usize) {
    let area = frame.area();
    if row >= area.height as usize || col >= area.width as usize || max_w == 0 {
        return;
    }
    let avail_w = (area.width as usize).saturating_sub(col).min(max_w);
    if avail_w == 0 {
        return;
    }
    let rect = Rect {
        x: area.x + col as u16,
        y: area.y + row as u16,
        width: avail_w as u16,
        height: 1,
    };
    frame.render_widget(Paragraph::new(Line::from(spans)), rect);
}

pub fn render(frame: &mut Frame, app: &App) {
    let area = frame.area();
    let m = LayoutMetrics::compute(
        area,
        app.config.left_margin_ratio(),
        app.config.right_margin_ratio(),
    );

    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0);

    // Row 1: Playing badge + title
    render_playinfo(frame, app, &m, now);

    // Rows 3-5: Progress bar (━ / ─ style with volume) & alternating dual-line lyrics
    if app.status.state == PlaybackState::Playing && app.current_song.is_some() {
        render_progress_and_lyrics(frame, app, &m);
    }

    match &app.modal {
        ModalState::QrLogin {
            qr_ascii, status, ..
        } => {
            render_qr_view(frame, app, &m, qr_ascii, status);
        }
        ModalState::Input { prompt, buffer, .. } => {
            render_menu(frame, app, &m, now);
            render_input_prompt(frame, app, &m, prompt, buffer);
        }
        ModalState::None => {
            render_menu(frame, app, &m, now);
        }
    }

    render_footer(frame, app, &m);
}

fn render_playinfo(frame: &mut Frame, app: &App, m: &LayoutMetrics, now: f64) {
    let Some(ref song) = app.current_song else {
        return;
    };
    let elapsed = (now - app.playinfo_starts).max(0.0);
    let prefix = match app.status.state {
        PlaybackState::Playing => "♫ ",
        PlaybackState::Paused => "_ _ z Z Z ",
        PlaybackState::Stopped => "_ _ z Z Z ",
    };

    let quality = if !song.audio_quality.is_empty() && ((elapsed as u64) % 6) >= 3 {
        song.audio_quality.as_str()
    } else {
        song.quality.as_str()
    };

    let badge = if quality.is_empty() {
        prefix.to_owned()
    } else {
        format!("{prefix}{quality}")
    };
    let badge_w = badge.width();
    draw_line(
        frame,
        1,
        m.indented_startcol,
        vec![Span::styled(badge, app.theme.play_badge)],
        m.width.saturating_sub(m.indented_startcol),
    );

    let song_start = (m.indented_startcol + badge_w + 2).min(m.endcol.saturating_sub(4));
    let avail_w = m.endcol.saturating_sub(song_start);
    if avail_w == 0 {
        return;
    }

    let song_info = if !song.artist.is_empty() || !song.album_name.is_empty() {
        format!(
            "{}  -  {}  < {} >",
            song.song_name, song.artist, song.album_name
        )
    } else {
        song.song_name.clone()
    };
    let display = if song_info.width() <= avail_w {
        song_info
    } else {
        marquee_slice(&song_info, avail_w, elapsed)
    };
    draw_line(
        frame,
        1,
        song_start,
        vec![Span::styled(display, app.theme.play_title)],
        avail_w,
    );
}

/// Progress bar matching screenshot #2:
/// `顺序播放  [━━━━━━━━━━──────────────────────────────────────────] 00:06 / 00:39  音量 60%`
fn render_progress_and_lyrics(frame: &mut Frame, app: &App, m: &LayoutMetrics) {
    let bar_col = m.indented_startcol;
    let total_row_w = m.endcol.saturating_sub(bar_col);
    let mode_label = PlayMode::parse(&app.status.mode)
        .map(PlayMode::label_zh)
        .unwrap_or("顺序播放");

    let total = app.status.length.max(1);
    let pos_secs = app.status.position.clamp(0.0, total as f64);
    let pos_u = pos_secs as u64;

    let left_prefix = format!("{mode_label}  [");
    let right_suffix = format!(
        "] {:02}:{:02} / {:02}:{:02}  音量 {}%",
        pos_u / 60,
        pos_u % 60,
        total / 60,
        total % 60,
        app.status.volume
    );

    let bar_width = total_row_w
        .saturating_sub(left_prefix.width() + right_suffix.width())
        .max(10);
    let ratio = (pos_secs / total as f64).clamp(0.0, 1.0);
    let filled = ((ratio * bar_width as f64).round() as usize).min(bar_width);
    let empty = bar_width.saturating_sub(filled);

    let filled_str = "━".repeat(filled);
    let empty_str = "─".repeat(empty);

    draw_line(
        frame,
        3,
        bar_col,
        vec![
            Span::styled(left_prefix, app.theme.progress),
            Span::styled(
                filled_str,
                app.theme.progress.add_modifier(Modifier::BOLD),
            ),
            Span::styled(empty_str, app.theme.progress),
            Span::styled(right_suffix, app.theme.progress),
        ],
        total_row_w,
    );

    // Rows 4 & 5: Alternating dual-line lyrics (active line red, next line dimmed & indented)
    let lyric_col_top = m.indented_startcol;
    let lyric_col_bot = m.startcol;
    let max_lyric_w = m.endcol.saturating_sub(lyric_col_top);

    match app.synced_lyrics.at_time_indexed(pos_secs) {
        None => {
            draw_line(
                frame,
                4,
                lyric_col_top,
                vec![Span::styled("暂无歌词 ~>_<~", app.theme.lyric_now)],
                max_lyric_w,
            );
        }
        Some((idx, cur, next)) => {
            let cur_trunc = truncate_width(cur, max_lyric_w);
            let next_trunc = truncate_width(next, m.endcol.saturating_sub(lyric_col_bot));
            if idx % 2 == 0 {
                draw_line(
                    frame,
                    4,
                    lyric_col_top,
                    vec![Span::styled(cur_trunc, app.theme.lyric_now)],
                    max_lyric_w,
                );
                draw_line(
                    frame,
                    5,
                    lyric_col_bot,
                    vec![Span::styled(next_trunc, app.theme.lyric_next)],
                    m.endcol.saturating_sub(lyric_col_bot),
                );
            } else {
                draw_line(
                    frame,
                    4,
                    lyric_col_top,
                    vec![Span::styled(next_trunc, app.theme.lyric_next)],
                    max_lyric_w,
                );
                draw_line(
                    frame,
                    5,
                    lyric_col_bot,
                    vec![Span::styled(cur_trunc, app.theme.lyric_now)],
                    m.endcol.saturating_sub(lyric_col_bot),
                );
            }
        }
    }
}

fn is_song_table_page(kind: PageKind) -> bool {
    matches!(
        kind,
        PageKind::Songs
            | PageKind::FmSongs
            | PageKind::DjPrograms
            | PageKind::Collection
            | PageKind::DjList
    )
}

fn is_two_col_page(kind: PageKind) -> Option<(&'static str, &'static str)> {
    match kind {
        PageKind::Albums => Some(("专辑", "歌手")),
        PageKind::Playlists | PageKind::TopPlaylists => Some(("歌单", "创建者")),
        PageKind::DjRadios => Some(("电台", "主播")),
        _ => None,
    }
}

fn effective_step(app: &App, m: &LayoutMetrics) -> usize {
    let max_visible_rows = m.height.saturating_sub(13).max(1);
    if app.config.page_length() == 0 {
        max_visible_rows
    } else {
        app.step.min(max_visible_rows)
    }
}

fn render_menu(frame: &mut Frame, app: &App, m: &LayoutMetrics, now: f64) {
    // Row 7: Breadcrumb title or loading prompt
    let heading = if app.loading {
        "享受高品质音乐，loading...".to_owned()
    } else {
        truncate_width(&app.page.title, m.content_width)
    };
    draw_line(
        frame,
        7,
        m.startcol,
        vec![Span::styled(heading, app.theme.breadcrumb)],
        m.content_width,
    );

    if app.page.items.is_empty() {
        if !app.loading {
            draw_line(
                frame,
                9,
                m.startcol,
                vec![Span::styled("这里什么都没有 -，-", app.theme.item_normal)],
                m.content_width,
            );
        }
        return;
    }

    let step = effective_step(app, m);
    let offset = (app.page.selected / step) * step;
    let end = (offset + step).min(app.page.items.len());
    let menu_elapsed = (now - app.menu_starts).max(0.0);

    // Fixed right-aligned index width for current page (e.g. "29. " -> 4 cols)
    let max_idx_digits = end.saturating_sub(1).to_string().len().max(2);
    let num_col_w = max_idx_digits + 2; // digits + ". "

    if is_song_table_page(app.page.kind) {
        render_song_table(frame, app, m, offset, end, num_col_w, menu_elapsed);
        return;
    }

    if let Some((col1_hdr, col2_hdr)) = is_two_col_page(app.page.kind) {
        render_two_col_table(
            frame,
            app,
            m,
            offset,
            end,
            num_col_w,
            col1_hdr,
            col2_hdr,
            menu_elapsed,
        );
        return;
    }

    // Standard single-column menu (Main, Toplists, Artists, Search, Comments, Help, etc.)
    for (pos, idx) in (offset..end).enumerate() {
        let row = 9 + pos;
        if row + 2 >= m.height {
            break;
        }
        let item = &app.page.items[idx];
        let body = menu_item_display(item);
        let is_selected = idx == app.page.selected;
        let num_str = format!("{idx:>max_idx_digits$}. ");

        if is_selected {
            let body_max_w = m.content_width.saturating_sub(num_col_w).max(8);
            let rendered_body = if body.width() > body_max_w {
                marquee_slice(&body, body_max_w, menu_elapsed)
            } else {
                body
            };
            draw_line(
                frame,
                row,
                m.indented_startcol,
                vec![Span::styled(
                    format!("-> {num_str}{rendered_body}"),
                    app.theme.item_selected,
                )],
                m.width.saturating_sub(m.indented_startcol),
            );
        } else {
            let body_max_w = m.content_width.saturating_sub(num_col_w).max(8);
            let body_trunc = truncate_width(&body, body_max_w);
            draw_line(
                frame,
                row,
                m.startcol,
                vec![Span::styled(
                    format!("{num_str}{body_trunc}"),
                    app.theme.item_normal,
                )],
                m.content_width,
            );
        }
    }

    // Comment detail panel below the list
    if app.page.kind == PageKind::Comments
        && let Some(MenuItem::Comment(full_text)) = app.page.items.get(app.page.selected)
    {
        let detail_row = 9 + (end - offset) + 1;
        if detail_row + 2 < m.height {
            let rect = Rect {
                x: m.indented_startcol as u16,
                y: detail_row as u16,
                width: m
                    .content_width
                    .min(m.width.saturating_sub(m.indented_startcol)) as u16,
                height: m.height.saturating_sub(detail_row + 2) as u16,
            };
            let detail = Paragraph::new(format!("-> {}. {}", app.page.selected, full_text))
                .style(app.theme.item_selected)
                .wrap(Wrap { trim: false });
            frame.render_widget(detail, rect);
        }
    }
}

/// Three-column aligned song table matching screenshot #2:
/// Column headers (`歌曲`, `歌手`, `专辑`) on row 8, aligned items on rows 9..9+step.
fn render_song_table(
    frame: &mut Frame,
    app: &App,
    m: &LayoutMetrics,
    offset: usize,
    end: usize,
    num_col_w: usize,
    menu_elapsed: f64,
) {
    let digits = num_col_w.saturating_sub(2);
    let cols_w = m.content_width.saturating_sub(num_col_w).max(24);
    let gap = 2usize;
    let usable = cols_w.saturating_sub(gap * 2);

    let title_w = (usable * 46 / 100).max(12);
    let artist_w = (usable * 24 / 100).max(8);
    let album_w = usable.saturating_sub(title_w + artist_w).max(8);

    // Row 8: Column headers (aligned directly above title, artist, and album columns)
    let hdr_pad = " ".repeat(num_col_w);
    let hdr_title = pad_to_width("歌曲", title_w);
    let hdr_artist = pad_to_width("歌手", artist_w);
    let hdr_album = truncate_width("专辑", album_w);
    draw_line(
        frame,
        8,
        m.startcol,
        vec![Span::styled(
            format!("{hdr_pad}{hdr_title}  {hdr_artist}  {hdr_album}"),
            app.theme.hint,
        )],
        m.content_width,
    );

    let playing_id = app.current_song.as_ref().map(|s| s.song_id);

    for (pos, idx) in (offset..end).enumerate() {
        let row = 9 + pos;
        if row + 2 >= m.height {
            break;
        }
        let Some(MenuItem::Song(song)) = app.page.items.get(idx) else {
            continue;
        };
        let is_selected = idx == app.page.selected;
        let is_playing = playing_id == Some(song.song_id);
        let num_str = format!("{idx:>digits$}. ");

        let raw_title = if is_playing {
            format!("● {}", song.song_name)
        } else {
            song.song_name.clone()
        };

        let title_cell = if is_selected && raw_title.width() > title_w {
            pad_to_width(&marquee_slice(&raw_title, title_w, menu_elapsed), title_w)
        } else {
            pad_to_width(&raw_title, title_w)
        };
        let artist_cell = pad_to_width(&song.artist, artist_w);
        let album_cell = truncate_width(&song.album_name, album_w);

        if is_selected {
            draw_line(
                frame,
                row,
                m.indented_startcol,
                vec![Span::styled(
                    format!("-> {num_str}{title_cell}  {artist_cell}  {album_cell}"),
                    app.theme.item_selected,
                )],
                m.content_width + 3,
            );
        } else {
            let title_style = if is_playing {
                app.theme.item_selected
            } else {
                app.theme.item_normal
            };
            draw_line(
                frame,
                row,
                m.startcol,
                vec![
                    Span::styled(num_str, app.theme.item_normal),
                    Span::styled(title_cell, title_style),
                    Span::raw("  "),
                    Span::styled(artist_cell, app.theme.item_normal),
                    Span::raw("  "),
                    Span::styled(album_cell, app.theme.hint),
                ],
                m.content_width,
            );
        }
    }
}

/// Two-column aligned table for Playlists, Albums, and DJ Radios.
#[allow(clippy::too_many_arguments)]
fn render_two_col_table(
    frame: &mut Frame,
    app: &App,
    m: &LayoutMetrics,
    offset: usize,
    end: usize,
    num_col_w: usize,
    col1_hdr: &str,
    col2_hdr: &str,
    menu_elapsed: f64,
) {
    let digits = num_col_w.saturating_sub(2);
    let cols_w = m.content_width.saturating_sub(num_col_w).max(20);
    let gap = 2usize;
    let usable = cols_w.saturating_sub(gap);
    let col1_w = (usable * 68 / 100).max(12);
    let col2_w = usable.saturating_sub(col1_w).max(8);

    let hdr_pad = " ".repeat(num_col_w);
    draw_line(
        frame,
        8,
        m.startcol,
        vec![Span::styled(
            format!(
                "{hdr_pad}{}  {}",
                pad_to_width(col1_hdr, col1_w),
                truncate_width(col2_hdr, col2_w)
            ),
            app.theme.hint,
        )],
        m.content_width,
    );

    for (pos, idx) in (offset..end).enumerate() {
        let row = 9 + pos;
        if row + 2 >= m.height {
            break;
        }
        let (c1, c2) = match app.page.items.get(idx) {
            Some(MenuItem::Playlist(p)) => (p.playlist_name.as_str(), p.creator_name.as_str()),
            Some(MenuItem::Album(a)) => (a.albums_name.as_str(), a.artists_name.as_str()),
            Some(MenuItem::DjRadio { name, dj_name, .. }) => (name.as_str(), dj_name.as_str()),
            _ => continue,
        };
        let is_selected = idx == app.page.selected;
        let num_str = format!("{idx:>digits$}. ");
        let c1_cell = if is_selected && c1.width() > col1_w {
            pad_to_width(&marquee_slice(c1, col1_w, menu_elapsed), col1_w)
        } else {
            pad_to_width(c1, col1_w)
        };
        let c2_cell = truncate_width(c2, col2_w);

        if is_selected {
            draw_line(
                frame,
                row,
                m.indented_startcol,
                vec![Span::styled(
                    format!("-> {num_str}{c1_cell}  {c2_cell}"),
                    app.theme.item_selected,
                )],
                m.content_width + 3,
            );
        } else {
            draw_line(
                frame,
                row,
                m.startcol,
                vec![
                    Span::styled(num_str, app.theme.item_normal),
                    Span::styled(c1_cell, app.theme.item_normal),
                    Span::raw("  "),
                    Span::styled(c2_cell, app.theme.hint),
                ],
                m.content_width,
            );
        }
    }
}

fn render_input_prompt(
    frame: &mut Frame,
    app: &App,
    m: &LayoutMetrics,
    prompt: &str,
    buffer: &str,
) {
    let row = (9 + effective_step(app, m) + 2).min(m.height.saturating_sub(3));
    let rect = Rect {
        x: m.startcol as u16,
        y: row as u16,
        width: m.content_width as u16,
        height: 2.min(m.height.saturating_sub(row) as u16),
    };
    frame.render_widget(Clear, rect);
    let lines = vec![
        Line::from(vec![
            Span::styled(prompt, app.theme.breadcrumb),
            Span::styled(format!("{buffer}█"), app.theme.item_selected),
        ]),
        Line::from(Span::styled("Enter 确认  |  Esc 取消", app.theme.hint)),
    ];
    frame.render_widget(Paragraph::new(lines), rect);
}

fn render_qr_view(
    frame: &mut Frame,
    app: &App,
    m: &LayoutMetrics,
    qr_ascii: &str,
    status: &str,
) {
    draw_line(
        frame,
        4,
        m.startcol,
        vec![Span::styled(
            "请使用网易云音乐 App 扫描二维码登录（按 [Q] 取消，[Enter] 刷新）",
            app.theme.breadcrumb,
        )],
        m.width.saturating_sub(m.startcol),
    );

    let mut row = 6usize;
    for line in qr_ascii.lines() {
        if row + 3 >= m.height {
            break;
        }
        draw_line(
            frame,
            row,
            m.startcol,
            vec![Span::styled(line, Style::default())],
            m.width.saturating_sub(m.startcol),
        );
        row += 1;
    }

    let status_row = (row + 1).min(m.height.saturating_sub(2));
    let rect = Rect {
        x: m.startcol as u16,
        y: status_row as u16,
        width: m.width.saturating_sub(m.startcol) as u16,
        height: 1,
    };
    frame.render_widget(
        Paragraph::new(Span::styled(status, app.theme.item_selected)).alignment(Alignment::Left),
        rect,
    );
}

/// Subtle bottom status line matching screenshot #2:
/// Left: toast / playback status + `y 帮助 · h 返回 · q 退出`
/// Right: `30/100 · 3/10 页`
fn render_footer(frame: &mut Frame, app: &App, m: &LayoutMetrics) {
    if m.height < 4 {
        return;
    }
    let footer_row = m.height - 2;

    // Optional status/toast row directly above footer
    let mut upper_spans = Vec::new();
    if let Some(msg) = app.active_toast() {
        upper_spans.push(Span::styled(format!("{msg}   "), app.theme.play_title));
    } else if app.status.state == PlaybackState::Playing {
        upper_spans.push(Span::styled("正在播放", app.theme.hint));
    } else if app.status.state == PlaybackState::Paused {
        upper_spans.push(Span::styled("已暂停", app.theme.hint));
    }
    if !app.parser.pending_prefix().is_empty() {
        upper_spans.push(Span::styled(
            format!("  :{}", app.parser.pending_prefix()),
            app.theme.play_badge,
        ));
    }
    if let Some(secs) = app.countdown_remaining_secs() {
        upper_spans.push(Span::styled(
            format!("  定时退出 {:02}:{:02}", secs / 60, secs % 60),
            app.theme.play_badge,
        ));
    }
    if !upper_spans.is_empty() && footer_row > 0 {
        draw_line(
            frame,
            footer_row - 1,
            m.indented_startcol,
            upper_spans,
            m.endcol.saturating_sub(m.indented_startcol),
        );
    }

    // Bottom navigation hints (left) + pagination info (right)
    let left_text = "y 帮助  ·  h 返回  ·  q 退出";
    let right_text = if !app.page.items.is_empty() {
        let step = effective_step(app, m);
        let cur_page = app.page.selected / step + 1;
        let total_pages = app.page.items.len().div_ceil(step);
        format!(
            "{}/{}  ·  {}/{} 页",
            app.page.selected + 1,
            app.page.items.len(),
            cur_page,
            total_pages
        )
    } else {
        String::new()
    };

    let row_col = m.indented_startcol;
    let total_w = m.endcol.saturating_sub(row_col);
    let left_w = left_text.width();
    let right_w = right_text.width();

    if total_w > left_w + right_w + 2 {
        let spacer = " ".repeat(total_w - left_w - right_w);
        draw_line(
            frame,
            footer_row,
            row_col,
            vec![
                Span::styled(left_text, app.theme.hint),
                Span::raw(spacer),
                Span::styled(right_text, app.theme.hint),
            ],
            total_w,
        );
    } else {
        draw_line(
            frame,
            footer_row,
            row_col,
            vec![Span::styled(left_text, app.theme.hint)],
            total_w,
        );
    }
}
