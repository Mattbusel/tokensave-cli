use std::path::Path;
use tempfile::TempDir;
use tokensave::accounting::CoverageState;
use tokensave::monitor::{cost_panel_lines, CostCache};

/// Helper: write an entry to a specific mmap dir.
fn write(dir: &Path, project: &Path, prefix: &str, tool: &str, delta: u64, before: u64) {
    tokensave::monitor::write_entry_to(dir, project, prefix, tool, delta, before);
}

/// Helper: open reader at a specific mmap dir.
fn reader(dir: &Path) -> tokensave::monitor::MmapReader {
    tokensave::monitor::MmapReader::open_at(dir).unwrap()
}

#[test]
fn test_write_and_read_entry() {
    let dir = TempDir::new().unwrap();
    let project = TempDir::new().unwrap();

    write(
        dir.path(),
        project.path(),
        "tokensave",
        "tokensave_context",
        63_102,
        290_000,
    );

    let r = reader(dir.path());
    assert_eq!(r.write_idx(), 1);

    let entry = r.entry(0).unwrap();
    assert_eq!(entry.prefix, "tokensave");
    assert_eq!(entry.tool_name, "tokensave_context");
    assert_eq!(entry.delta, 63_102);
    assert_eq!(entry.before, 290_000);
    assert!(entry.timestamp > 0);
    assert!(!entry.project.is_empty());
}

#[test]
fn test_ring_buffer_wraps() {
    let dir = TempDir::new().unwrap();
    let project = TempDir::new().unwrap();

    for i in 0..260u64 {
        write(
            dir.path(),
            project.path(),
            "tokensave",
            "tokensave_search",
            i + 1,
            i * 10,
        );
    }

    let r = reader(dir.path());
    assert_eq!(r.write_idx(), 260);

    // Slot 0 should now have entry 256 (index 256, delta=257)
    let entry = r.entry(0).unwrap();
    assert_eq!(entry.delta, 257);

    // Slot 3 should have entry 259 (index 259, delta=260)
    let entry = r.entry(3).unwrap();
    assert_eq!(entry.delta, 260);
}

#[test]
fn test_write_entry_accumulates() {
    let dir = TempDir::new().unwrap();
    let project = TempDir::new().unwrap();

    write(
        dir.path(),
        project.path(),
        "tokensave",
        "tokensave_context",
        100,
        500,
    );
    write(
        dir.path(),
        project.path(),
        "tokensave",
        "tokensave_search",
        50,
        200,
    );

    let r = reader(dir.path());
    assert_eq!(r.write_idx(), 2);

    let e0 = r.entry(0).unwrap();
    let e1 = r.entry(1).unwrap();
    assert_eq!(e0.delta + e1.delta, 150);
}

#[test]
fn test_entry_label_format() {
    let dir = TempDir::new().unwrap();
    let project = TempDir::new().unwrap();

    write(
        dir.path(),
        project.path(),
        "tokensave",
        "tokensave_context",
        42,
        100,
    );

    let r = reader(dir.path());
    let entry = r.entry(0).unwrap();
    let label = entry.label();
    assert!(label.starts_with("tokensave - "), "got: {label}");
    assert!(label.ends_with(" - tokensave_context"), "got: {label}");
}

#[test]
fn test_tool_name_truncation() {
    let dir = TempDir::new().unwrap();
    let project = TempDir::new().unwrap();

    let long_name = "a".repeat(100);
    write(dir.path(), project.path(), "tokensave", &long_name, 42, 100);

    let r = reader(dir.path());
    let entry = r.entry(0).unwrap();
    // Should be truncated to 31 chars (32 bytes with null)
    assert_eq!(entry.tool_name.len(), 31);
}

