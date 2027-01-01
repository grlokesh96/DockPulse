use ratatui::{
    Frame,
    layout::Rect,
    text::{Line, Span},
    widgets::{Clear, Paragraph},
};

use crate::{app::state::AppState, ui::theme::Theme};

/// Maximum notices on screen at once.
const VISIBLE: usize = 3;

/// Bottom-right, above the footer. Shows the newest notices.
pub fn render(frame: &mut Frame<'_>, area: Rect, state: &AppState, theme: &Theme) {
    let count = state.notices.len().min(VISIBLE);
    if count == 0 || area.width < 12 || area.height < count as u16 + 2 {
        return;
    }
    let width = area.width.min(52);
    let height = count as u16;
    let rect = Rect {
        x: area.x + area.width - width,
        y: area.y + area.height - height - 1,
        width,
        height,
    };
    let lines: Vec<Line<'_>> = state
        .notices
        .iter()
        .rev()
        .take(VISIBLE)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .map(|notice| {
            let (glyph, _, style) = theme.severity(notice.severity);
            Line::from(vec![
                Span::styled(format!("{glyph} "), style),
                Span::raw(notice.text.clone()),
            ])
        })
        .collect();
    frame.render_widget(Clear, rect);
    frame.render_widget(Paragraph::new(lines), rect);
}
