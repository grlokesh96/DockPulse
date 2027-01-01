//! Guarded-actions overlays: the operation menu and the confirmation
//! dialog. Rendering only — every decision (permission, validity,
//! expiry) is made by the reducer/action guard; these functions draw
//! state they are handed and never mutate anything.

use ratatui::{
    Frame,
    layout::Rect,
    text::{Line, Span},
    widgets::{Clear, Paragraph},
};

use super::help::centered;
use crate::{
    actions::{ActionKind, ActionRequest, confirm},
    app::state::{ContainerState, Health},
    engine::short_id,
    ui::theme::Theme,
};

/// Operation menu for the selected container. `target` is
/// (display name, id12, state) for the row the menu was opened on;
/// `None` renders the operations without a target line (row vanished
/// underneath — Enter will explain).
pub fn render_actions(
    frame: &mut Frame<'_>,
    area: Rect,
    cursor: u8,
    target: Option<(String, String, ContainerState, Health)>,
    theme: &Theme,
) {
    let height = if target.is_some() { 7 } else { 6 };
    let rect = centered(area, 56, height);
    if rect.width < 24 || rect.height < 5 {
        return;
    }
    frame.render_widget(Clear, rect);
    let mut lines: Vec<Line<'_>> = Vec::new();
    if let Some((name, id12, state, health)) = &target {
        lines.push(Line::from(format!(
            " {name} ({id12}) - {}",
            state_health_label(*state, *health)
        )));
    }
    for (i, kind) in ActionKind::ALL.iter().enumerate() {
        let selected = i == usize::from(cursor);
        let marker = if selected { theme.glyphs.cursor } else { " " };
        let valid = target
            .as_ref()
            .is_none_or(|(_, _, state, _)| kind.allows(*state));
        let suffix = if valid {
            String::new()
        } else {
            format!(
                "  (not valid while {})",
                target.as_ref().map_or("unknown", |(_, _, s, _)| s.label())
            )
        };
        let line = Line::from(vec![
            Span::raw(" "),
            Span::raw(marker.to_owned()),
            Span::raw(" "),
            Span::raw(format!("{}{suffix}", capitalize(kind.label()))),
        ]);
        lines.push(if selected {
            line.style(theme.selected)
        } else if valid {
            line
        } else {
            line.style(theme.dim)
        });
    }
    lines.push(Line::from(" j/k move - Enter chooses - Esc closes").style(theme.dim));
    let block = theme.block(" Actions ");
    frame.render_widget(Paragraph::new(lines).block(block), rect);
}

/// Confirmation dialog: exact target snapshot + focused button.
/// Cancel is focused unless the user deliberately moved to Confirm.
pub fn render_confirm(
    frame: &mut Frame<'_>,
    area: Rect,
    request: &ActionRequest,
    focus_confirm: bool,
    engine_label: &str,
    theme: &Theme,
) {
    let body = confirm::dialog_lines(request, engine_label);
    let height = body.len() as u16 + 4;
    let rect = centered(area, 88, height);
    if rect.width < 30 || rect.height < 6 {
        return;
    }
    frame.render_widget(Clear, rect);
    let focus = if focus_confirm {
        confirm::ConfirmFocus::Confirm
    } else {
        confirm::ConfirmFocus::Cancel
    };
    let mut lines: Vec<Line<'_>> = body
        .iter()
        .map(|text| Line::from(vec![Span::raw(" "), Span::raw(text.as_str())]))
        .collect();
    lines.push(Line::from(""));
    lines.push(Line::from(vec![
        Span::raw("  "),
        Span::raw(confirm::buttons_line(focus)),
    ]));
    lines.push(Line::from(" Tab/arrow switches - Enter activates - Esc cancels").style(theme.dim));
    let title = format!(" {} ", confirm::title(request.kind));
    let block = theme.block(title.as_str());
    frame.render_widget(Paragraph::new(lines).block(block), rect);
}

fn state_health_label(state: ContainerState, health: Health) -> String {
    match health {
        Health::None | Health::Unavailable => state.label().to_owned(),
        _ => format!("{} ({})", state.label(), health.label()),
    }
}

fn capitalize(label: &str) -> String {
    let mut chars = label.chars();
    match chars.next() {
        Some(first) => first.to_ascii_uppercase().to_string() + chars.as_str(),
        None => String::new(),
    }
}

/// Target line data for the menu, from a selected row.
pub fn target_of(
    row: &crate::app::state::ContainerRow,
) -> (String, String, ContainerState, Health) {
    let name = if row.name.is_empty() {
        short_id(&row.id)
    } else {
        row.name.to_string()
    };
    (name, short_id(&row.id), row.state, row.health)
}
