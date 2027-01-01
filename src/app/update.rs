//! The reducer. `update` is the only place that mutates `AppState`, and it never
//! performs I/O or awaits. Producers only send `AppEvent`s.

pub mod containers;
pub mod engine;
pub mod logs;
pub mod overlays;
pub mod ui;

use std::sync::Arc;

use super::{
    event::{AppEvent, Changed},
    state::{
        AppState, ContainerRow, ContainerState, Health, NOTICE_TTL_MS, Overlay, Severity,
    },
};
use crate::{
    cli::Mode,
    diag::{ContainerFeed, ContainerSample, DiagInputs, HealthObs, HostFeed, MountSample},
    metrics::{HostSample, history::HostHistory, source::HostError},
    replay::{Player, Snapshot},
    sanitize,
    ui::keys::{self, Action, Context},
};

/// Host values older than this (by app clock) are marked stale.
pub const HOST_STALE_MS: u64 = 3_000;
/// Engine values older than this (by app clock) are marked stale.
pub const ENGINE_STALE_MS: u64 = 3_000;

pub fn update(state: &mut AppState, event: AppEvent) -> Changed {
    let mut changed = match event {
        AppEvent::Tick(now) => tick(state, now),
        AppEvent::Input(key) => match keys::action_for(key, context(state)) {
            Some(action) => dispatch(state, action),
            None => Changed::NONE,
        },
        AppEvent::Resize(width, height) => {
            state.ui.width = width;
            state.ui.height = height;
            Changed::REDRAW
        }
        AppEvent::Mouse(event) => ui::mouse(state, event),
        AppEvent::HostSample(sample) => apply_host_sample(state, sample),
        AppEvent::HostError(error) => apply_host_error(state, error),
        AppEvent::EngineHealth(health) => engine::apply_engine_health(state, health),
        AppEvent::EngineInventory {
            epoch,
            containers,
            now_unix_ms,
        } => engine::apply_engine_inventory(state, epoch, containers, now_unix_ms),
        AppEvent::EngineStats {
            epoch,
            at_ms,
            updates,
        } => engine::apply_engine_stats(state, epoch, at_ms, updates),
        AppEvent::EngineEvents { epoch, events } => {
            engine::apply_engine_events(state, epoch, events)
        }
        AppEvent::LogBatch(batch) => logs::apply_log_batch(state, batch),
        AppEvent::LogStreamEnded { key, reason } => logs::apply_log_ended(state, key, reason),
        AppEvent::Shutdown => {
            state.quit = true;
            Changed::NONE
        }
    };
    // Stream-target sync runs after every event: selection, pin, focus, or
    // engine-epoch changes queue start/stop effects for the runtime.
    let mut effects = std::mem::take(&mut changed.effects);
    if logs::sync_log_target(state, &mut effects) {
        changed.redraw = true;
    }
    changed.effects = effects;
    changed
}

pub(crate) fn context(state: &AppState) -> Context {
    Context {
        overlay: state.ui.overlay.is_some(),
        filter_input: state.ui.filter_input.is_some(),
        log_input: state.ui.log_search_input.is_some(),
        focus: state.ui.focus,
        replay: state.replay.is_some(),
    }
}