#[test]
fn test_multiple_projects() {
    let dir = TempDir::new().unwrap();
    let project_a = TempDir::with_prefix("alpha").unwrap();
    let project_b = TempDir::with_prefix("bravo").unwrap();

    write(
        dir.path(),
        project_a.path(),
        "tokensave",
        "tokensave_context",
        100,
        500,
    );
    write(
        dir.path(),
        project_b.path(),
        "tokensave",
        "tokensave_search",
        200,
        600,
    );

    let r = reader(dir.path());
    assert_eq!(r.write_idx(), 2);

    let e0 = r.entry(0).unwrap();
    let e1 = r.entry(1).unwrap();
    assert_ne!(e0.project, e1.project);
}

#[test]
fn test_different_prefixes() {
    let dir = TempDir::new().unwrap();
    let project = TempDir::new().unwrap();

    write(
        dir.path(),
        project.path(),
        "tokensave",
        "tokensave_context",
        100,
        500,
    );
    write(
        dir.path(),
        project.path(),
        "othertool",
        "do_stuff",
        200,
        600,
    );

    let r = reader(dir.path());
    let e0 = r.entry(0).unwrap();
    let e1 = r.entry(1).unwrap();
    assert_eq!(e0.prefix, "tokensave");
    assert_eq!(e1.prefix, "othertool");
}

// ── cost_panel_lines tests ────────────────────────────────────────────

fn base_cache() -> CostCache {
    CostCache {
        today_cost: 0.0,
        week_cost: 0.0,
        tokens_saved: 0,
        efficiency_pct: 0.0,
        top_model: String::new(),
        top_model_cost: 0.0,
        today_credits: None,
        week_credits: None,
        week_droid_tokens: 0,
        droid_state: CoverageState::Absent,
        today_aiu: None,
        week_aiu: None,
        copilot_state: CoverageState::Absent,
        today_augment_cost: 0.0,
        week_augment_cost: 0.0,
        augment_state: CoverageState::Absent,
        last_refresh: std::time::Instant::now(),
    }
}

/// Copilot AIU activity appends a compact segment to the coverage line, and
/// nano-AIU is rendered as whole AIU (900_000_000_000 nano = 900 AIU).
#[test]
fn copilot_aiu_appends_segment_to_coverage_line() {
    let cache = CostCache {
        today_aiu: Some(900_000_000_000),
        week_aiu: Some(1_500_000_000_000),
        copilot_state: CoverageState::Complete,
        ..base_cache()
    };
    let lines = cost_panel_lines(&cache);
    assert_eq!(lines.len(), 3);
    let line2 = &lines[1];
    assert!(line2.contains("Copilot: 900 AIU today"), "got: {line2}");
    assert!(line2.contains("1.5k 7d"), "got: {line2}");
    assert!(
        !line2.contains('$'),
        "coverage line must not contain USD: {line2}"
    );
}

/// With Droid absent but Copilot active, the segment still appends after the
/// Claude-local base text.
#[test]
fn copilot_segment_appends_when_droid_absent() {
    let cache = CostCache {
        today_aiu: Some(0),
        week_aiu: Some(900_000_000_000),
        copilot_state: CoverageState::Partial,
        droid_state: CoverageState::Absent,
        ..base_cache()
    };
    let line2 = &cost_panel_lines(&cache)[1];
    assert!(
        line2.starts_with("  Coverage: Claude local; Droid absent"),
        "got: {line2}"
    );
    assert!(
        line2.contains("Copilot: 0 AIU today | 900 7d (partial source, checkpoint timestamp)"),
        "got: {line2}"
    );
}

/// A missing Copilot source does not alter a Droid coverage line.
#[test]
fn copilot_absence_leaves_droid_coverage_line_unchanged() {
    let cache = CostCache {
        today_credits: Some(100),
        week_credits: Some(500),
        week_aiu: None,
        droid_state: CoverageState::Complete,
        ..base_cache()
    };
    let droid_line = &cost_panel_lines(&cache)[1];
    assert!(droid_line.starts_with("  Droid:"), "{droid_line}");
    assert!(!droid_line.contains("Copilot"), "{droid_line}");
}

