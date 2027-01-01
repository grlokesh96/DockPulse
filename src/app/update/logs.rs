//! Log-stream reducer: generation-guarded batches, stream target sync
//! (selection/pin → start/stop effects), search navigation, and the
//! precomputed visible-index cache the panel renders from.

use crate::{
    app::{
        event::{Changed, Effect},
        state::{AppState, ContainerId, Panel},
    },
    cli::Mode,
    engine::LogStreamKind,
    logs::{LogBatch, LogEndReason, LogStreamStatus, StreamKey},
};

/// The container whose lines the panel shows: pinned first, then the active
/// stream, then the table selection (demo/shared-store views).
pub fn view_container(state: &AppState) -> Option<ContainerId> {
    state
        .log_pinned
        .clone()
        .or_else(|| state.log_key.as_ref().map(|key| key.id.clone()))
        .or_else(|| state.containers.selected().map(|row| row.id.clone()))
}

/// Recomputes visible indices after store/filter/target changes and clamps
/// scroll state. Called on change only — never per frame.
pub fn recompute_visible(state: &mut AppState) {
    let view = view_container(state);
    state.log_visible = state.logs.visible_indices(view.as_ref(), &state.log_filter);
    let len = effective_visible_len(state);
    if len == 0 {
        state.ui.log_scroll = 0;
        state.ui.log_match_pos = 0;
    } else {
        state.ui.log_scroll = state.ui.log_scroll.min(len - 1);
        state.ui.log_match_pos = state.ui.log_match_pos.min(len - 1);
    }
}

/// Lines the panel may render: while frozen, only the lines visible at
/// freeze time (the stream keeps buffering behind them).
pub fn effective_visible_len(state: &AppState) -> usize {
    if state.ui.log_frozen {
        state.log_visible.len().min(state.ui.log_frozen_len)
    } else {
        state.log_visible.len()
    }
}

/// Desired stream target `(id, epoch)`: pinned container wins; otherwise the
/// selected container while the logs panel is focused. No stream in demo
/// mode or while the engine is not connected.
fn desired_target(state: &AppState) -> Option<(ContainerId, u32)> {
    if state.mode != Mode::Monitor || !state.engine_health.state.is_connected() {
        return None;
    }
    let id = match &state.log_pinned {
        Some(id) if state.containers.get(id).is_some() => id.clone(),
        _ => {
            if state.ui.focus != Panel::Logs {
                return None;
            }
            state.containers.selected()?.id.clone()
        }
    };
    Some((id, state.engine_health.epoch))
}

/// Syncs `log_key` with the desired target after every update. On a change:
/// clears the store, bumps the generation (late batches from the previous
/// stream are then discarded), and queues Start/Stop effects. A key whose
/// stream ended naturally is kept, so `Finished` never restart-loops; only
/// a target/epoch change starts a new stream.
pub fn sync_log_target(state: &mut AppState, effects: &mut Vec<Effect>) -> bool {
    let desired = desired_target(state);
    let current = state
        .log_key
        .as_ref()
        .map(|key| (key.id.clone(), key.epoch));
    if desired == current {
        return false;
    }
    state.logs.clear();
    state.log_visible.clear();
    state.ui.log_scroll = 0;
    state.ui.log_match_pos = 0;
    match desired {
        Some((id, epoch)) => {
            state.stream_gen = state.stream_gen.saturating_add(1);
            let key = StreamKey {
                id,
                epoch,
                generation: state.stream_gen,
            };
            state.log_key = Some(key.clone());
            state.log_status = LogStreamStatus::Streaming;
            effects.push(Effect::StartLogs(key));
        }
        None => {
            if let Some(old) = state.log_key.take() {
                effects.push(Effect::StopLogs(old));
            }
            state.log_status = LogStreamStatus::Idle;
        }
    }
    true
}

/// Applies one producer batch if its generation is current.
pub fn apply_log_batch(state: &mut AppState, batch: LogBatch) -> Changed {
    if state.mode == Mode::Demo {
        return Changed::NONE;
    }
    let Some(key) = state.log_key.clone() else {
        return Changed::NONE;
    };
    if batch.key != key {
        return Changed::NONE; // late batch from a previous stream
    }
    state.logs.push_batch(batch);
    recompute_visible(state);
    Changed::REDRAW
}