fn dispatch(state: &mut AppState, action: Action) -> Changed {
    use super::state::Panel;
    match action {
        Action::Interrupt | Action::ForceQuit => {
            state.quit = true;
            Changed::NONE
        }
        Action::Quit => {
            if state.ui.overlay.is_some() {
                state.ui.overlay = None;
                Changed::REDRAW
            } else {
                state.quit = true;
                Changed::NONE
            }
        }
        Action::Escape => escape(state),
        Action::Help => overlays::toggle_help(state),
        Action::FocusNext => ui::focus(state, state.ui.focus.next()),
        Action::FocusPrev => ui::focus(state, state.ui.focus.prev()),
        Action::FocusDetails => ui::focus(state, Panel::Details),
        Action::FocusLogs => ui::focus(state, Panel::Logs),
        Action::FocusDiagnostics => ui::focus(state, Panel::Diagnostics),
        Action::FocusIncidents => ui::focus(state, Panel::Incidents),
        Action::ToggleDiagExpanded => {
            state.ui.diag_expanded = !state.ui.diag_expanded;
            Changed::REDRAW
        }
        Action::Enter => {
            if state.ui.log_search_input.is_some() {
                logs::submit_search(state)
            } else if matches!(state.ui.overlay, Some(Overlay::Filter { .. })) {
                containers::apply_filter_menu(state)
            } else if state.ui.overlay.is_some() {
                Changed::NONE
            } else if state.ui.filter_input.is_some() {
                containers::submit_filter(state)
            } else {
                ui::focus(state, Panel::Details)
            }
        }
        Action::Redraw => Changed::REDRAW,
        Action::TogglePause => ui::toggle_pause(state),
        Action::CycleTheme => ui::cycle_theme(state),
        Action::Down
        | Action::Up
        | Action::PageDown
        | Action::PageUp
        | Action::Top
        | Action::Bottom => navigate(state, action),
        Action::CycleSort => containers::cycle_sort(state),
        Action::ReverseSort => containers::reverse_sort(state),
        Action::StartFilter => containers::start_filter(state),
        Action::TextInput(c) => {
            if state.ui.log_search_input.is_some() {
                logs::search_text_input(state, c)
            } else {
                containers::text_input(state, c)
            }
        }
        Action::Backspace => {
            if state.ui.log_search_input.is_some() {
                logs::search_backspace(state)
            } else {
                containers::backspace(state)
            }
        }
        Action::StartLogSearch => logs::start_search(state),
        Action::LogNextMatch => logs::step_match(state, true),
        Action::LogPrevMatch => logs::step_match(state, false),
        Action::ToggleLogPin => logs::toggle_pin(state),
        Action::ToggleLogWrap => logs::toggle_wrap(state),
        Action::ToggleLogTimestamps => logs::toggle_timestamps(state),
        Action::ToggleLogFreeze => logs::toggle_frozen(state),
        Action::ToggleLogStdout => logs::toggle_stream(state, crate::engine::LogStreamKind::Stdout),
        Action::ToggleLogStderr => logs::toggle_stream(state, crate::engine::LogStreamKind::Stderr),
        Action::ToggleStopped => containers::toggle_stopped(state),
        Action::ClearFilters => containers::clear_filters(state),
        Action::OpenFilterMenu => containers::open_filter_menu(state),
        Action::ToggleGroupCollapse => containers::toggle_group_collapse(state),
        Action::PrevGroup => containers::prev_group(state),
        Action::NextGroup => containers::next_group(state),
        Action::FilterCycle(forward) => containers::filter_menu_cycle(state, forward),
        Action::SeekBy(ms) => ui::seek_by(state, ms),
        Action::TogglePlayback => ui::toggle_playback(state),
        Action::Faster => ui::speed(state, true),
        Action::Slower => ui::speed(state, false),
        Action::ResetSpeed => ui::reset_speed(state),
    }
}

fn escape(state: &mut AppState) -> Changed {
    if state.ui.log_search_input.is_some() {
        logs::cancel_search(state)
    } else if state.ui.overlay.is_some() {
        state.ui.overlay = None;
        Changed::REDRAW
    } else if state.ui.filter_input.is_some() {
        containers::cancel_filter(state)
    } else if state.containers.filter().is_active() {
        containers::clear_filters(state)
    } else {
        state.quit = true;
        Changed::NONE
    }
}

fn navigate(state: &mut AppState, action: Action) -> Changed {
    if let Some(Overlay::Help { .. }) = state.ui.overlay {
        return overlays::scroll_help(state, action);
    }
    if matches!(state.ui.overlay, Some(Overlay::Filter { .. })) {
        return containers::filter_menu_nav(state, action);
    }
    if matches!(action, Action::Top | Action::Bottom) && state.replay.is_some() {
        return ui::seek_edge(state, action == Action::Bottom);
    }
    if state.ui.focus == super::state::Panel::Logs {
        return ui::scroll_logs(state, action);
    }
    containers::navigate(state, action)
}

fn tick(state: &mut AppState, now: u64) -> Changed {
    let dt = state
        .last_tick
        .map_or(0, |previous| now.saturating_sub(previous));
    state.last_tick = Some(now);
    state.now = now;

    let before = state.notices.len();
    state
        .notices
        .retain(|notice| now.saturating_sub(notice.born) < NOTICE_TTL_MS);
    let mut redraw = before != state.notices.len();

    redraw |= stale_host_notice(state, now);
    redraw |= stale_engine_notice(state, now);
    redraw |= playback_tick(state, dt);
    // Diagnostics evaluate every fifth tick (and immediately on lifecycle
    // events, in `apply_engine_events`).
    state.diag_tick_count += 1;
    if state.diag_tick_count % 5 == 0 {
        redraw |= run_diag_eval(state);
    }
    Changed {
        redraw,
        effects: Vec::new(),
    }
}

