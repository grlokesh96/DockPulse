//! Focus, pause, theme and playback reducers.

use super::{rebuild_from_replay, with_replay};
use crate::{
    app::{
        event::Changed,
        state::{AppState, Overlay, Panel, Severity},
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
    let total = super::logs::effective_visible_len(state);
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

/// Mouse support (opt-in via `--mouse`; never required). Clicking the
/// containers table selects the clicked row and focuses the panel;
/// the wheel moves the table selection or scrolls the log view.
pub fn mouse(state: &mut AppState, event: crossterm::event::MouseEvent) -> Changed {
    use crossterm::event::{MouseButton, MouseEventKind};
    match event.kind {
        MouseEventKind::Down(MouseButton::Left) => click(state, event.column, event.row),
        MouseEventKind::ScrollDown => wheel(state, true),
        MouseEventKind::ScrollUp => wheel(state, false),
        _ => Changed::NONE,
    }
}

fn click(state: &mut AppState, column: u16, row: u16) -> Changed {
    if state.ui.overlay.is_some() {
        return Changed::NONE;
    }
    let spec = crate::ui::layout::select(state.ui.width, state.ui.height);
    let area = spec.areas.table;
    let inside = column >= area.x
        && column < area.x.saturating_add(area.width)
        && row >= area.y
        && row < area.y.saturating_add(area.height);
    if !inside {
        return Changed::NONE;
    }
    match crate::ui::table::row_index_at(state, area, row) {
        Some(idx) => {
            state.containers.select_visible_index(idx);
            focus(state, Panel::Containers)
        }
        None => Changed::NONE,
    }
}

fn wheel(state: &mut AppState, down: bool) -> Changed {
    let action = if down { Action::Down } else { Action::Up };
    match state.ui.focus {
        Panel::Logs => scroll_logs(state, action),
        Panel::Containers => super::containers::navigate(state, action),
        _ => Changed::NONE,
    }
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

/// Opens (or closes) the replay scrubber overlay at the playhead.
pub fn toggle_scrubber(state: &mut AppState) -> Changed {
    if matches!(state.ui.overlay, Some(Overlay::Scrubber { .. })) {
        state.ui.overlay = None;
        return Changed::REDRAW;
    }
    let head = with_replay(state, |player, _| player.head_ms());
    match head {
        Some(head) => {
            state.ui.overlay = Some(Overlay::Scrubber { pos_ms: head });
            Changed::REDRAW
        }
        None => Changed::NONE,
    }
}

/// Moves the scrubber draft position (not the playhead).
pub fn scrub_by(state: &mut AppState, delta_ms: i64) -> Changed {
    let duration = with_replay(state, |player, _| player.duration_ms())
        .unwrap_or(0);
    if let Some(Overlay::Scrubber { pos_ms }) = &mut state.ui.overlay {
        let moved = if delta_ms >= 0 {
            pos_ms.saturating_add(delta_ms as u64)
        } else {
            pos_ms.saturating_sub(delta_ms.unsigned_abs())
        };
        *pos_ms = moved.min(duration);
        Changed::REDRAW
    } else {
        Changed::NONE
    }
}

/// Jumps the playhead to the scrubber position and closes the overlay.
pub fn scrub_jump(state: &mut AppState) -> Changed {
    let pos = match state.ui.overlay {
        Some(Overlay::Scrubber { pos_ms }) => pos_ms,
        _ => return Changed::NONE,
    };
    state.ui.overlay = None;
    with_replay(state, |player, _| player.seek_to(pos));
    rebuild_from_replay(state);
    Changed::REDRAW
}

/// Jumps to the next finding after the playhead (recorded incidents
/// first, then the derived diagnostics timeline) and focuses the
/// incidents panel.
pub fn next_finding(state: &mut AppState) -> Changed {
    let mut target: Option<u64> = None;
    with_replay(state, |player, _| {
        let head = player.head_ms();
        target = player
            .incidents()
            .iter()
            .map(|i| i.t_ms)
            .filter(|t| *t > head)
            .min();
    });
    if target.is_none() {
        // Derived timeline stamps share the playhead's relative tick
        // domain in replay (feeds are stamped with envelope t_ms).
        let head = with_replay(state, |player, _| player.head_ms()).unwrap_or(0);
        target = state
            .diag
            .timeline()
            .iter()
            .filter(|e| e.kind == crate::diag::TimelineKind::Opened)
            .map(|e| e.at_ms)
            .filter(|t| *t > head)
            .min();
    }
    match target {
        Some(t) => {
            with_replay(state, |player, _| player.seek_to(t));
            rebuild_from_replay(state);
            let _ = focus(state, Panel::Incidents);
            Changed::REDRAW
        }
        None => {
            state.notify("no later finding in this replay", Severity::Info);
            Changed::REDRAW
        }
    }
}