#[test]
fn droid_monitor_preserves_existing_cost_labels() {
    let cache = CostCache {
        today_cost: 1.0,
        droid_state: CoverageState::Complete,
        ..base_cache()
    };
    let lines = cost_panel_lines(&cache);

    assert!(
        lines[0].starts_with("  USD spent: "),
        "Droid-present cost label changed: {}",
        lines[0]
    );
    assert!(
        lines[2].contains("Top priced model:"),
        "Droid-present model label changed: {}",
        lines[2]
    );
}

#[test]
fn copilot_partial_without_weekly_usage_keeps_panel_and_discloses_coverage() {
    let cache = CostCache {
        copilot_state: CoverageState::Partial,
        ..base_cache()
    };

    assert!(cache.has_activity(), "partial source coverage is activity");
    let line2 = &cost_panel_lines(&cache)[1];
    assert!(
        line2.contains("Copilot partial; no usage in range"),
        "got: {line2}"
    );
}

#[test]
fn copilot_complete_without_weekly_usage_keeps_panel_and_discloses_coverage() {
    let cache = CostCache {
        copilot_state: CoverageState::Complete,
        ..base_cache()
    };

    assert!(cache.has_activity(), "complete source coverage is activity");
    let line2 = &cost_panel_lines(&cache)[1];
    assert!(
        line2.contains("Copilot complete; no usage in range"),
        "got: {line2}"
    );
}

#[test]
fn absent_copilot_source_does_not_render_stale_cached_aiu() {
    let cache = CostCache {
        week_aiu: Some(900_000_000_000),
        copilot_state: CoverageState::Absent,
        ..base_cache()
    };

    assert!(
        !cache.has_activity(),
        "stale Copilot usage must not show panel"
    );
    let lines = cost_panel_lines(&cache);
    assert_eq!(
        lines.len(),
        2,
        "stale Copilot data must not add a panel line"
    );
    assert!(lines.iter().all(|line| !line.contains("Copilot")));
}

/// Droid credits and raw tokens render as lowercase compact notation (2.9k, 24.6k).
#[test]
fn droid_credits_and_tokens_formatted_compact_lowercase() {
    let cache = CostCache {
        today_credits: Some(2_900),
        week_credits: Some(2_900),
        week_droid_tokens: 24_600,
        droid_state: CoverageState::Complete,
        ..base_cache()
    };
    let lines = cost_panel_lines(&cache);
    let droid_line = &lines[1];
    assert!(
        droid_line.contains("2.9k"),
        "expected 2.9k in droid line, got: {droid_line}"
    );
    assert!(
        droid_line.contains("24.6k"),
        "expected 24.6k in droid line, got: {droid_line}"
    );
}

/// Droid line must never contain a dollar sign.
#[test]
fn droid_line_contains_no_dollar_sign() {
    let cache = CostCache {
        today_credits: Some(100),
        week_credits: Some(500),
        week_droid_tokens: 10_000,
        droid_state: CoverageState::Complete,
        ..base_cache()
    };
    let lines = cost_panel_lines(&cache);
    let droid_line = &lines[1];
    assert!(
        !droid_line.contains('$'),
        "droid line must not contain '$': {droid_line}"
    );
}

/// Panel has_activity returns true when only credits are present (no USD).
#[test]
fn has_activity_true_for_droid_only_credits() {
    let cache = CostCache {
        today_credits: None,
        week_credits: Some(500),
        week_droid_tokens: 0,
        droid_state: CoverageState::Complete,
        ..base_cache()
    };
    assert!(
        cache.has_activity(),
        "expected has_activity=true when week_credits > 0"
    );
}

/// Panel has_activity returns true when only raw droid tokens are present.
#[test]
fn has_activity_true_for_droid_only_tokens() {
    let cache = CostCache {
        week_droid_tokens: 1000,
        droid_state: CoverageState::Partial,
        ..base_cache()
    };
    assert!(
        cache.has_activity(),
        "expected has_activity=true when week_droid_tokens > 0"
    );
}

/// Panel has_activity returns false when everything is zero.
#[test]
fn has_activity_false_when_all_zero() {
    let cache = base_cache();
    assert!(
        !cache.has_activity(),
        "expected has_activity=false for empty cache"
    );
}

