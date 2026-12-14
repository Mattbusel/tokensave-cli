//! Ratatui rendering and Crossterm terminal lifecycle for `tokensave monitor`.

use std::io::{self, IsTerminal, Stdout, Write};
use std::sync::Once;

use crossterm::cursor::{Hide, Show};
use crossterm::event;
use crossterm::execute;
use crossterm::terminal::{self, EnterAlternateScreen, LeaveAlternateScreen};
use ratatui::backend::CrosstermBackend;
use ratatui::layout::{Alignment, Constraint, Layout, Rect};
use ratatui::style::{Color, Style};
use ratatui::text::Line;
use ratatui::widgets::{Block, Borders, Paragraph};
use ratatui::{Frame, Terminal};

use super::constants::{
    ALREADY_RUNNING_MSG, COMPACT_HINT_MIN_WIDTH, COMPACT_KEYBINDINGS_HINT, FOOTER_HEIGHT,
    FULL_HINT_MIN_WIDTH, KEYBINDINGS_HINT, MIN_LOG_LINES, MIN_STANDARD_HEIGHT, MONITOR_TITLE,
    NON_TTY_ERROR_MSG, POLL_INTERVAL, RECENCY_SECOND_ANSI_INDEX, SAVED_TOKENS_SUFFIX,
    TINY_KEYBINDINGS_HINT,
};
use super::cost::{cost_panel_lines, refresh_cost_cache, truncate_to_chars, CostCache};
use super::input::classify_event;
use super::ring::{acquire_monitor_lock, ensure_mmap_at, global_tokensave_dir, MmapReader};
use super::state::{LogRow, MonitorAction, MonitorState, RecencyRank};

static PANIC_HOOK_ONCE: Once = Once::new();

/// Install a process-once panic hook wrapper that restores terminal raw mode and
/// leaves the alternate screen before delegating to the previous panic hook.
fn ensure_panic_restore_hook() {
    PANIC_HOOK_ONCE.call_once(|| {
        let previous = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            let mut stdout = io::stdout();
            let _ = execute!(stdout, Show, LeaveAlternateScreen);
            let _ = stdout.flush();
            let _ = terminal::disable_raw_mode();
            previous(info);
        }));
    });
}

/// RAII terminal session managing Crossterm raw mode and the alternate screen.
struct TerminalSession {
    terminal: Terminal<CrosstermBackend<Stdout>>,
    restored: bool,
}

impl TerminalSession {
    fn enter() -> io::Result<Self> {
        ensure_panic_restore_hook();
        terminal::enable_raw_mode()?;
        let mut stdout = io::stdout();
        if let Err(err) = execute!(stdout, EnterAlternateScreen, Hide) {
            let _ = terminal::disable_raw_mode();
            return Err(err);
        }
        let backend = CrosstermBackend::new(stdout);
        match Terminal::new(backend) {
            Ok(terminal) => Ok(Self {
                terminal,
                restored: false,
            }),
            Err(err) => {
                let mut cleanup_out = io::stdout();
                let _ = execute!(cleanup_out, Show, LeaveAlternateScreen);
                let _ = terminal::disable_raw_mode();
                Err(err)
            }
        }
    }

    fn restore(&mut self) -> io::Result<()> {
        if self.restored {
            return Ok(());
        }
        self.restored = true;
        let screen_res = execute!(self.terminal.backend_mut(), Show, LeaveAlternateScreen);
        let flush_res = self.terminal.backend_mut().flush();
        let raw_res = terminal::disable_raw_mode();
        screen_res.and(flush_res).and(raw_res)
    }
}

impl Drop for TerminalSession {
    fn drop(&mut self) {
        let _ = self.restore();
    }
}

