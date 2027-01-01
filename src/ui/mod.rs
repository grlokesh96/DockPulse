//! Rendering. `render` reads `&AppState` and never mutates it.

pub mod details;
pub mod diagnostics;
pub mod footer;
pub mod format;
pub mod header;
pub mod host;
pub mod incidents;
pub mod keys;
pub mod layout;
pub mod logs;
pub mod overlays;
pub mod replay;
pub mod table;
pub mod theme;
pub mod widgets;

use ratatui::{
    Frame,
    buffer::Buffer,
    layout::Rect,
    widgets::{Paragraph, Wrap},
};

use crate::app::state::{AppState, Overlay, Panel};
use layout::{LayoutSpec, SizeClass, select};
use theme::Theme;

/// Renders one frame. Pure with respect to application state.
pub fn render(frame: &mut Frame<'_>, state: &AppState) {
    let area = frame.area();
    let theme = Theme::new(state.ui.theme, state.ui.ascii);
    let spec = select(area.width, area.height);

    if spec.class == SizeClass::TooSmall {
        too_small(frame, area, &theme);
    } else {
        dashboard(frame, &spec, state, &theme);
        if let Some(Overlay::Help { scroll }) = state.ui.overlay {
            overlays::help::render(frame, area, scroll, &theme);
        }
        if let Some(Overlay::Filter {
            cursor,
            hide_stopped,
            state: want,
        }) = state.ui.overlay
        {
            overlays::filter::render(frame, area, cursor, hide_stopped, want, &theme);
        }
        if let Some(Overlay::Scrubber { pos_ms }) = state.ui.overlay {
            replay::render(frame, area, state, &theme, pos_ms);
        }
        if let Some(Overlay::Actions { cursor }) = state.ui.overlay {
            let target = state.containers.selected().map(overlays::actions::target_of);
            overlays::actions::render_actions(frame, area, cursor, target, &theme);
        }
        if let Some(Overlay::ConfirmAction { focus_confirm }) = state.ui.overlay {
            if let Some(request) = &state.pending_action {
                overlays::actions::render_confirm(
                    frame,
                    area,
                    request,
                    focus_confirm,
                    &state.engine_label,
                    &theme,
                );
            }
        }
        overlays::notice::render(frame, area, state, &theme);
    }

    if theme.ascii {
        ascii_fallback(frame.buffer_mut(), area);
    }
}

fn dashboard(frame: &mut Frame<'_>, spec: &LayoutSpec, state: &AppState, theme: &Theme) {
    let areas = spec.areas;
    header::render(frame, areas.header, state, theme);
    host::render(frame, areas.host, state, theme);

    let focus = state.ui.focus;
    // Diagnostics/incidents take the table's place while focused (all sizes).
    let diag_focus = matches!(focus, Panel::Diagnostics | Panel::Incidents);
    // Compact terminals show one panel at a time: the focused detail view takes the table's place.
    let compact_detail =
        spec.class == SizeClass::Compact && matches!(focus, Panel::Details | Panel::Logs);
    if diag_focus {
        match focus {
            Panel::Diagnostics => diagnostics::render(frame, areas.table, state, theme),
            _ => incidents::render(frame, areas.table, state, theme),
        }
    } else if compact_detail {
        match focus {
            Panel::Logs => logs::render(frame, areas.table, state, theme),
            _ => details::render_details(frame, areas.table, state, theme),
        }
    } else {
        table::render(frame, areas.table, state, theme);
    }

    match spec.class {
        SizeClass::Standard => {
            if focus == Panel::Logs {
                logs::render(frame, areas.details, state, theme);
            } else {
                details::render_details(frame, areas.details, state, theme);
            }
        }
        SizeClass::Wide | SizeClass::Large => {
            details::render_details(frame, areas.details, state, theme);
            logs::render(frame, areas.logs, state, theme);
        }
        SizeClass::Compact | SizeClass::TooSmall => {}
    }

    if non_empty(areas.diagnostics) {
        diagnostics::render_strip(frame, areas.diagnostics, state, theme);
    }
    footer::render(frame, areas.footer, state, theme);
}

pub(crate) fn non_empty(area: Rect) -> bool {
    area.width > 0 && area.height > 0
}

fn too_small(frame: &mut Frame<'_>, area: Rect, theme: &Theme) {
    let text = format!(
        "terminal {}x{} too small - resize to 60x16 or larger (q quits)",
        area.width, area.height
    );
    let paragraph = Paragraph::new(text)
        .style(theme.accent)
        .wrap(Wrap { trim: true });
    frame.render_widget(paragraph, area);
}

/// Last line of defence for `--ascii`: any non-ASCII cell becomes `?`.
fn ascii_fallback(buffer: &mut Buffer, area: Rect) {
    for y in area.y..area.y.saturating_add(area.height) {
        for x in area.x..area.x.saturating_add(area.width) {
            if let Some(cell) = buffer.cell_mut((x, y)) {
                if !cell.symbol().is_ascii() {
                    cell.set_symbol("?");
                }
            }
        }
    }
}