/// Partial coverage renders 'credits n/a' when week_credits is None.
#[test]
fn droid_partial_coverage_renders_credits_na() {
    let cache = CostCache {
        week_droid_tokens: 5_000,
        droid_state: CoverageState::Partial,
        ..base_cache() // week_credits: None
    };
    let lines = cost_panel_lines(&cache);
    let droid_line = &lines[1];
    assert!(
        droid_line.contains("credits n/a"),
        "partial line should contain 'credits n/a': {droid_line}"
    );
    assert!(
        droid_line.contains("partial"),
        "partial line should contain 'partial': {droid_line}"
    );
    assert!(
        !droid_line.contains('$'),
        "partial droid line must not contain '$': {droid_line}"
    );
}

/// Regression: global Partial state + valid window credits renders credits (not n/a)
/// and includes "partial source" in the parenthetical.
#[test]
fn partial_global_with_valid_window_credits_renders_credits_and_partial_source() {
    let cache = CostCache {
        today_credits: Some(300),
        week_credits: Some(1_500),
        week_droid_tokens: 8_000,
        droid_state: CoverageState::Partial,
        ..base_cache()
    };
    let lines = cost_panel_lines(&cache);
    let droid_line = &lines[1];
    assert!(
        !droid_line.contains("credits n/a"),
        "should render actual credits when week_credits is Some: {droid_line}"
    );
    assert!(
        droid_line.contains("1.5k"),
        "should show week credit count: {droid_line}"
    );
    assert!(
        droid_line.contains("partial source"),
        "should label partial source in parenthetical: {droid_line}"
    );
    assert!(
        !droid_line.contains('$'),
        "droid line must not contain '$': {droid_line}"
    );
}

/// Regression: global Partial state + missing window credits (None) remains 'credits n/a'.
#[test]
fn partial_global_with_missing_window_credits_renders_na() {
    let cache = CostCache {
        week_droid_tokens: 3_000,
        droid_state: CoverageState::Partial,
        ..base_cache() // week_credits: None
    };
    let lines = cost_panel_lines(&cache);
    let droid_line = &lines[1];
    assert!(
        droid_line.contains("credits n/a"),
        "should render 'credits n/a' when week_credits is None: {droid_line}"
    );
}

#[test]
fn complete_droid_source_without_week_usage_is_not_partial() {
    let cache = CostCache {
        today_cost: 1.0,
        week_cost: 2.0,
        droid_state: CoverageState::Complete,
        ..base_cache()
    };
    let lines = cost_panel_lines(&cache);
    let droid_line = &lines[1];
    assert!(droid_line.contains("no usage in 7d"), "{droid_line}");
    assert!(!droid_line.contains("partial"), "{droid_line}");
}

#[test]
fn complete_droid_source_with_tokens_and_no_credits_is_not_partial() {
    let cache = CostCache {
        week_droid_tokens: 2_000,
        droid_state: CoverageState::Complete,
        ..base_cache()
    };
    let lines = cost_panel_lines(&cache);
    let droid_line = &lines[1];
    assert!(droid_line.contains("credits n/a"), "{droid_line}");
    assert!(droid_line.contains("2.0k raw tokens"), "{droid_line}");
    assert!(!droid_line.contains("partial"), "{droid_line}");
}

/// Without a Droid source, preserve the pre-Droid monitor exactly.
#[test]
fn droid_absent_preserves_legacy_monitor_lines() {
    let cache = CostCache {
        today_cost: 1.23,
        week_cost: 5.67,
        tokens_saved: 100_000,
        efficiency_pct: 25.0,
        top_model: "claude-opus-4".to_string(),
        top_model_cost: 1.11,
        ..base_cache()
    };
    let lines = cost_panel_lines(&cache);
    assert_eq!(lines.len(), 2, "got: {lines:?}");
    assert_eq!(lines[0], "  Spent: $1.23 today | $5.67 7d    Saved: 100.0k");
    assert_eq!(
        lines[1],
        "  Efficiency: 25%    Top model: claude-opus-4 ($1.11)"
    );
}

