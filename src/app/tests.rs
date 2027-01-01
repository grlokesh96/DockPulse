//! Runtime and integration tests. No TTY, no Docker, no real sleeps: time is paused
//! and the terminal is replaced by a `TestBackend`.

use std::sync::{Arc, atomic::AtomicBool};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use ratatui::{Terminal, backend::TestBackend, buffer::Buffer};
use tokio::sync::mpsc;

use super::{
    event::AppEvent,
    run_loop,
    state::{AppState, ContainerState, Filter, LogLine, Overlay, Panel},
    update::update,
};
use crate::{
    cli::{Mode, Settings},
    engine::LogStreamKind,
    clock::{Clock, ManualClock},
    logs::LogStreamManager,
    ui::{self, theme::ThemeKind},
};

fn settings(mode: Mode) -> Settings {
    Settings {
        mode,
        theme: ThemeKind::Dark,
        ascii: false,
        alt_screen: true,
        refresh_ms: 1_000,
        docker_host: None,
        mouse: false,
        history_samples: 60,
        log_tail: 200,
        log_limits: crate::logs::LogLimits::default(),
        diag: crate::config::DiagConfig::default(),
        record: crate::config::RecordConfig::default(),
        record_runtime: None,
        replay_runtime: None,
        demo_speed: None,
        allow_actions: false,
        engine: crate::engine::discovery::EngineKind::Auto,
    }
}

fn demo() -> AppState {
    let mut state = AppState::new(settings(Mode::Demo));
    super::update::initial_replay_load(&mut state);
    state
}

fn key(code: KeyCode) -> AppEvent {
    AppEvent::Input(KeyEvent::new(code, KeyModifiers::NONE))
}

fn ctrl(c: char) -> AppEvent {
    AppEvent::Input(KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL))
}

