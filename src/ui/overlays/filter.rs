//! Filter menu overlay (`f`): hide-stopped toggle + lifecycle-state cycle.
//! Edits are a draft on the overlay; Enter applies, Esc discards.

use ratatui::{
    Frame,
    layout::Rect,
    text::{Line, Span},
    widgets::{Clear, Paragraph},
};

use super::help::centered;
use crate::{
    app::state::ContainerState,
    ui::theme::Theme,
};

pub fn render(
    frame: &mut Frame<'_>,
    area: Rect,
    cursor: u8,
    hide_stopped: bool,
    state: Option<ContainerState>,
    theme: &Theme,
) {
    let rect = centered(area, 52, 5);
    if rect.width < 20 || rect.height < 5 {
        return;
    }
    frame.render_widget(Clear, rect);
    let state_label = state.map_or("Any", ContainerState::label);
    let rows = [
        format!("Hide stopped: {}", if hide_stopped { "on" } else { "off" }),
        format!("State:        {state_label}"),
    ];
    let mut lines: Vec<Line<'_>> = rows
        .iter()
        .enumerate()
        .map(|(i, text)| {
            let selected = i == usize::from(cursor);
            let marker = if selected { theme.glyphs.cursor } else { " " };
            let line = Line::from(vec![
                Span::raw(" "),
                Span::raw(marker.to_owned()),
                Span::raw(" "),
                Span::raw(text.as_str()),
            ]);
            if selected {
                line.style(theme.selected)
            } else {
                line
            }
        })
        .collect();
    lines.push(
        Line::from(" j/k move - Space cycles - Enter applies - Esc cancels").style(theme.dim),
    );
    let block = theme.block(" Filter ");
    frame.render_widget(Paragraph::new(lines).block(block), rect);
}
