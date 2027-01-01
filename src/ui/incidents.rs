//! Incident timeline (Phase 05): every finding open/escalation/resolution
//! in time order. Resolved findings leave the diagnostics panel but stay
//! here. Bounded retention lives in the engine (`diag.timeline_max`).

use ratatui::{
    Frame,
    layout::Rect,
    text::{Line, Span},
    widgets::Paragraph,
};

use super::{diagnostics::severity_parts, theme::Theme};
use crate::{
    app::state::{AppState, Panel},
    diag::{TimelineEntry, TimelineKind},
};

fn clock(ms: u64) -> String {
    let total_s = ms / 1000;
    let h = total_s / 3600;
    let m = (total_s % 3600) / 60;
    let s = total_s % 60;
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m:02}:{s:02}")
    }
}

fn entry_line(entry: &TimelineEntry, theme: &Theme) -> Line<'static> {
    let kind = match entry.kind {
        TimelineKind::Opened => "opened",
        TimelineKind::Escalated => "escalated",
        TimelineKind::Resolved => "resolved",
    };
    let (glyph, word, style) = match entry.severity {
        Some(sev) => severity_parts(theme, sev),
        None => (theme.glyphs.info, "INFO", theme.info),
    };
    let label = &*entry.subject_label;
    let mut spans = vec![
        Span::styled(format!("{} ", clock(entry.at_ms)), theme.dim),
        Span::styled(format!("{glyph} {word:<4} "), style),
        Span::styled(format!("{} ", entry.rule.code()), theme.header),
        Span::raw(format!("{label} {kind}: {}", entry.title)),
    ];
    if entry.kind == TimelineKind::Resolved {
        for span in &mut spans[3..] {
            span.style = theme.dim;
        }
    }
    Line::from(spans)
}

/// Full incident-timeline panel (replaces the table area when focused).
/// Bottom-anchored: the newest entries are visible unless scrolled up.
pub fn render(frame: &mut Frame<'_>, area: Rect, state: &AppState, theme: &Theme) {
    if !super::non_empty(area) {
        return;
    }
    let focused = state.ui.focus == Panel::Incidents;
    let timeline = state.diag.timeline();
    let block = theme.panel(format!(" INCIDENTS ({}) ", timeline.len()), focused);
    let inner_height = usize::from(area.height.saturating_sub(2)).max(1);
    let lines: Vec<Line<'_>> = if timeline.is_empty() {
        vec![Line::from("no incidents recorded").style(theme.dim)]
    } else {
        let total = timeline.len();
        let start = total
            .saturating_sub(inner_height)
            .saturating_sub(state.ui.incident_scroll);
        timeline
            .iter()
            .skip(start)
            .take(inner_height)
            .map(|entry| entry_line(entry, theme))
            .collect()
    };
    frame.render_widget(Paragraph::new(lines).block(block), area);
}
