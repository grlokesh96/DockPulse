//! The reducer. `update` is the only place that mutates `AppState`, and it never
//! performs I/O or awaits. Producers only send `AppEvent`s.

pub mod containers;
pub mod engine;
pub mod overlays;
pub mod ui;

use std::sync::Arc;

use super::{
    event::{AppEvent, Changed},
    state::{AppState, FINDING_CAP, NOTICE_TTL_MS, Overlay, Severity},
};
use crate::{
    cli::Mode,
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
    match event {
        AppEvent::Tick(now) => tick(state, now),
        AppEvent::Input(key) => match keys::action_for(key, context(state)) {
            Some(action) => dispatch(state, action),
            None => Changed::NONE,
        },
        AppEvent::Resize(_, _) => Changed::REDRAW,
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
        AppEvent::Shutdown => {
            state.quit = true;
            Changed::NONE
        }
    }
}

pub(crate) fn context(state: &AppState) -> Context {
    Context {
        overlay: state.ui.overlay.is_some(),
        filter_input: state.ui.filter_input.is_some(),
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
        Action::Enter => {
            if state.ui.filter_input.is_some() {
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
        Action::TextInput(c) => containers::text_input(state, c),
        Action::Backspace => containers::backspace(state),
        Action::ToggleStopped => containers::toggle_stopped(state),
        Action::ClearFilters => containers::clear_filters(state),
        Action::SeekBy(ms) => ui::seek_by(state, ms),
        Action::TogglePlayback => ui::toggle_playback(state),
        Action::Faster => ui::speed(state, true),
        Action::Slower => ui::speed(state, false),
        Action::ResetSpeed => ui::reset_speed(state),
    }
}

fn escape(state: &mut AppState) -> Changed {
    if state.ui.overlay.is_some() {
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
    Changed { redraw }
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
pub(crate) fn rebuild_from_replay(state: &mut AppState) {
    with_replay(state, |player, state| {
        state.history = HostHistory::new();
        state.host_last_ok = None;
        state.host_counters = super::state::DropCounters::default();
        state.logs.clear();
        state.findings.clear();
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
pub(crate) fn apply_snapshot(state: &mut AppState, snapshot: &Snapshot) {
    state.host = sanitize::sanitize_host(&snapshot.host);
    state.history.push(&snapshot.host);
    if snapshot.host.at_ms > 0 {
        state.host_last_ok = Some(snapshot.host.at_ms);
    }
    state.containers.reconcile(
        snapshot
            .containers
            .iter()
            .map(sanitize::sanitize_row)
            .collect(),
    );
    for line in &snapshot.logs {
        state.logs.push(sanitize::sanitize_line(line));
    }
    state.findings = snapshot
        .findings
        .iter()
        .take(FINDING_CAP)
        .map(sanitize::sanitize_finding)
        .collect();
}
