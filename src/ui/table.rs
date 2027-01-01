//! Container table: the primary surface. Rows come from the precomputed visible
//! index, so drawing does no sorting or filtering.

use ratatui::{
    Frame,
    layout::{Constraint, Rect},
    widgets::{Cell, Paragraph, Row, Table, TableState},
};

use super::{format, theme::Theme};
use crate::app::state::{AppState, ContainerRow, EngineStatus, Panel};

/// Width at which the IMAGE and MEM% columns appear.
const FULL_COLUMNS_MIN_WIDTH: u16 = 90;

pub fn title(state: &AppState, theme: &Theme) -> String {
    let table = &state.containers;
    let direction = if table.is_descending() {
        theme.glyphs.arrow_down
    } else {
        theme.glyphs.arrow_up
    };
    let filter = table.filter();
    let mut text = format!(
        " CONTAINERS  sort: {} {}  filter: {}",
        table.sort_key().label(),
        direction,
        if filter.text.is_empty() {
            "none"
        } else {
            filter.text.as_str()
        }
    );
    if filter.hide_stopped {
        text.push_str("  hiding stopped");
    }
    if let Some(input) = &state.ui.filter_input {
        text = format!(" CONTAINERS  / {input}_");
    }
    text.push_str(&format!(
        "  showing {}/{} ",
        table.visible_len(),
        table.total()
    ));
    text
}

pub fn render(frame: &mut Frame<'_>, area: Rect, state: &AppState, theme: &Theme) {
    if !super::non_empty(area) {
        return;
    }
    let focused = state.ui.focus == Panel::Containers;
    let block = theme.panel(title(state, theme), focused);
    let table = &state.containers;

    if table.total() == 0 {
        let message = match state.engine {
            EngineStatus::NotConnected => {
                "engine not connected - container monitoring arrives in Phase 03. Host-only view."
            }
            EngineStatus::Scripted => "no containers in this source",
        };
        frame.render_widget(Paragraph::new(message).block(block).style(theme.dim), area);
        return;
    }
    if table.visible_len() == 0 {
        frame.render_widget(
            Paragraph::new("no containers match the filter - x clears filters")
                .block(block)
                .style(theme.dim),
            area,
        );
        return;
    }

    let full = area.width >= FULL_COLUMNS_MIN_WIDTH;
    let (headers, widths): (Vec<&str>, Vec<Constraint>) = if full {
        (
            vec![
                "NAME", "IMAGE", "STATE", "CPU", "MEM", "MEM%", "RESTART", "UPTIME",
            ],
            vec![
                Constraint::Min(12),
                Constraint::Min(14),
                Constraint::Length(14),
                Constraint::Length(7),
                Constraint::Length(10),
                Constraint::Length(7),
                Constraint::Length(8),
                Constraint::Length(8),
            ],
        )
    } else {
        (
            vec!["NAME", "STATE", "CPU", "MEM", "RESTART", "UPTIME"],
            vec![
                Constraint::Min(10),
                Constraint::Length(14),
                Constraint::Length(7),
                Constraint::Length(10),
                Constraint::Length(8),
                Constraint::Length(8),
            ],
        )
    };

    let rows: Vec<Row<'_>> = table
        .visible_rows()
        .map(|row| {
            let cells = cells_for(row, full, theme);
            Row::new(cells)
        })
        .collect();

    let widget = Table::new(rows, widths)
        .header(Row::new(headers).style(theme.header))
        .block(block)
        .column_spacing(1)
        .row_highlight_style(theme.selected)
        .highlight_symbol(format!("{} ", theme.glyphs.cursor));
    let mut state_table = TableState::default().with_selected(Some(table.cursor()));
    frame.render_stateful_widget(widget, area, &mut state_table);
}

fn cells_for(row: &ContainerRow, full: bool, theme: &Theme) -> Vec<Cell<'static>> {
    let name = if row.needs_attention() {
        format!("{} {}", row.name, theme.glyphs.attention)
    } else {
        row.name.to_string()
    };
    let state_style = if row.needs_attention() {
        theme.warn
    } else {
        theme.ok
    };
    let state_text = match row.exit_code {
        Some(code) if row.state.is_stopped() => format!("{} ({code})", row.state.label()),
        _ => row.state.label().to_owned(),
    };
    let mem_pct = format::percent(row.mem_pct());
    let mut cells = vec![Cell::from(name)];
    if full {
        cells.push(Cell::from(row.image.to_string()));
    }
    cells.push(Cell::from(state_text).style(state_style));
    cells.push(Cell::from(format::percent(row.cpu_pct)));
    cells.push(Cell::from(
        row.mem_used.map_or("-".to_owned(), format::bytes),
    ));
    if full {
        cells.push(Cell::from(mem_pct));
    }
    cells.push(Cell::from(row.restarts.to_string()));
    cells.push(Cell::from(format::duration_ms(row.uptime_ms)));
    cells
}