/// Top-priced model shows 'n/a' when no model is set.
#[test]
fn efficiency_line_shows_na_when_no_model() {
    let cache = base_cache();
    let lines = cost_panel_lines(&cache);
    let eff_line = lines.last().expect("efficiency line");
    assert!(
        eff_line.contains("n/a"),
        "efficiency line should show n/a when no top model: {eff_line}"
    );
}

/// Narrow-width truncation keeps lines within the character limit.
#[test]
fn narrow_width_truncation_respects_limit() {
    use tokensave::monitor::truncate_to_chars;
    let long_line = "  USD spent: $1.23 today | $5.67 7d    Saved: 100.0k";
    let truncated = truncate_to_chars(long_line, 20);
    assert_eq!(
        truncated.chars().count(),
        20,
        "truncated to 20 chars: {truncated:?}"
    );
}

/// Truncation returns original when within limit.
#[test]
fn truncation_noop_when_within_limit() {
    use tokensave::monitor::truncate_to_chars;
    let line = "short";
    let truncated = truncate_to_chars(line, 80);
    assert_eq!(truncated, line);
}

// ── State, non-TTY CLI, and Ratatui TestBackend tests ────────────────

#[test]
fn monitor_state_aggregates_ring_entries_and_ranks_recency() {
    use tokensave::monitor::{LogRowKind, MonitorAction, MonitorState, RecencyRank};

    let dir = TempDir::new().unwrap();
    let proj_alpha = dir.path().join("alpha");
    let proj_bravo = dir.path().join("bravo");
    std::fs::create_dir_all(&proj_alpha).unwrap();
    std::fs::create_dir_all(&proj_bravo).unwrap();

    write(
        dir.path(),
        &proj_bravo,
        "tokensave",
        "tokensave_search",
        400,
        1_000,
    );
    write(
        dir.path(),
        &proj_alpha,
        "tokensave",
        "tokensave_context",
        1_250,
        5_000,
    );
    write(
        dir.path(),
        &proj_alpha,
        "tokensave",
        "tokensave_read",
        350,
        900,
    );
    write(
        dir.path(),
        &proj_bravo,
        "tokensave",
        "tokensave_search",
        600,
        1_500,
    );

    let r = reader(dir.path());
    let (initial, mut last_idx) = r.collect_initial_entries();
    assert_eq!(last_idx, 4);

    let mut state = MonitorState::new();
    state.ingest_initial(&initial);

    let rows = state.all_rows();
    assert_eq!(rows.len(), 6);
    assert_eq!(rows[0].kind, LogRowKind::ProjectHeader);
    assert_eq!(rows[0].text, "alpha (1,600)");
    assert_eq!(rows[1].text, "  tokensave_context  1,250");
    assert_eq!(rows[1].recency, RecencyRank::Third);
    assert_eq!(rows[2].text, "  tokensave_read  350");
    assert_eq!(rows[2].recency, RecencyRank::Second);
    assert_eq!(rows[3].text, "bravo (1,000)");
    assert_eq!(rows[4].text, "  tokensave_search  1,000");
    assert_eq!(rows[4].recency, RecencyRank::Latest);
    assert_eq!(rows[5].kind, LogRowKind::GrandTotal);
    assert_eq!(rows[5].text, "TOTAL  2,600");

    // Live write updates existing bucket incrementally without duplicating rows.
    write(
        dir.path(),
        &proj_alpha,
        "tokensave",
        "tokensave_context",
        750,
        2_000,
    );
    let mut r = r;
    r.refresh().unwrap();
    let delta_entries = r.collect_new_entries(&mut last_idx);
    assert!(state.ingest_live(&delta_entries));
    let updated = state.all_rows();
    assert_eq!(updated[0].text, "alpha (2,350)");
    assert_eq!(updated[1].text, "  tokensave_context  2,000");
    assert_eq!(updated[1].recency, RecencyRank::Latest);
    assert_eq!(updated[5].text, "TOTAL  3,350");

    assert!(state.apply_action(MonitorAction::Reset));
    assert_eq!(state.all_rows().len(), 1);
    assert_eq!(state.all_rows()[0].text, "TOTAL  0");
}