/// Run the interactive Ratatui `tokensave monitor` loop until `Ctrl+C`, `q`,
/// or a cooperative cancellation signal arrives.
pub(super) fn run_interactive() -> io::Result<()> {
    if !io::stdin().is_terminal() || !io::stdout().is_terminal() {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            NON_TTY_ERROR_MSG,
        ));
    }

    let dir = global_tokensave_dir()
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "cannot resolve home directory"))?;
    std::fs::create_dir_all(&dir)?;

    let Some(_instance_lock) = acquire_monitor_lock(&dir)? else {
        eprintln!("{ALREADY_RUNNING_MSG}");
        return Ok(());
    };

    ensure_mmap_at(&dir)?;

    let mut reader = MmapReader::open_at(&dir)?;
    let (initial_entries, mut last_idx) = reader.collect_initial_entries();
    let mut state = MonitorState::new();
    state.ingest_initial(&initial_entries);

    let mut session = TerminalSession::enter()?;
    let loop_result = run_event_loop(
        &mut session.terminal,
        &mut reader,
        &mut state,
        &mut last_idx,
    );
    let restore_result = session.restore();

    loop_result.and(restore_result)
}

fn run_event_loop(
    terminal: &mut Terminal<CrosstermBackend<Stdout>>,
    reader: &mut MmapReader,
    state: &mut MonitorState,
    last_idx: &mut u64,
) -> io::Result<()> {
    let mut cost_cache = CostCache::new();
    let mut dirty = true;

    loop {
        if crate::cancel::is_requested() {
            break;
        }

        if reader.refresh().is_ok() {
            let new_entries = reader.collect_new_entries(last_idx);
            if state.ingest_live(&new_entries) {
                dirty = true;
            }
        }

        if cost_cache.is_stale() {
            refresh_cost_cache(&mut cost_cache);
            dirty = true;
        }

        if dirty {
            terminal.draw(|frame| render_frame(frame, state, &cost_cache))?;
            dirty = false;
        }

        if crate::cancel::is_requested() {
            break;
        }

        if event::poll(POLL_INTERVAL)? {
            // Drain all immediately queued events before the next render pass so
            // rapid scroll bursts or terminal resizes coalesce into a single draw.
            loop {
                let ev = event::read()?;
                let action = classify_event(&ev);
                if action == MonitorAction::Quit {
                    return Ok(());
                }
                if state.apply_action(action) {
                    dirty = true;
                }
                if !event::poll(std::time::Duration::ZERO)? {
                    break;
                }
            }
        }
    }

    Ok(())
}

/// Render one deterministic `tokensave monitor` frame into any Ratatui backend.
///
/// Exposed for widget tests using [`ratatui::backend::TestBackend`] as well as
/// the live Crossterm loop.
pub fn render_frame(frame: &mut Frame<'_>, state: &mut MonitorState, cost_cache: &CostCache) {
    let area = frame.area();
    if area.width == 0 || area.height == 0 {
        state.set_viewport_lines(MIN_LOG_LINES);
        return;
    }

    let total_height = area.height as usize;
    if total_height < MIN_STANDARD_HEIGHT {
        render_compact_small_terminal(frame, area, state, cost_cache);
        return;
    }

    let cost_lines = select_fitting_cost_lines(cost_cache, total_height);
    if let Some(lines) = cost_lines {
        let cost_height = (lines.len() + 1) as u16;
        let chunks = Layout::vertical([
            Constraint::Length(cost_height),
            Constraint::Min(MIN_LOG_LINES as u16),
            Constraint::Length(FOOTER_HEIGHT),
        ])
        .split(area);
        render_cost_panel(frame, chunks[0], &lines);
        render_log_panel(frame, chunks[1], state);
        render_footer_panel(frame, chunks[2], cost_cache);
    } else {
        let chunks = Layout::vertical([
            Constraint::Min(MIN_LOG_LINES as u16),
            Constraint::Length(FOOTER_HEIGHT),
        ])
        .split(area);
        render_log_panel(frame, chunks[0], state);
        render_footer_panel(frame, chunks[1], cost_cache);
    }
}

/// Choose how many cost-panel lines fit above at least 1 log row and the 4-row
/// footer. On tight vertical terminals (e.g. 7-9 rows with multi-agent coverage),
/// collapse to the primary spend/saved summary line before hiding the panel.
fn select_fitting_cost_lines(cost_cache: &CostCache, total_height: usize) -> Option<Vec<String>> {
    if !cost_cache.has_activity() {
        return None;
    }
    let full = cost_panel_lines(cost_cache);
    let min_reserved = MIN_LOG_LINES + (FOOTER_HEIGHT as usize);
    if total_height >= full.len() + 1 + min_reserved {
        return Some(full);
    }
    if let Some(primary) = full.into_iter().next() {
        if total_height >= 2 + min_reserved {
            return Some(vec![primary]);
        }
    }
    None
}

