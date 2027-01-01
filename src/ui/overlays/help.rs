use ratatui::{
    Frame,
    layout::Rect,
    text::{Line, Span},
    widgets::{Clear, Paragraph},
};

use crate::ui::{keys::HELP_ROWS, theme::Theme};

/// Centred rectangle of at most `width` x `height`, inside `area`.
pub fn centered(area: Rect, width: u16, height: u16) -> Rect {
    let width = width.min(area.width);
    let height = height.min(area.height);
    Rect {
        x: area.x + (area.width - width) / 2,
        y: area.y + (area.height - height) / 2,
        width,
        height,
    }
}

pub fn render(frame: &mut Frame<'_>, area: Rect, scroll: u16, theme: &Theme) {
    let rect = centered(area, 76, HELP_ROWS.len() as u16 + 2);
    if rect.width < 12 || rect.height < 4 {
        return;
    }
    frame.render_widget(Clear, rect);
    let lines: Vec<Line<'_>> = HELP_ROWS
        .iter()
        .map(|(keys, description)| {
            Line::from(vec![
                Span::styled(format!("{keys:<20}"), theme.accent),
                Span::raw(*description),
            ])
        })
        .collect();
    let visible = rect.height.saturating_sub(2) as usize;
    let max_scroll = lines.len().saturating_sub(visible) as u16;
    let block = theme.block(" Help - Esc or ? closes, j/k scroll ");
    frame.render_widget(
        Paragraph::new(lines)
            .block(block)
            .scroll((scroll.min(max_scroll), 0)),
        rect,
    );
}
