//! Container table: the primary surface. Rows come from the precomputed visible
//! index, so drawing does no sorting or filtering.

use ratatui::{
    Frame,
    layout::{Constraint, Rect},
    widgets::{Cell, Paragraph, Row, Table, TableState},
};

use super::{format, theme::Theme};
use crate::{
    app::state::{AppState, ContainerRow, EngineStatus, Panel},
    engine::ConnectionState,
};

/// Width at which the IMAGE and MEM% columns appear.
const FULL_COLUMNS_MIN_WIDTH: u16 = 90;
/// Width at which network/block-I/O rate columns appear.
const WIDE_COLUMNS_MIN_WIDTH: u16 = 128;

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
            EngineStatus::Scripted => "no containers in this source".to_owned(),
            EngineStatus::NotConnected => match state.engine_health.state {
                ConnectionState::Connecting => "connecting to engine...".to_owned(),
                ConnectionState::Reconnecting => "reconnecting to engine...".to_owned(),
                ConnectionState::Connected | ConnectionState::Degraded => {
                    "no containers on this engine".to_owned()
                }
                ConnectionState::Incompatible => state
                    .engine_health
                    .message
                    .clone()
                    .unwrap_or_else(|| "engine incompatible with this client".to_owned()),
                ConnectionState::Disconnected
                | ConnectionState::Error
                | ConnectionState::Disabled => state.engine_health.message.clone().unwrap_or_else(
                    || "engine unreachable - retrying with backoff".to_owned(),
                ),
            },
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
    let wide = area.width >= WIDE_COLUMNS_MIN_WIDTH;
    let (headers, widths): (Vec<&str>, Vec<Constraint>) = if wide {
        (
            vec![
                "NAME", "IMAGE", "STATE", "CPU", "MEM", "MEM%", "RESTART", "UPTIME", "NET RX",
                "NET TX", "BLK RD", "BLK WR",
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
                Constraint::Length(9),
                Constraint::Length(9),
                Constraint::Length(9),
                Constraint::Length(9),
            ],
        )
    } else if full {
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
            let cells = cells_for(row, full, wide, theme);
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

fn cells_for(row: &ContainerRow, full: bool, wide: bool, theme: &Theme) -> Vec<Cell<'static>> {
    let name = if row.needs_attention() {
        format!("{} {}", row.name, theme.glyphs.attention)
    } else {
        row.name.to_string()
    };
    let state_style = if row.stale {
        theme.dim
    } else if row.needs_attention() {
        theme.warn
    } else {
        theme.ok
    };
    let state_text = match row.exit_code {
        Some(code) if row.state.is_stopped() => format!("{} ({code})", row.state.label()),
        _ => row.state.label().to_owned(),
    };
    let mem_pct = format::percent(row.mem_pct());
    let name_cell = if row.stale {
        Cell::from(name).style(theme.dim)
    } else {
        Cell::from(name)
    };
    let mut cells = vec![name_cell];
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
    if wide {
        cells.push(Cell::from(format::rate(row.net_rx_bps)));
        cells.push(Cell::from(format::rate(row.net_tx_bps)));
        cells.push(Cell::from(format::rate(row.blk_read_bps)));
        cells.push(Cell::from(format::rate(row.blk_write_bps)));
    }
    cells
}
