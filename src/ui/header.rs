use ratatui::{
    Frame,
    layout::Rect,
    text::{Line, Span},
    widgets::Paragraph,
};

use super::{format, theme::Theme};
use crate::app::state::{AppState, EngineStatus};

pub fn render(frame: &mut Frame<'_>, area: Rect, state: &AppState, theme: &Theme) {
    if !super::non_empty(area) {
        return;
    }
    let engine = match state.engine {
        EngineStatus::NotConnected => "engine: not connected",
        EngineStatus::Scripted => "source: scripted",
    };
    let mut spans = vec![
        Span::styled(" DockPulse ", theme.header),
        Span::styled(state.mode.label(), theme.accent),
        Span::raw(" | "),
        Span::raw(engine),
    ];
    if let (Some(os), Some(kernel)) = (&state.host.os, &state.host.kernel) {
        spans.push(Span::raw(" | "));
        spans.push(Span::raw(format!("{os} {kernel}")));
    } else if let Some(os) = &state.host.os {
        spans.push(Span::raw(" | "));
        spans.push(Span::raw(format!("{os}")));
    }
    if let Some(player) = &state.replay {
        spans.push(Span::raw(" | "));
        spans.push(Span::styled(
            format!(
                "replay {} / {} {}",
                format::clock_mmss(player.head_ms()),
                format::clock_mmss(player.duration_ms()),
                player.speed().label()
            ),
            theme.accent,
        ));
    }
    if state.ui.paused {
        spans.push(Span::styled(" | PAUSED", theme.warn));
    }
    spans.push(Span::raw(format!(" | theme {}", state.ui.theme.label())));
    frame.render_widget(Paragraph::new(Line::from(spans)).style(theme.header), area);
}
