//! Logs panel: renders the precomputed visible lines for the viewed
//! container. Text is sanitized again at this rendering boundary (the store
//! holds ingest-sanitized text; this is defence in depth). Search matches
//! are highlighted with styled spans; stderr lines carry a glyph as well as
//! colour so severity never relies on colour alone.

use ratatui::{
    Frame,
    layout::Rect,
    text::{Line, Span},
    widgets::{Paragraph, Wrap},
};

use super::{format, theme::Theme};
use crate::{
    app::{
        state::{AppState, Panel},
        update::logs::view_container,
    },
    engine::{LogStreamKind, format_unix_ms},
    logs::{LogStreamStatus, sanitize},
};

pub fn render(frame: &mut Frame<'_>, area: Rect, state: &AppState, theme: &Theme) {
    if !super::non_empty(area) {
        return;
    }
    let focused = state.ui.focus == Panel::Logs;
    let view = view_container(state);
    let name = view
        .as_ref()
        .and_then(|id| state.containers.get(id))
        .map_or("", |row| row.name.as_ref());

    let mut title = match view {
        Some(_) if !name.is_empty() => format!(" LOGS - {name} "),
        Some(_) => " LOGS ".to_owned(),
        None => " LOGS ".to_owned(),
    };
    if state.ui.paused {
        title.push_str("[paused] ");
    }
    if state.ui.log_frozen {
        title.push_str("[frozen] ");
    }
    if state.log_pinned.is_some() {
        title.push_str("[pinned] ");
    }
    match state.log_status {
        LogStreamStatus::Streaming => title.push_str("[live] "),
        LogStreamStatus::Ended(reason) => {
            title.push_str(&format!("[ended: {}] ", reason.label()));
        }
        LogStreamStatus::Idle => {}
    }
    if let Some(input) = &state.ui.log_search_input {
        title.push_str(&format!("/ {input}_ "));
    } else if !state.log_filter.query().is_empty() {
        title.push_str(&format!("filter: {} ", state.log_filter.query()));
    }
    let dropped = state.logs.dropped();
    let decode_errors = state.logs.decode_errors();
    if dropped > 0 || decode_errors > 0 {
        title.push_str(&format!("dropped {dropped} decode_errors {decode_errors} "));
    }

    let block = theme.panel(title, focused);
    let inner_height = usize::from(area.height.saturating_sub(2));
    let visible = &state.log_visible;
    let query = state.log_filter.query().to_owned();

    // While frozen the window anchors to the freeze-time line count, so
    // newly streamed lines do not shift what the user is reading.
    let effective = if state.ui.log_frozen {
        visible.len().min(state.ui.log_frozen_len)
    } else {
        visible.len()
    };
    let lines: Vec<Line<'_>> = if effective == 0 {
        vec![Line::from(empty_message(state)).style(theme.dim)]
    } else {
        let end = effective.saturating_sub(state.ui.log_scroll);
        let start = end.saturating_sub(inner_height.max(1));
        visible[start..end]
            .iter()
            .filter_map(|&idx| state.logs.line_at(idx))
            .map(|line| {
                let text = sanitize::sanitize(&line.text).into_owned();
                let mut spans = vec![Span::raw(gutter(state, line, theme))];
                spans.extend(highlight_spans(&text, &query, theme));
                Line::from(spans)
            })
            .collect()
    };

    let mut paragraph = Paragraph::new(lines).block(block);
    if state.ui.log_wrap {
        paragraph = paragraph.wrap(Wrap { trim: false });
    }
    frame.render_widget(paragraph, area);
}

fn empty_message(state: &AppState) -> &'static str {
    if !state.log_filter.query().is_empty() || state.ui.log_search_input.is_some() {
        return "no lines match the log search";
    }
    match state.log_status {
        LogStreamStatus::Streaming => "waiting for log lines…",
        LogStreamStatus::Ended(_) => "stream ended — no log lines captured",
        LogStreamStatus::Idle => "no log lines — focus a container with l",
    }
}

fn gutter(state: &AppState, line: &crate::logs::LogLine, theme: &Theme) -> String {
    let stamp = match (state.ui.log_show_ts, line.source_ts) {
        (true, Some(ms)) => {
            let formatted = format_unix_ms(Some(ms));
            formatted
                .get(formatted.len().saturating_sub(8)..)
                .unwrap_or(&formatted)
                .to_owned()
        }
        _ => format::clock_mmss(line.at),
    };
    let marker = match line.stream {
        LogStreamKind::Stderr => format!("{} ", theme.glyphs.attention),
        LogStreamKind::Stdout => "  ".to_owned(),
    };
    format!("{stamp} {marker}")
}

/// Splits `text` into spans, styling case-insensitive query matches with
/// the selection style. Char-based matching keeps offsets valid for
/// arbitrary Unicode.
pub fn highlight_spans<'a>(text: &str, query_lower: &str, theme: &Theme) -> Vec<Span<'a>> {
    if query_lower.is_empty() {
        return vec![Span::raw(text.to_owned())];
    }
    let chars: Vec<char> = text.chars().collect();
    let byte_offsets: Vec<usize> = text.char_indices().map(|(i, _)| i).collect();
    let query_chars: Vec<char> = query_lower.chars().collect();
    let lower: Vec<char> = chars.iter().flat_map(|c| c.to_lowercase()).collect();
    // Map lowercase-char positions back to original char positions. The
    // lowercase expansion is 1:1 for the overwhelming majority of inputs;
    // when it is not, fall back to no highlighting rather than wrong spans.
    if lower.len() != chars.len() {
        return vec![Span::raw(text.to_owned())];
    }
    let mut spans = Vec::new();
    let mut cursor = 0usize;
    let mut i = 0usize;
    while i + query_chars.len() <= lower.len() {
        if lower[i..i + query_chars.len()] == query_chars[..] {
            if cursor < i {
                spans.push(Span::raw(slice_chars(text, &byte_offsets, cursor, i)));
            }
            spans.push(Span::styled(
                slice_chars(text, &byte_offsets, i, i + query_chars.len()),
                theme.selected,
            ));
            i += query_chars.len();
            cursor = i;
        } else {
            i += 1;
        }
    }
    if cursor < chars.len() {
        spans.push(Span::raw(slice_chars(
            text,
            &byte_offsets,
            cursor,
            chars.len(),
        )));
    }
    if spans.is_empty() {
        spans.push(Span::raw(text.to_owned()));
    }
    spans
}

fn slice_chars(text: &str, offsets: &[usize], from: usize, to: usize) -> String {
    let start = offsets.get(from).copied().unwrap_or(text.len());
    let end = if to >= offsets.len() {
        text.len()
    } else {
        offsets[to]
    };
    text[start..end].to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::theme::ThemeKind;

    fn theme() -> Theme {
        Theme::new(ThemeKind::Dark, true)
    }

    #[test]
    fn search_highlights_matches() {
        let spans = highlight_spans("an Error here, another error", "error", &theme());
        let styled: Vec<_> = spans
            .iter()
            .filter(|s| s.style == theme().selected)
            .collect();
        assert_eq!(styled.len(), 2, "{spans:?}");
        let joined: String = spans.iter().map(|s| s.content.as_ref()).collect::<String>();
        assert_eq!(joined, "an Error here, another error", "text preserved");
    }

    #[test]
    fn no_query_means_single_plain_span() {
        let spans = highlight_spans("plain", "", &theme());
        assert_eq!(spans.len(), 1);
        assert_eq!(spans[0].content.as_ref(), "plain");
    }
}