/// Builds [`DiagInputs`] from buffered samples/events plus current rows,
/// runs the pure engine once, and reports whether anything changed.
pub(crate) fn run_diag_eval(state: &mut AppState) -> bool {
    let now = state.now;
    let mut inputs = DiagInputs {
        host: std::mem::take(&mut state.diag_host_pending),
        events: std::mem::take(&mut state.diag_pending_events),
        containers: Vec::new(),
    };
    for row in state.containers.all_rows() {
        inputs.containers.push(ContainerFeed {
            id: row.id.clone(),
            name: row.name.clone(),
            samples: Vec::new(),
            present_running: row.state == ContainerState::Running,
        });
    }
    let pending = std::mem::take(&mut state.diag_container_pending);
    for (id, sample) in pending {
        if let Some(feed) = inputs.containers.iter_mut().find(|f| f.id == id) {
            feed.samples.push(sample);
        }
    }
    let deltas = state.diag.evaluate(&inputs, &state.diag_config, now);
    state.diag_evals += 1;
    !deltas.is_empty()
}

/// Buffers one container sample (built from the post-merge row) for the
/// next diagnostics evaluation. Bounded: oldest samples drop first.
pub(crate) fn buffer_container_sample(state: &mut AppState, row: &ContainerRow, at_ms: u64) {
    const CAP: usize = 16_384;
    if state.diag_container_pending.len() >= CAP {
        state.diag_container_pending.drain(..1_024);
    }
    state.diag_container_pending.push((
        row.id.clone(),
        ContainerSample {
            at_ms,
            cpu_pct: row.cpu_pct,
            mem_pct: row.mem_pct(),
            mem_used: row.mem_used,
            mem_limit: row.mem_limit,
            restarts: Some(u64::from(row.restarts)),
            health: match row.health {
                Health::Healthy => HealthObs::Healthy,
                Health::Unhealthy => HealthObs::Unhealthy,
                Health::Starting => HealthObs::Starting,
                _ => HealthObs::Unknown,
            },
            running: matches!(
                row.state,
                ContainerState::Running | ContainerState::Restarting
            ),
            exited: matches!(row.state, ContainerState::Exited | ContainerState::Dead),
            exit_code: row.exit_code,
            oom_killed: row.oom_killed,
            stale: row.stale,
        },
    ));
}

/// Buffers one host sample (CPU + per-mount usage) for diagnostics.
/// A mount with no total reports `used_pct: None` (unknown, not zero).
pub(crate) fn buffer_host_feed(state: &mut AppState, host: &HostSample, at_ms: u64) {
    const CAP: usize = 4_096;
    if state.diag_host_pending.len() >= CAP {
        state.diag_host_pending.drain(..256);
    }
    state.diag_host_pending.push(HostFeed {
        at_ms,
        cpu_pct: host.cpu_pct,
        mounts: host
            .mounts
            .iter()
            .map(|m| MountSample {
                mount_point: m.mount_point.clone(),
                name: m.name.clone(),
                used_pct: (m.total > 0).then_some(m.used_pct),
            })
            .collect(),
        stale: false,
    });
}

/// A live host that stopped delivering (collector alive but channel quiet)
/// gets one stale notice per streak. Error events raise their own notice,
/// so silence is only flagged when no failure was reported.
fn stale_host_notice(state: &mut AppState, now: u64) -> bool {
    if state.mode != Mode::Monitor || state.host_stale_notice_shown {
        return false;
    }
    let Some(last_ok) = state.host_last_ok else {
        return false;
    };
    if state.host_counters.consecutive_failures > 0 {
        return false;
    }
    if now.saturating_sub(last_ok) <= HOST_STALE_MS {
        return false;
    }
    state.host_stale_notice_shown = true;
    state.notify("host metrics stale (no fresh samples)", Severity::Warn);
    true
}

/// A connected engine that stopped delivering (collector alive but channel
/// quiet) gets one stale marking + notice per streak; rows stay visible.
fn stale_engine_notice(state: &mut AppState, now: u64) -> bool {
    if state.mode != Mode::Monitor || state.engine_stale_notice_shown {
        return false;
    }
    if !state.engine_health.state.is_connected() {
        return false;
    }
    let Some(last_ok) = state.engine_last_ok else {
        return false;
    };
    if now.saturating_sub(last_ok) <= ENGINE_STALE_MS {
        return false;
    }
    state.engine_stale_notice_shown = true;
    state.containers.mark_all_stale();
    state.notify("engine data stale (no fresh samples)", Severity::Warn);
    true
}