/// Records a stream end for the current key. Stale ends (previous key) are
/// dropped. The key is retained so sync does not restart a finished stream.
pub fn apply_log_ended(state: &mut AppState, key: StreamKey, reason: LogEndReason) -> Changed {
    if state.log_key.as_ref() != Some(&key) {
        return Changed::NONE;
    }
    state.log_status = LogStreamStatus::Ended(reason);
    use crate::app::state::Severity;
    match reason {
        LogEndReason::Disconnected => {
            state.notify("log stream disconnected", Severity::Warn);
        }
        LogEndReason::Failed => {
            state.notify("log stream failed to start", Severity::Warn);
        }
        _ => {}
    }
    Changed::REDRAW
}

pub fn toggle_pin(state: &mut AppState) -> Changed {
    if state.log_pinned.is_some() {
        state.log_pinned = None;
        state.notify(
            "logs follow selection while the panel is focused",
            crate::app::state::Severity::Info,
        );
    } else if let Some(id) = view_container(state) {
        state.log_pinned = Some(id);
        state.notify(
            "log view pinned: selection changes will not switch streams",
            crate::app::state::Severity::Info,
        );
    }
    Changed::REDRAW
}

pub fn toggle_wrap(state: &mut AppState) -> Changed {
    state.ui.log_wrap = !state.ui.log_wrap;
    Changed::REDRAW
}

pub fn toggle_timestamps(state: &mut AppState) -> Changed {
    state.ui.log_show_ts = !state.ui.log_show_ts;
    Changed::REDRAW
}

pub fn toggle_frozen(state: &mut AppState) -> Changed {
    state.ui.log_frozen = !state.ui.log_frozen;
    if state.ui.log_frozen {
        state.ui.log_frozen_len = state.log_visible.len();
    }
    Changed::REDRAW
}

pub fn toggle_stream(state: &mut AppState, kind: LogStreamKind) -> Changed {
    match kind {
        LogStreamKind::Stdout => state.log_filter.show_stdout = !state.log_filter.show_stdout,
        LogStreamKind::Stderr => state.log_filter.show_stderr = !state.log_filter.show_stderr,
    }
    state.ui.log_match_pos = 0;
    recompute_visible(state);
    Changed::REDRAW
}

pub fn start_search(state: &mut AppState) -> Changed {
    state.ui.log_query_before_input = state.log_filter.query().to_owned();
    state.ui.log_search_input = Some(state.log_filter.query().to_owned());
    Changed::REDRAW
}

pub fn search_text_input(state: &mut AppState, c: char) -> Changed {
    let Some(input) = state.ui.log_search_input.as_mut() else {
        return Changed::NONE;
    };
    if input.chars().count() >= 128 {
        return Changed::NONE;
    }
    input.push(c);
    let query = input.clone();
    state.log_filter.set_query(&query);
    state.ui.log_match_pos = 0;
    recompute_visible(state);
    Changed::REDRAW
}

pub fn search_backspace(state: &mut AppState) -> Changed {
    let Some(input) = state.ui.log_search_input.as_mut() else {
        return Changed::NONE;
    };
    input.pop();
    let query = input.clone();
    state.log_filter.set_query(&query);
    state.ui.log_match_pos = 0;
    recompute_visible(state);
    Changed::REDRAW
}

pub fn submit_search(state: &mut AppState) -> Changed {
    state.ui.log_search_input = None;
    Changed::REDRAW
}

pub fn cancel_search(state: &mut AppState) -> Changed {
    if state.ui.log_search_input.is_none() {
        return Changed::NONE;
    }
    state.ui.log_search_input = None;
    let before = state.ui.log_query_before_input.clone();
    state.log_filter.set_query(&before);
    state.ui.log_match_pos = 0;
    recompute_visible(state);
    Changed::REDRAW
}

/// Moves to the next/previous matched line (all visible lines match when a
/// query is active, so this walks the visible list).
pub fn step_match(state: &mut AppState, forward: bool) -> Changed {
    let len = state.log_visible.len();
    if len == 0 || !state.log_filter.has_query() {
        return Changed::NONE;
    }
    let pos = if forward {
        (state.ui.log_match_pos + 1).min(len - 1)
    } else {
        state.ui.log_match_pos.saturating_sub(1)
    };
    state.ui.log_match_pos = pos;
    state.ui.log_scroll = len - 1 - pos;
    Changed::REDRAW
}