#[test]
fn monitor_cli_handles_non_tty_or_disabled_tui_gracefully() {
    use std::process::{Command, Stdio};

    let home = TempDir::new().unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_tokensave"))
        .arg("monitor")
        .env("HOME", home.path())
        .env("USERPROFILE", home.path())
        .env("TOKENSAVE_SKIP_AGENT_MAINTENANCE", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .expect("spawn tokensave monitor");

    assert!(
        !output.status.success(),
        "non-interactive or headless monitor invocation must exit non-zero"
    );
    assert!(
        output.stdout.is_empty(),
        "non-TTY stdout must receive no raw terminal escape bytes: {:?}",
        String::from_utf8_lossy(&output.stdout)
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("Monitor error:"), "stderr: {stderr}");
    #[cfg(feature = "tui")]
    assert!(
        stderr.contains("interactive terminal (TTY)"),
        "expected non-TTY refusal on tui build, got: {stderr}"
    );
    #[cfg(not(feature = "tui"))]
    assert!(
        stderr.contains("built without the `tui` feature"),
        "expected feature-disabled message on headless build, got: {stderr}"
    );
}

#[cfg(feature = "tui")]
mod ratatui_widget_tests {
    use super::*;
    use crossterm::event::{Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
    use ratatui::backend::TestBackend;
    use ratatui::buffer::Buffer;
    use ratatui::style::Color;
    use ratatui::Terminal;
    use tokensave::monitor::{
        classify_event, render_frame, MonitorAction, MonitorEntry, MonitorState,
    };

    fn entry(project: &str, tool: &str, delta: u64) -> MonitorEntry {
        MonitorEntry {
            prefix: "tokensave".to_string(),
            project: project.to_string(),
            tool_name: tool.to_string(),
            delta,
            before: delta * 3,
            timestamp: 1_700_000_000,
        }
    }

    fn buffer_row_text(buf: &Buffer, y: u16) -> String {
        let width = buf.area().width;
        let mut line = String::with_capacity(width as usize);
        for x in 0..width {
            line.push_str(buf[(x, y)].symbol());
        }
        line
    }

    fn buffer_lines(buf: &Buffer) -> Vec<String> {
        (0..buf.area().height)
            .map(|y| buffer_row_text(buf, y))
            .collect()
    }

    #[test]
    fn ratatui_renders_cost_panel_recency_colors_and_right_aligned_footer() {
        let mut state = MonitorState::new();
        state.ingest_live(&[
            entry("alpha", "tokensave_dead_code", 64_920),
            entry("taskflow", "tokensave_context", 287),
            entry("taskflow", "tokensave_search", 184),
            entry("taskflow", "tokensave_callers", 103),
            entry("taskflow", "tokensave_impact", 287),
        ]);
        let cache = CostCache {
            today_cost: 3.63,
            week_cost: 334.61,
            tokens_saved: 36_053_872,
            efficiency_pct: 93.0,
            top_model: "claude-opus-4-8".to_string(),
            top_model_cost: 3.63,
            ..base_cache()
        };

        let backend = TestBackend::new(120, 20);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal
            .draw(|frame| render_frame(frame, &mut state, &cache))
            .unwrap();

        let buf = terminal.backend().buffer();
        let rows = buffer_lines(buf);

        // Cost panel (rows 0..=1 in cyan, row 2 horizontal border).
        assert!(
            rows[0].starts_with("  Spent: $3.63 today | $334.61 7d    Saved: 36.1M"),
            "row 0: {:?}",
            rows[0]
        );
        assert!(
            rows[1].starts_with("  Efficiency: 93%    Top model: claude-opus-4-8 ($3.63)"),
            "row 1: {:?}",
            rows[1]
        );
        assert_eq!(buf[(2, 0)].fg, Color::Cyan);
        assert_eq!(buf[(2, 1)].fg, Color::Cyan);
        assert!(
            rows[2].chars().all(|ch| ch == '\u{2500}'),
            "expected full-width cost separator at row 2, got: {:?}",
            rows[2]
        );

        // Find tool rows and verify recency colors (Latest=Green, 2nd=Indexed(208), 3rd=Yellow, older=Reset).
        let find_row = |needle: &str| -> u16 {
            rows.iter()
                .position(|line| line.contains(needle))
                .unwrap_or_else(|| panic!("missing row containing {needle:?} in {rows:#?}"))
                as u16
        };

        let y_older = find_row("tokensave_dead_code  64,920");
        let y_third = find_row("tokensave_search  184");
        let y_second = find_row("tokensave_callers  103");
        let y_latest = find_row("tokensave_impact  287");
        let y_total = find_row("TOTAL  65,781");

        assert_eq!(buf[(2, y_older)].fg, Color::Reset);
        assert_eq!(buf[(2, y_third)].fg, Color::Yellow);
        assert_eq!(buf[(2, y_second)].fg, Color::Indexed(208));
        assert_eq!(buf[(2, y_latest)].fg, Color::Green);
        assert!(y_total > y_latest);

        // Footer (rows 16..=19): top border, right-aligned saved tokens, right-aligned hint, bottom border.
        assert!(rows[16].chars().all(|ch| ch == '\u{2500}'));
        assert!(
            rows[17].ends_with("TokenSave Monitor  36,053,872 saved tokens"),
            "footer summary must right-align without clipping: {:?}",
            rows[17]
        );
        assert!(
            rows[18].ends_with("\u{2191}\u{2193}/PgUp/PgDn scroll | Ctrl+R reset | Ctrl+C quit"),
            "footer keybindings must right-align accurately with Unicode arrows: {:?}",
            rows[18]
        );
        assert!(rows[19].chars().all(|ch| ch == '\u{2500}'));
    }

    #[test]
    fn ratatui_hides_cost_panel_when_no_activity() {
        let mut state = MonitorState::new();
        state.ingest_live(&[entry("tokensave", "tokensave_context", 4_200)]);
        let inactive_cache = base_cache();

        let backend = TestBackend::new(80, 12);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal
            .draw(|frame| render_frame(frame, &mut state, &inactive_cache))
            .unwrap();

        let rows = buffer_lines(terminal.backend().buffer());
        assert!(
            !rows.iter().any(|line| line.contains("Spent:")),
            "inactive cost cache must not render cost panel: {rows:#?}"
        );
        // Log viewport expands to 12 - 4 = 8 rows.
        assert_eq!(state.viewport_lines(), 8);
        assert!(rows[7].starts_with("TOTAL  4,200"), "rows: {rows:#?}");
    }

    #[test]
    fn ratatui_scrolling_reset_and_resize_update_buffer_deterministically() {
        let mut state = MonitorState::new();
        for idx in 0..15 {
            state.ingest_live(&[entry(
                &format!("project-{idx:02}"),
                "tokensave_search",
                (idx + 1) * 100,
            )]);
        }
        let cache = base_cache();

        let backend = TestBackend::new(80, 12);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal
            .draw(|frame| render_frame(frame, &mut state, &cache))
            .unwrap();

        // Bottom-anchored initial view ends with TOTAL.
        let initial_rows = buffer_lines(terminal.backend().buffer());
        assert!(initial_rows[7].starts_with("TOTAL  12,000"));

        // KeyRelease on Windows must be a no-op; KeyPress scrolls up.
        let release_up = Event::Key(KeyEvent::new_with_kind(
            KeyCode::Up,
            KeyModifiers::NONE,
            KeyEventKind::Release,
        ));
        assert_eq!(classify_event(&release_up), MonitorAction::Noop);

        let press_pgup = Event::Key(KeyEvent::new(KeyCode::PageUp, KeyModifiers::NONE));
        assert!(state.apply_action(classify_event(&press_pgup)));
        terminal
            .draw(|frame| render_frame(frame, &mut state, &cache))
            .unwrap();
        let scrolled_rows = buffer_lines(terminal.backend().buffer());
        assert!(
            !scrolled_rows[7].starts_with("TOTAL"),
            "PageUp must scroll away from TOTAL: {scrolled_rows:#?}"
        );

        // Terminal resize to taller height clamps scroll offset and redraws cleanly.
        let resize_ev = Event::Resize(64, 40);
        assert_eq!(classify_event(&resize_ev), MonitorAction::Redraw);
        terminal.backend_mut().resize(64, 40);
        terminal
            .draw(|frame| render_frame(frame, &mut state, &cache))
            .unwrap();
        assert_eq!(state.scroll_offset(), 0);
        let resized_rows = buffer_lines(terminal.backend().buffer());
        assert!(resized_rows
            .iter()
            .any(|line| line.starts_with("project-00 (100)")));
        assert!(resized_rows
            .iter()
            .any(|line| line.starts_with("TOTAL  12,000")));

        // Ctrl+R resets accumulated totals and redraws empty TOTAL 0.
        let ctrl_r = Event::Key(KeyEvent::new(KeyCode::Char('r'), KeyModifiers::CONTROL));
        assert!(state.apply_action(classify_event(&ctrl_r)));
        terminal
            .draw(|frame| render_frame(frame, &mut state, &cache))
            .unwrap();
        let reset_rows = buffer_lines(terminal.backend().buffer());
        assert!(reset_rows.iter().any(|line| line.starts_with("TOTAL  0")));
        assert!(!reset_rows.iter().any(|line| line.contains("project-00")));
    }

    #[test]
    fn ratatui_handles_small_narrow_and_zero_terminals_without_panic() {
        let mut state = MonitorState::new();
        state.ingest_live(&[
            entry("tokensave", "tokensave_context", 12_345),
            entry("other", "tokensave_search", 678),
        ]);
        let multi_agent_cache = CostCache {
            today_cost: 2.50,
            week_cost: 19.00,
            tokens_saved: 500_000,
            efficiency_pct: 80.0,
            top_model: "claude-sonnet-4".to_string(),
            top_model_cost: 2.00,
            today_credits: Some(1_000),
            week_credits: Some(4_000),
            week_droid_tokens: 20_000,
            droid_state: CoverageState::Complete,
            today_aiu: Some(900_000_000_000),
            week_aiu: Some(1_500_000_000_000),
            copilot_state: CoverageState::Complete,
            today_augment_cost: 0.50,
            week_augment_cost: 1.50,
            augment_state: CoverageState::Partial,
            ..base_cache()
        };

        // 8 rows tall with 5-line multi-agent cost cache: collapses cost panel to 1 primary line + border
        // so 2 log rows and 4-row footer still fit cleanly.
        let mut term_tight = Terminal::new(TestBackend::new(80, 8)).unwrap();
        term_tight
            .draw(|frame| render_frame(frame, &mut state, &multi_agent_cache))
            .unwrap();
        let tight_rows = buffer_lines(term_tight.backend().buffer());
        assert!(tight_rows[0].contains("USD spent: $2.50 today"));
        assert!(tight_rows[1].chars().all(|ch| ch == '\u{2500}'));
        assert!(tight_rows[3].contains("TOTAL  13,023"));

        // Narrow 34-column terminal selects compact keybinding hint that fits without clipping.
        let mut term_narrow = Terminal::new(TestBackend::new(34, 10)).unwrap();
        term_narrow
            .draw(|frame| render_frame(frame, &mut state, &base_cache()))
            .unwrap();
        let narrow_rows = buffer_lines(term_narrow.backend().buffer());
        assert!(
            narrow_rows[8].contains("^R reset | ^C quit"),
            "narrow hint row: {:?}",
            narrow_rows[8]
        );

        // Tiny 3-row and 1-row viewports render compact layout without panic.
        for (w, h) in [(24, 3), (16, 1), (0, 0)] {
            let mut term_tiny = Terminal::new(TestBackend::new(w, h)).unwrap();
            term_tiny
                .draw(|frame| render_frame(frame, &mut state, &multi_agent_cache))
                .unwrap();
        }
    }
}