/// Accepts one collector sample. Display pause freezes the visible values
/// (counters still account); platform strings are sanitized here.
fn apply_host_sample(state: &mut AppState, sample: Arc<HostSample>) -> Changed {
    state.host_counters.dropped_samples = state
        .host_counters
        .dropped_samples
        .saturating_add(u64::from(sample.dropped_since_last));
    if state.ui.paused {
        return Changed::NONE;
    }
    let clean = sanitize::sanitize_host(&sample);
    let stamp = if clean.at_ms > 0 {
        clean.at_ms
    } else {
        state.now
    };
    state.history.push(&clean);
    state.host_last_ok = Some(stamp);
    state.host_counters.consecutive_failures = 0;
    state.host_error_notice_shown = false;
    state.host_stale_notice_shown = false;
    state.host = clean;
    let host = state.host.clone();
    buffer_host_feed(state, &host, stamp);
    Changed::REDRAW
}

/// A failed refresh keeps the previous values on screen. Only the first
/// failure of a streak raises a notice.
fn apply_host_error(state: &mut AppState, error: HostError) -> Changed {
    state.host_counters.failed_samples = state.host_counters.failed_samples.saturating_add(1);
    state.host_counters.consecutive_failures =
        state.host_counters.consecutive_failures.saturating_add(1);
    if !state.host_error_notice_shown {
        state.host_error_notice_shown = true;
        state.notify(sanitize::sanitize_text(&error.to_string()), Severity::Warn);
        Changed::REDRAW
    } else {
        Changed::NONE
    }
}

/// Runs `f` with the replay player temporarily moved out of the state, so the
/// player and the rest of the state can be borrowed at the same time.
pub(crate) fn with_replay<R>(
    state: &mut AppState,
    f: impl FnOnce(&mut Player, &mut AppState) -> R,
) -> Option<R> {
    let mut player = state.replay.take()?;
    let result = f(&mut player, state);
    state.replay = Some(player);
    Some(result)
}

fn playback_tick(state: &mut AppState, dt: u64) -> bool {
    let paused = state.ui.paused;
    with_replay(state, |player, state| {
        let step = player.advance(dt);
        if paused {
            // Display is frozen: due events are skipped and the view is rebuilt on resume.
            return false;
        }
        for event in &player.events()[step.range.clone()] {
            apply_snapshot(state, &event.snapshot);
        }
        step.moved
    })
    .unwrap_or(false)
}

/// Demo mode starts at the first script event; monitor mode has nothing to load.
pub fn rebuild_from_replay_if_demo(state: &mut AppState) {
    if state.replay.is_some() {
        // Apply the t=0 events before the first frame, so the demo never starts blank.
        with_replay(state, |player, _| {
            player.advance(0);
        });
        rebuild_from_replay(state);
    }
}

/// Rebuilds host history, logs and findings from the start of the script up to the playhead.
/// Diagnostics re-derive from the replayed samples (engine state resets,
/// then the same snapshots feed it again up to the playhead).
pub(crate) fn rebuild_from_replay(state: &mut AppState) {
    with_replay(state, |player, state| {
        state.history = HostHistory::new();
        state.host_last_ok = None;
        state.host_counters = super::state::DropCounters::default();
        state.logs.clear();
        state.diag.reset();
        state.diag_pending_events.clear();
        state.diag_host_pending.clear();
        state.diag_container_pending.clear();
        match player.current_index() {
            Some(last) => {
                for event in &player.events()[..=last] {
                    apply_snapshot(state, &event.snapshot);
                }
            }
            None => state.containers.reconcile(Vec::new()),
        }
    });
}

/// Applies one absolute snapshot. Every string from the script is sanitized here.
/// Snapshot-carried findings are ignored: the diagnostics engine derives
/// findings from the same samples/events through the reducer (Phase 05).
pub(crate) fn apply_snapshot(state: &mut AppState, snapshot: &Snapshot) {
    state.host = sanitize::sanitize_host(&snapshot.host);
    state.history.push(&snapshot.host);
    let stamp = if snapshot.host.at_ms > 0 {
        state.host_last_ok = Some(snapshot.host.at_ms);
        snapshot.host.at_ms
    } else {
        state.now
    };
    state.containers.reconcile(
        snapshot
            .containers
            .iter()
            .map(sanitize::sanitize_row)
            .collect(),
    );
    for line in &snapshot.logs {
        // Ingestion boundary: the store sanitizes + truncates (demo path).
        state.logs.push_line(line.clone());
    }
    logs::recompute_visible(state);
    // Feed diagnostics with this snapshot's samples (sanitized rows/host).
    let host = state.host.clone();
    buffer_host_feed(state, &host, stamp);
    let rows: Vec<ContainerRow> = state.containers.all_rows().cloned().collect();
    for row in &rows {
        buffer_container_sample(state, row, stamp);
    }
}
