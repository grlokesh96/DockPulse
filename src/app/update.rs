//! The reducer. `update` is the only place that mutates `AppState`, and it never
//! performs I/O or awaits. Producers only send `AppEvent`s.

pub mod containers;
pub mod overlays;
pub mod ui;

use super::{
    event::{AppEvent, Changed},
    state::{AppState, FINDING_CAP, NOTICE_TTL_MS, Overlay},
};
use crate::{
    metrics::history::HostHistory,
    replay::{Player, Snapshot},
    sanitize,
    ui::keys::{self, Action, Context},
};

pub fn update(state: &mut AppState, event: AppEvent) -> Changed {
    match event {
        AppEvent::Tick(now) => tick(state, now),
        AppEvent::Input(key) => match keys::action_for(key, context(state)) {
            Some(action) => dispatch(state, action),
            None => Changed::NONE,
        },
        AppEvent::Resize(_, _) => Changed::REDRAW,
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

    redraw |= playback_tick(state, dt);
    Changed { redraw }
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
    state.host = snapshot.host.clone();
    state.history.push(&snapshot.host);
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