fn render_cost_panel(frame: &mut Frame<'_>, area: Rect, lines: &[String]) {
    let width = area.width as usize;
    let cyan = Style::default().fg(Color::Cyan);
    let mut text_lines = Vec::with_capacity(lines.len());
    for line in lines {
        text_lines.push(Line::styled(truncate_to_chars(line, width), cyan));
    }
    let block = Block::default().borders(Borders::BOTTOM);
    let paragraph = Paragraph::new(text_lines).block(block);
    frame.render_widget(paragraph, area);
}

fn render_log_panel(frame: &mut Frame<'_>, area: Rect, state: &mut MonitorState) {
    let viewport_lines = (area.height as usize).max(MIN_LOG_LINES);
    state.set_viewport_lines(viewport_lines);
    let visible = state.visible_rows();
    let blank_lines = viewport_lines.saturating_sub(visible.len());
    let width = area.width as usize;

    let mut lines = Vec::with_capacity(viewport_lines);
    for _ in 0..blank_lines {
        lines.push(Line::default());
    }
    for row in &visible {
        lines.push(format_log_line(row, width));
    }

    frame.render_widget(Paragraph::new(lines), area);
}

fn format_log_line(row: &LogRow, width: usize) -> Line<'static> {
    let truncated = truncate_to_chars(&row.text, width);
    let style = style_for_recency(row.recency);
    Line::styled(truncated, style)
}

fn style_for_recency(recency: RecencyRank) -> Style {
    match recency {
        RecencyRank::Latest => Style::default().fg(Color::Green),
        RecencyRank::Second => Style::default().fg(Color::Indexed(RECENCY_SECOND_ANSI_INDEX)),
        RecencyRank::Third => Style::default().fg(Color::Yellow),
        RecencyRank::None => Style::default(),
    }
}

fn render_footer_panel(frame: &mut Frame<'_>, area: Rect, cost_cache: &CostCache) {
    let width = area.width as usize;
    let total_str = crate::display::format_number(cost_cache.tokens_saved);
    let full_summary = format!("{MONITOR_TITLE}  {total_str} {SAVED_TOKENS_SUFFIX}");
    let summary = if full_summary.chars().count() <= width {
        full_summary
    } else {
        truncate_to_chars(&format!("{total_str} {SAVED_TOKENS_SUFFIX}"), width)
    };

    let hint_source = if width >= FULL_HINT_MIN_WIDTH {
        KEYBINDINGS_HINT
    } else if width >= COMPACT_HINT_MIN_WIDTH {
        COMPACT_KEYBINDINGS_HINT
    } else {
        TINY_KEYBINDINGS_HINT
    };
    let hint = truncate_to_chars(hint_source, width);

    let block = Block::default().borders(Borders::TOP | Borders::BOTTOM);
    let paragraph = Paragraph::new(vec![Line::from(summary), Line::from(hint)])
        .alignment(Alignment::Right)
        .block(block);
    frame.render_widget(paragraph, area);
}

/// Fallback layout for terminals shorter than 5 rows (`1..=4` lines high).
fn render_compact_small_terminal(
    frame: &mut Frame<'_>,
    area: Rect,
    state: &mut MonitorState,
    cost_cache: &CostCache,
) {
    let width = area.width as usize;
    if area.height == 1 {
        state.set_viewport_lines(1);
        let visible = state.visible_rows();
        let line = visible
            .last()
            .map_or_else(Line::default, |row| format_log_line(row, width));
        frame.render_widget(Paragraph::new(vec![line]), area);
        return;
    }

    let chunks = Layout::vertical([Constraint::Min(1), Constraint::Length(1)]).split(area);
    render_log_panel(frame, chunks[0], state);

    let total_str = crate::display::format_number(cost_cache.tokens_saved);
    let compact_footer = truncate_to_chars(
        &format!("{total_str} saved | {TINY_KEYBINDINGS_HINT}"),
        width,
    );
    let footer = Paragraph::new(vec![Line::from(compact_footer)]).alignment(Alignment::Right);
    frame.render_widget(footer, chunks[1]);
}