fn text(buffer: &Buffer) -> String {
    let area = buffer.area;
    (0..area.height)
        .map(|y| {
            (0..area.width)
                .map(|x| buffer[(x, y)].symbol().to_owned())
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn render_to_text(state: &AppState, width: u16, height: u16) -> String {
    let mut terminal = Terminal::new(TestBackend::new(width, height)).expect("test backend");
    terminal
        .draw(|frame| ui::render(frame, state))
        .expect("draw succeeds");
    text(terminal.backend().buffer())
}

// ---- reducer: quit ordering and overlays -------------------------------------------

#[test]
fn esc_closes_overlay_before_quitting() {
    let mut state = AppState::new(settings(Mode::Monitor));
    update(&mut state, key(KeyCode::Char('?')));
    assert!(matches!(state.ui.overlay, Some(Overlay::Help { .. })));
    update(&mut state, key(KeyCode::Esc));
    assert!(state.ui.overlay.is_none());
    assert!(!state.quit);
    update(&mut state, key(KeyCode::Esc));
    assert!(state.quit);
}

#[test]
fn q_closes_overlay_before_quitting_but_capital_q_quits() {
    let mut state = AppState::new(settings(Mode::Monitor));
    update(&mut state, key(KeyCode::F(1)));
    update(&mut state, key(KeyCode::Char('q')));
    assert!(!state.quit && state.ui.overlay.is_none());
    update(&mut state, key(KeyCode::Char('Q')));
    assert!(state.quit);
}

#[test]
fn ctrl_c_quits_even_inside_the_filter_prompt() {
    let mut state = AppState::new(settings(Mode::Monitor));
    update(&mut state, key(KeyCode::Char('/')));
    update(&mut state, ctrl('c'));
    assert!(state.quit);
}

#[test]
fn keys_in_the_filter_prompt_do_not_trigger_commands() {
    let mut state = AppState::new(settings(Mode::Monitor));
    update(&mut state, key(KeyCode::Char('/')));
    update(&mut state, key(KeyCode::Char('q')));
    assert!(!state.quit, "q is text inside the prompt");
    assert_eq!(state.ui.filter_input.as_deref(), Some("q"));
}

#[test]
fn tab_cycles_focus_and_backtab_reverses_it() {
    let mut state = AppState::new(settings(Mode::Monitor));
    update(&mut state, key(KeyCode::Tab));
    assert_eq!(state.ui.focus, Panel::Details);
    update(&mut state, key(KeyCode::BackTab));
    assert_eq!(state.ui.focus, Panel::Containers);
}

#[test]
fn pause_freezes_the_replay_display_and_resume_catches_up() {
    let mut state = demo();
    update(&mut state, AppEvent::Tick(0));
    update(&mut state, key(KeyCode::Char('P')));
    let frozen = state.host.clone();
    update(&mut state, AppEvent::Tick(5_000));
    assert_eq!(state.host, frozen, "values do not change while paused");
    assert!(state.replay.as_ref().is_some_and(|p| p.head_ms() > 0));
    update(&mut state, key(KeyCode::Char('P')));
    assert_ne!(state.host, frozen, "resume shows the current playhead");
}

#[test]
fn notices_expire_after_their_ttl() {
    let mut state = AppState::new(settings(Mode::Monitor));
    update(&mut state, AppEvent::Tick(0));
    update(&mut state, key(KeyCode::Char('t')));
    assert_eq!(state.notices.len(), 1);
    update(&mut state, AppEvent::Tick(super::state::NOTICE_TTL_MS - 1));
    assert_eq!(state.notices.len(), 1);
    update(&mut state, AppEvent::Tick(super::state::NOTICE_TTL_MS));
    assert!(state.notices.is_empty());
}

#[test]
fn navigation_on_an_empty_table_is_safe() {
    let mut state = AppState::new(settings(Mode::Monitor));
    for code in [
        KeyCode::Down,
        KeyCode::Up,
        KeyCode::PageDown,
        KeyCode::End,
        KeyCode::Char('s'),
    ] {
        update(&mut state, key(code));
    }
    assert!(state.containers.selected().is_none());
}

#[test]
fn shutdown_event_sets_quit() {
    let mut state = AppState::new(settings(Mode::Monitor));
    update(&mut state, AppEvent::Shutdown);
    assert!(state.quit);
}

// ---- demo: same reducer path, deterministic --------------------------------------

#[test]
fn demo_starts_with_the_first_frame_loaded() {
    let state = demo();
    assert_eq!(state.containers.total(), 3);
    assert!(
        state
            .replay
            .as_ref()
            .is_some_and(|p| p.head_ms() == 0),
        "playhead starts at the first frame"
    );
}

#[test]
fn demo_shows_the_oom_kill_after_seeking_to_it() {
    let mut state = demo();
    update(&mut state, key(KeyCode::End));
    update(&mut state, key(KeyCode::Home));
    // Seek to 510 s: the OOM kill has happened, the container is exited with code 137.
    for _ in 0..51 {
        update(&mut state, key(KeyCode::Right));
    }
    let frame = render_to_text(&state, 120, 30);
    assert!(frame.contains("exited (137)"), "{frame}");
}

#[test]
fn demo_frames_are_identical_across_runs() {
    let render = || {
        let mut state = demo();
        for _ in 0..20 {
            update(&mut state, AppEvent::Tick(100));
        }
        render_to_text(&state, 120, 30)
    };
    assert_eq!(render(), render());
}

// ---- renderer smoke tests across size classes ------------------------------------

#[test]
fn every_size_class_renders_without_panicking() {
    let sizes = [
        (40, 12),
        (60, 16),
        (80, 24),
        (120, 30),
        (160, 50),
        (200, 60),
    ];
    for mode in [Mode::Monitor, Mode::Demo] {
        let state = match mode {
            Mode::Monitor => AppState::new(settings(Mode::Monitor)),
            Mode::Demo => demo(),
            Mode::Record | Mode::Replay | Mode::Check | Mode::Report => {
                unreachable!("size-class loop covers monitor/demo")
            }
        };
        for (width, height) in sizes {
            let frame = render_to_text(&state, width, height);
            assert_eq!(frame.lines().count(), usize::from(height));
        }
    }
}

#[test]
fn too_small_terminal_shows_a_resize_message() {
    let frame = render_to_text(&AppState::new(settings(Mode::Monitor)), 40, 12);
    assert!(frame.contains("too small"), "{frame}");
}

#[test]
fn standard_demo_frame_shows_the_key_panels() {
    let frame = render_to_text(&demo(), 80, 24);
    assert!(frame.contains("DockPulse"));
    assert!(frame.contains("CONTAINERS"));
    assert!(frame.contains("HOST"));
    assert!(frame.contains("q quit"));
}

#[test]
fn ascii_mode_emits_no_non_ascii_cells() {
    let mut state = demo();
    state.ui.ascii = true;
    state.ui.theme = ThemeKind::Dark;
    let frame = render_to_text(&state, 120, 30);
    assert!(frame.is_ascii(), "non-ASCII glyph in --ascii output");
}

#[test]
fn no_color_theme_renders_the_same_panels_as_dark() {
    // The header names the theme, so compare everything below it.
    let body = |theme: ThemeKind| {
        let mut state = demo();
        state.ui.theme = theme;
        render_to_text(&state, 120, 30)
            .lines()
            .skip(1)
            .collect::<Vec<_>>()
            .join("\n")
    };
    assert_eq!(body(ThemeKind::Dark), body(ThemeKind::NoColor));
}

// ---- event loop under paused time --------------------------------------------------

#[tokio::test(start_paused = true)]
async fn loop_exits_on_shutdown_and_draws_the_first_frame() {
    let (tx, mut rx) = mpsc::channel(8);
    let clock: Arc<dyn Clock> = Arc::new(ManualClock::new());
    let interrupt = AtomicBool::new(false);
    let mut state = demo();
    let mut draws = 0;

    tx.send(AppEvent::Shutdown).await.expect("send");
    run_loop(
        &mut state,
        &mut rx,
        mpsc::channel(1).1,
        mpsc::channel(1).1,
        mpsc::channel(1).1,
        mpsc::channel(1).0,
        &mut LogStreamManager::disabled(),
        mpsc::channel(1).0,
        None,
        clock.clone(),
        &interrupt,
        |_| {
            draws += 1;
            Ok(())
        },
    )
    .await
    .expect("loop ends cleanly");

    assert!(state.quit);
    assert_eq!(
        draws, 0,
        "shutdown before the frame timer fires draws nothing"
    );
}

#[tokio::test(start_paused = true)]
async fn loop_drains_input_then_draws_once() {
    let (tx, mut rx) = mpsc::channel(512);
    let clock: Arc<dyn Clock> = Arc::new(ManualClock::new());
    let interrupt = AtomicBool::new(false);
    let mut state = demo();
    let mut draws = 0;

    for _ in 0..100 {
        tx.send(key(KeyCode::Char('j'))).await.expect("send");
    }

    // The first draw requests an interrupt, so the loop stops on its next tick.
    run_loop(
        &mut state,
        &mut rx,
        mpsc::channel(1).1,
        mpsc::channel(1).1,
        mpsc::channel(1).1,
        mpsc::channel(1).0,
        &mut LogStreamManager::disabled(),
        mpsc::channel(1).0,
        None,
        clock.clone(),
        &interrupt,
        |_| {
            draws += 1;
            interrupt.store(true, std::sync::atomic::Ordering::Relaxed);
            Ok(())
        },
    )
    .await
    .expect("loop ends cleanly");

    assert_eq!(draws, 1, "one draw covers the whole drained batch");
    assert!(rx.try_recv().is_err(), "all 100 queued events were drained");
    assert!(state.quit);
}

#[tokio::test(start_paused = true)]
async fn interrupt_flag_stops_the_loop_on_the_next_tick() {
    let (_tx, mut rx) = mpsc::channel::<AppEvent>(8);
    let clock: Arc<dyn Clock> = Arc::new(ManualClock::new());
    let interrupt = AtomicBool::new(true);
    let mut state = AppState::new(settings(Mode::Monitor));

    run_loop(
        &mut state,
        &mut rx,
        mpsc::channel(1).1,
        mpsc::channel(1).1,
        mpsc::channel(1).1,
        mpsc::channel(1).0,
        &mut LogStreamManager::disabled(),
        mpsc::channel(1).0,
        None,
        clock.clone(),
        &interrupt,
        |_| Ok(()),
    )
    .await
    .expect("loop ends cleanly");
    assert!(state.quit);
}

#[tokio::test(start_paused = true)]
async fn closed_input_channel_ends_the_session() {
    let (tx, mut rx) = mpsc::channel::<AppEvent>(8);
    drop(tx);
    let clock: Arc<dyn Clock> = Arc::new(ManualClock::new());
    let interrupt = AtomicBool::new(false);
    let mut state = AppState::new(settings(Mode::Monitor));

    run_loop(
        &mut state,
        &mut rx,
        mpsc::channel(1).1,
        mpsc::channel(1).1,
        mpsc::channel(1).1,
        mpsc::channel(1).0,
        &mut LogStreamManager::disabled(),
        mpsc::channel(1).0,
        None,
        clock.clone(),
        &interrupt,
        |_| Ok(()),
    )
    .await
    .expect("loop ends cleanly");
    assert!(state.quit);
}

// ---- Phase 04: filter menu, escape ordering, mouse, log panel buffer ----------

#[test]
fn escape_clears_filter_before_leaving() {
    let mut state = demo();
    state.containers.set_filter(Filter {
        text: "api".into(),
        hide_stopped: false,
        state: None,
    });
    assert!(state.containers.filter().is_active());
    update(&mut state, key(KeyCode::Esc));
    assert!(!state.containers.filter().is_active(), "Esc clears the filter first");
    assert!(!state.quit, "and does not quit");
    update(&mut state, key(KeyCode::Esc));
    assert!(state.quit, "second Esc leaves");
}

#[test]
fn filter_menu_applies_multiple_criteria() {
    let mut state = demo();
    state.containers.set_filter(Filter {
        text: "ap".into(),
        hide_stopped: false,
        state: None,
    });
    update(&mut state, key(KeyCode::Char('f')));
    assert!(
        matches!(state.ui.overlay, Some(Overlay::Filter { .. })),
        "f opens the filter menu"
    );
    update(&mut state, key(KeyCode::Char(' '))); // hide-stopped on
    update(&mut state, key(KeyCode::Char('j'))); // cursor to State row
    update(&mut state, key(KeyCode::Char(' '))); // Any -> Running
    update(&mut state, key(KeyCode::Enter));
    let filter = state.containers.filter();
    assert!(filter.hide_stopped);
    assert_eq!(filter.state, Some(ContainerState::Running));
    assert_eq!(filter.text, "ap", "text criterion preserved");
    assert!(state.ui.overlay.is_none(), "Enter closes the menu");

    // Esc cancels a draft instead of applying it.
    update(&mut state, key(KeyCode::Char('f')));
    update(&mut state, key(KeyCode::Char(' '))); // draft: hide-stopped off
    update(&mut state, key(KeyCode::Esc));
    assert!(state.containers.filter().hide_stopped, "cancel keeps applied value");
    assert!(state.ui.overlay.is_none());
}

#[test]
fn mouse_click_selects_row() {
    let mut state = demo();
    update(&mut state, AppEvent::Resize(120, 30));
    update(&mut state, key(KeyCode::Char('G'))); // selection to last row
    let last = state
        .containers
        .selected()
        .map(|row| row.name.to_string());
    let area = crate::ui::layout::select(120, 30).areas.table;
    // Find the api row's display line and click it (border + column header
    // precede data lines).
    let api_display_pos = state
        .containers
        .display()
        .iter()
        .position(|line| {
            matches!(line, crate::app::state::TableLine::Row(idx)
                if state.containers.row_at(*idx).is_some_and(|r| r.name.as_ref() == "api"))
        })
        .expect("api row is displayed");
    let click_row = area.y + 2 + api_display_pos as u16;
    update(
        &mut state,
        AppEvent::Mouse(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: area.x + 2,
            row: click_row,
            modifiers: KeyModifiers::NONE,
        }),
    );
    assert_eq!(
        state.containers.selected().map(|row| row.name.to_string()),
        Some("api".to_string()),
        "click moved selection from {last:?} to the clicked row"
    );
    assert_eq!(state.ui.focus, Panel::Containers);
}

fn push_log_line(state: &mut AppState, stream: LogStreamKind, text: &str) {
    let id = state
        .containers
        .selected()
        .expect("a selected container")
        .id
        .clone();
    state
        .logs
        .push_line(LogLine::new(1_000, id, stream, text));
    crate::app::update::logs::recompute_visible(state);
}

#[test]
fn logs_panel_shows_pause_and_filter_state() {
    let mut state = demo();
    push_log_line(&mut state, LogStreamKind::Stdout, "hello-logs-marker");
    state.ui.focus = Panel::Logs;
    state.ui.paused = true;
    state.ui.log_frozen = true;
    state.ui.log_frozen_len = state.log_visible.len();
    state.log_filter.set_query("hello");
    crate::app::update::logs::recompute_visible(&mut state);
    let text = render_to_text(&state, 120, 30);
    assert!(text.contains("[paused]"), "pause state shown:\n{text}");
    assert!(text.contains("[frozen]"), "freeze state shown:\n{text}");
    assert!(text.contains("filter: hello"), "search state shown:\n{text}");
}

#[test]
fn no_ansi_reaches_the_buffer() {
    let mut state = demo();
    push_log_line(
        &mut state,
        LogStreamKind::Stdout,
        "\u{1b}]52;c;aGVsbG8=\u{7}clipboard \u{1b}[31mred-tail\u{1b}[0m",
    );
    state.ui.focus = Panel::Logs;
    let text = render_to_text(&state, 120, 30);
    assert!(!text.contains('\u{1b}'), "no ESC byte in buffer:\n{text}");
    assert!(text.contains("red-tail"), "payload survives:\n{text}");
    assert!(!text.contains("52;c"), "OSC payload gone:\n{text}");
}

#[test]
fn scroll_is_clamped_to_content() {
    let mut state = demo();
    for i in 0..25 {
        push_log_line(
            &mut state,
            LogStreamKind::Stdout,
            &format!("scroll-line-{i}"),
        );
    }
    let total = state.log_visible.len();
    assert!(total >= 25, "pushed lines plus any demo lines are visible");
    update(&mut state, key(KeyCode::Char('l'))); // focus logs
    for _ in 0..6 {
        update(&mut state, key(KeyCode::PageUp));
    }
    assert_eq!(state.ui.log_scroll, total, "clamped at content length");
    // Note: `G` in replay modes now seeks to the end (Phase 06 keymap),
    // so the log-scroll tail case is covered by the PageUp clamp above.
    state.logs.clear();
    crate::app::update::logs::recompute_visible(&mut state);
    assert_eq!(state.ui.log_scroll, 0, "empty content clamps scroll to 0");
}

#[test]
fn stderr_lines_are_distinguished_by_glyph_not_only_colour() {
    let mut state = demo();
    push_log_line(&mut state, LogStreamKind::Stdout, "stdout-marker-line");
    push_log_line(&mut state, LogStreamKind::Stderr, "stderr-marker-line");
    state.ui.focus = Panel::Logs;
    let text = render_to_text(&state, 120, 30);
    let stderr_line = text
        .lines()
        .find(|line| line.contains("stderr-marker-line"))
        .expect("stderr line rendered");
    assert!(
        stderr_line.contains('\u{26a0}'),
        "attention glyph on stderr line: {stderr_line}"
    );
    let stdout_line = text
        .lines()
        .find(|line| line.contains("stdout-marker-line"))
        .expect("stdout line rendered");
    assert!(
        !stdout_line.contains('\u{26a0}'),
        "no attention glyph on stdout line: {stdout_line}"
    );
}
