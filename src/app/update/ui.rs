//! Focus, pause, theme and playback reducers.

use super::{rebuild_from_replay, with_replay};
use crate::{
    app::{
        event::Changed,
        state::{AppState, Panel, Severity},
    },
    ui::keys::Action,
};

pub fn focus(state: &mut AppState, panel: Panel) -> Changed {
    state.ui.focus = panel;
    Changed::REDRAW
}

/// Display pause: values freeze, input stays live. Resuming rebuilds the view.
pub fn toggle_pause(state: &mut AppState) -> Changed {
    state.ui.paused = !state.ui.paused;
    if state.ui.paused {
        state.notify(
            "display paused: values frozen, keys stay live",
            Severity::Warn,
        );
    } else {
        rebuild_from_replay(state);
        state.notify("display resumed", Severity::Ok);
    }
    Changed::REDRAW
}

pub fn cycle_theme(state: &mut AppState) -> Changed {
    state.ui.theme = state.ui.theme.next();
    let label = state.ui.theme.label();
    state.notify(format!("theme: {label}"), Severity::Info);
    Changed::REDRAW
}

pub fn scroll_logs(state: &mut AppState, action: Action) -> Changed {
    let total = state
        .containers
        .selected()
        .map_or(0, |row| state.logs.for_container(&row.id).count());
    let scroll = &mut state.ui.log_scroll;
    *scroll = match action {
        Action::Up => (*scroll + 1).min(total),
        Action::Down => scroll.saturating_sub(1),
        Action::PageUp => (*scroll + super::containers::PAGE).min(total),
        Action::PageDown => scroll.saturating_sub(super::containers::PAGE),
        Action::Top => total,
        Action::Bottom => 0,
        _ => *scroll,
    };
    Changed::REDRAW
}

pub fn seek_by(state: &mut AppState, delta_ms: i64) -> Changed {
    with_replay(state, |player, _| player.seek_by(delta_ms));
    rebuild_from_replay(state);
    Changed::REDRAW
}

pub fn seek_edge(state: &mut AppState, to_end: bool) -> Changed {
    with_replay(state, |player, _| {
        let target = if to_end { player.duration_ms() } else { 0 };
        player.seek_to(target);
    });
    rebuild_from_replay(state);
    Changed::REDRAW
}

pub fn toggle_playback(state: &mut AppState) -> Changed {
    with_replay(state, |player, _| player.toggle_play());
    rebuild_from_replay(state);
    Changed::REDRAW
}

pub fn speed(state: &mut AppState, faster: bool) -> Changed {
    with_replay(state, |player, _| {
        if faster {
            player.faster();
        } else {
            player.slower();
        }
    });
    Changed::REDRAW
}

pub fn reset_speed(state: &mut AppState) -> Changed {
    with_replay(state, |player, _| player.reset_speed());
    Changed::REDRAW
}
