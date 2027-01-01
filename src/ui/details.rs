//! Details, logs and diagnostics panels. All text from outside the app has
//! already been sanitized by the reducer.

use ratatui::{
    Frame,
    layout::Rect,
    text::{Line, Span},
    widgets::{Paragraph, Wrap},
};

use super::{format, theme::Theme};
use crate::app::state::{AppState, ContainerRow, Panel};

pub fn render_details(frame: &mut Frame<'_>, area: Rect, state: &AppState, theme: &Theme) {
    if !super::non_empty(area) {
        return;
    }
    let focused = state.ui.focus == Panel::Details;
    let selected = state.containers.selected();
    let title = match selected {
        Some(row) => format!(" DETAILS - {} ", row.name),
        None => " DETAILS ".to_owned(),
    };
    let block = theme.panel(title, focused);
    let lines = match selected {
        Some(row) => detail_lines(row, theme),
        None => vec![Line::from("no container selected").style(theme.dim)],
    };
    frame.render_widget(
        Paragraph::new(lines).block(block).wrap(Wrap { trim: true }),
        area,
    );
}

fn detail_lines<'a>(row: &'a ContainerRow, theme: &Theme) -> Vec<Line<'a>> {
    let limit = match row.mem_limit {
        Some(limit) => format::bytes(limit),
        None => theme.glyphs.infinity.to_owned(),
    };
    let mem = match row.mem_used {
        Some(used) => format!("{} of {limit}", format::bytes(used)),
        None => "-".to_owned(),
    };
    let exit = match row.exit_code {
        Some(code) if row.oom_killed => format!("exit {code} (oom-killed)"),
        Some(code) => format!("exit {code}"),
        None => "-".to_owned(),
    };
    vec![
        Line::from(format!("id {}   image {}", row.id.0, row.image)),
        Line::from(format!(
            "state {}   health {}",
            row.state.label(),
            row.health.label()
        )),
        Line::from(format!("cpu {}   mem {mem}", format::percent(row.cpu_pct))),
        Line::from(format!(
            "restarts {}   uptime {}   {exit}",
            row.restarts,
            format::duration_ms(row.uptime_ms)
        )),
    ]
}

pub fn render_logs(frame: &mut Frame<'_>, area: Rect, state: &AppState, theme: &Theme) {
    if !super::non_empty(area) {
        return;
    }
    let focused = state.ui.focus == Panel::Logs;
    let selected = state.containers.selected();
    let paused = if state.ui.paused { " [paused]" } else { "" };
    let title = match selected {
        Some(row) => format!(" LOGS - {}{paused} ", row.name),
        None => format!(" LOGS{paused} "),
    };
    let block = theme.panel(title, focused);
    let inner_height = usize::from(area.height.saturating_sub(2));

    let lines: Vec<Line<'_>> = match selected {
        Some(row) => {
            let all: Vec<_> = state.logs.for_container(&row.id).collect();
            let end = all.len().saturating_sub(state.ui.log_scroll);
            let start = end.saturating_sub(inner_height);
            all[start..end]
                .iter()
                .map(|line| {
                    let (_, word, style) = theme.severity(line.severity);
                    Line::from(vec![
                        Span::raw(format!("{} {:<4} ", format::clock_mmss(line.t_ms), word)),
                        Span::styled(line.text.to_string(), style),
                    ])
                })
                .collect()
        }
        None => vec![Line::from("no container selected").style(theme.dim)],
    };
    frame.render_widget(Paragraph::new(lines).block(block), area);
}

pub fn render_diagnostics(frame: &mut Frame<'_>, area: Rect, state: &AppState, theme: &Theme) {
    if !super::non_empty(area) {
        return;
    }
    let focused = state.ui.focus == Panel::Diagnostics;
    let block = theme.panel(format!(" DIAGNOSTICS ({}) ", state.findings.len()), focused);
    let inner_height = usize::from(area.height.saturating_sub(2));
    let lines: Vec<Line<'_>> = if state.findings.is_empty() {
        vec![Line::from("no open findings").style(theme.dim)]
    } else {
        state
            .findings
            .iter()
            .take(inner_height.max(1))
            .map(|finding| {
                let (glyph, word, style) = theme.severity(finding.severity);
                Line::from(vec![
                    Span::styled(format!("{glyph} {word:<4} "), style),
                    Span::raw(format!(
                        "{} {}: {}",
                        finding.id, finding.subject, finding.evidence
                    )),
                ])
            })
            .collect()
    };
    frame.render_widget(Paragraph::new(lines).block(block), area);
}
