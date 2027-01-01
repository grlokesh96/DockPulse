//! Diagnostics panel (Phase 05): open findings with rule id, severity,
//! observed/suspected label, and a single-line evidence snippet. Expanded
//! mode (`E`) adds the investigation hint and timestamps. The bottom strip
//! shows the worst-open summary when the panel is not focused.

use ratatui::{
    Frame,
    layout::Rect,
    style::Style,
    text::{Line, Span},
    widgets::Paragraph,
};

use super::theme::Theme;
use crate::{
    app::state::{AppState, Panel},
    diag::{Finding, Severity, Subject},
};

/// Maps engine severity to (glyph, word, style). Glyphs survive no-color
/// themes; only the colour/style changes.
pub fn severity_parts(theme: &Theme, severity: Severity) -> (&'static str, &'static str, Style) {
    match severity {
        Severity::Crit => (theme.glyphs.crit, "CRIT", theme.crit),
        Severity::Warn => (theme.glyphs.warn, "WARN", theme.warn),
        Severity::Info => (theme.glyphs.info, "INFO", theme.info),
    }
}

/// Display label for a finding subject: container name when the row is
/// known, otherwise the stable `id12`; `host` and mount points verbatim.
pub fn subject_label(state: &AppState, subject: &Subject) -> String {
    match subject {
        Subject::Host => "host".to_owned(),
        Subject::Mount(point) => point.to_string(),
        Subject::Container(id) => state
            .containers
            .get(id)
            .map_or_else(|| crate::engine::short_id(id), |row| row.name.to_string()),
    }
}

fn finding_lines(finding: &Finding, state: &AppState, theme: &Theme) -> Vec<Line<'static>> {
    let (glyph, word, style) = severity_parts(theme, finding.severity);
    let label = subject_label(state, &finding.subject);
    let mut lines = vec![Line::from(vec![
        Span::styled(format!("{glyph} {word:<4} "), style),
        Span::styled(format!("{} ", finding.rule.code()), theme.header),
        Span::raw(format!(
            "{} [{}] {}",
            finding.title,
            finding.observedness.label(),
            label
        )),
    ])];
    let snippet = finding.evidence.snippet();
    if !snippet.is_empty() {
        lines.push(Line::from(Span::raw(format!("  {snippet}"))));
    }
    if state.ui.diag_expanded {
        lines.push(Line::from(Span::styled(
            format!("  hint: {}", finding.rule.hint()),
            theme.dim,
        )));
        lines.push(Line::from(Span::styled(
            format!(
                "  first {} last {} occurrences {}",
                finding.first_seen_ms, finding.last_seen_ms, finding.occurrences
            ),
            theme.dim,
        )));
    }
    lines
}

/// Full diagnostics panel (replaces the table area when focused).
pub fn render(frame: &mut Frame<'_>, area: Rect, state: &AppState, theme: &Theme) {
    if !super::non_empty(area) {
        return;
    }
    let open = state.diag.open_findings();
    let focused = state.ui.focus == Panel::Diagnostics;
    let block = theme.panel(format!(" DIAGNOSTICS ({}) ", open.len()), focused);
    let inner_height = usize::from(area.height.saturating_sub(2)).max(1);
    let lines: Vec<Line<'_>> = if open.is_empty() {
        vec![Line::from("no open findings").style(theme.dim)]
    } else {
        let mut all: Vec<Line<'static>> = Vec::new();
        for finding in &open {
            all.extend(finding_lines(finding, state, theme));
        }
        let skip = state.ui.diag_scroll.min(all.len());
        all.into_iter()
            .skip(skip)
            .take(inner_height)
            .collect::<Vec<Line<'static>>>()
            .into_iter()
            .map(Line::from)
            .collect()
    };
    frame.render_widget(Paragraph::new(lines).block(block), area);
}

/// Bottom strip summary (height-3 area): count plus the worst finding.
pub fn render_strip(frame: &mut Frame<'_>, area: Rect, state: &AppState, theme: &Theme) {
    if !super::non_empty(area) {
        return;
    }
    let open = state.diag.open_findings();
    let focused = state.ui.focus == Panel::Diagnostics;
    let block = theme.panel(format!(" DIAGNOSTICS ({}) ", open.len()), focused);
    let lines: Vec<Line<'_>> = match open.first() {
        None => vec![Line::from("no open findings").style(theme.dim)],
        Some(worst) => {
            let (glyph, word, style) = severity_parts(theme, worst.severity);
            let label = subject_label(state, &worst.subject);
            let snippet = worst.evidence.snippet();
            vec![Line::from(vec![
                Span::styled(format!("{glyph} {word:<4} "), style),
                Span::raw(format!(
                    "{} {} {}: {}",
                    worst.rule.code(),
                    label,
                    worst.title,
                    snippet
                )),
            ])]
        }
    };
    frame.render_widget(Paragraph::new(lines).block(block), area);
}
