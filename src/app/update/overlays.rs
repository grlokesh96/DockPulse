//! Help overlay reducers.

use crate::{
    app::{
        event::Changed,
        state::{AppState, Overlay},
    },
    ui::keys::Action,
};

pub fn toggle_help(state: &mut AppState) -> Changed {
    state.ui.overlay = match state.ui.overlay {
        Some(Overlay::Help { .. }) => None,
        Some(other) => Some(other),
        None => Some(Overlay::Help { scroll: 0 }),
    };
    Changed::REDRAW
}

/// Scroll position is clamped by the renderer, which knows the visible height.
pub fn scroll_help(state: &mut AppState, action: Action) -> Changed {
    let Some(Overlay::Help { scroll }) = state.ui.overlay else {
        return Changed::NONE;
    };
    let next = match action {
        Action::Down => scroll.saturating_add(1),
        Action::Up => scroll.saturating_sub(1),
        Action::PageDown => scroll.saturating_add(10),
        Action::PageUp => scroll.saturating_sub(10),
        Action::Top => 0,
        Action::Bottom => u16::MAX,
        _ => scroll,
    };
    state.ui.overlay = Some(Overlay::Help { scroll: next });
    Changed::REDRAW
}
