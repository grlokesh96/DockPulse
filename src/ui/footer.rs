use ratatui::{Frame, layout::Rect, text::Line, widgets::Paragraph};

use super::theme::Theme;
use crate::app::state::{AppState, Overlay};

/// Context-sensitive hints: filter prompt, overlay, replay, or the default table.
pub fn hints(state: &AppState) -> &'static str {
    if state.ui.filter_input.is_some() {
        "type to filter | Enter keep | Esc cancel"
    } else if matches!(state.ui.overlay, Some(Overlay::Scrubber { .. })) {
        "Left/Right move | Shift +-60s | Enter jump | Esc cancel"
    } else if state.ui.overlay.is_some() {
        "j/k scroll | Esc/q/? close"
    } else if state.replay.is_some() {
        "Space play | Left/Right seek | ,/. speed | 0 1x | t scrub | ? help | q quit"
    } else {
        "q quit | ? help | / filter | s sort | Tab focus | P pause | t theme"
    }
}

pub fn render(frame: &mut Frame<'_>, area: Rect, state: &AppState, theme: &Theme) {
    if !super::non_empty(area) {
        return;
    }
    frame.render_widget(
        Paragraph::new(Line::from(hints(state))).style(theme.dim),
        area,
    );
}
