use ratatui::{
    Frame,
    layout::Rect,
    text::{Line, Span},
    widgets::Paragraph,
};

use super::{format, theme::Theme};
use crate::{
    app::state::{AppState, EngineStatus},
    cli::Mode,
    engine::ConnectionState,
};

pub fn render(frame: &mut Frame<'_>, area: Rect, state: &AppState, theme: &Theme) {
    if !super::non_empty(area) {
        return;
    }
    let mut spans = vec![
        Span::styled(" DockPulse ", theme.header),
        Span::styled(state.mode.label(), theme.accent),
        Span::raw(" | "),
    ];
    if state.mode == Mode::Demo {
        spans.push(Span::raw(match state.engine {
            EngineStatus::NotConnected => "engine: not connected",
            EngineStatus::Scripted => "source: scripted",
        }));
    } else {
        let health = &state.engine_health;
        let (text, style) = match health.state {
            ConnectionState::Connected => (
                format!("engine: connected (epoch {})", health.epoch),
                Some(theme.ok),
            ),
            ConnectionState::Degraded => ("engine: degraded".to_owned(), Some(theme.warn)),
            ConnectionState::Connecting => ("engine: connecting".to_owned(), None),
            ConnectionState::Reconnecting => ("engine: reconnecting".to_owned(), Some(theme.warn)),
            ConnectionState::Disconnected => ("engine: disconnected".to_owned(), Some(theme.warn)),
            ConnectionState::Error => ("engine: error".to_owned(), Some(theme.warn)),
            ConnectionState::Incompatible => ("engine: incompatible".to_owned(), Some(theme.crit)),
            ConnectionState::Disabled => ("engine: disabled".to_owned(), Some(theme.dim)),
        };
        match style {
            Some(style) => spans.push(Span::styled(text, style)),
            None => spans.push(Span::raw(text)),
        }
    }
    if let (Some(os), Some(kernel)) = (&state.host.os, &state.host.kernel) {
        spans.push(Span::raw(" | "));
        spans.push(Span::raw(format!("{os} {kernel}")));
    } else if let Some(os) = &state.host.os {
        spans.push(Span::raw(" | "));
        spans.push(Span::raw(format!("{os}")));
    }
    if let Some(status) = &state.recording {
        spans.push(Span::raw(" | "));
        spans.push(Span::styled(
            format!(
                "recording {} · {} · {} events",
                format::clock_mmss(status.elapsed_ms),
                format::bytes(status.bytes),
                status.events
            ),
            theme.accent,
        ));
        if status.dropped > 0 {
            spans.push(Span::styled(
                format!(" | dropped {}", status.dropped),
                theme.warn,
            ));
        }
    }
    if let Some(player) = &state.replay {
        spans.push(Span::raw(" | "));
        let state_label = match player.state() {
            crate::replay::PlayState::Playing => "playing",
            crate::replay::PlayState::Paused => "paused",
            crate::replay::PlayState::Ended => "ended",
        };
        spans.push(Span::styled(
            format!(
                "replay {} / {} {} {}",
                format::clock_mmss(player.head_ms()),
                format::clock_mmss(player.duration_ms()),
                player.speed().label(),
                state_label
            ),
            theme.accent,
        ));
        if state.mode == Mode::Replay {
            // Offline by construction: no engine exists in this mode.
            spans.push(Span::styled(" | offline", theme.dim));
        }
        if player.truncated() {
            spans.push(Span::styled(" | truncated", theme.warn));
        }
        if player.seq_gap_count() > 0 {
            spans.push(Span::styled(
                format!(" | gaps: {}", player.seq_gap_count()),
                theme.warn,
            ));
        }
        if let Some(err) = player.playback_error() {
            spans.push(Span::styled(format!(" | error: {err}"), theme.crit));
        }
    }
    if state.ui.paused {
        spans.push(Span::styled(" | PAUSED", theme.warn));
    }
    spans.push(Span::raw(format!(" | theme {}", state.ui.theme.label())));
    frame.render_widget(Paragraph::new(Line::from(spans)).style(theme.header), area);
}
