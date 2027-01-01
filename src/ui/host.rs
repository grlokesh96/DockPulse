//! Host strip: CPU, memory and network with sparkline history. One text line
//! when the area is too short for sparklines.

use ratatui::{
    Frame,
    layout::{Constraint, Layout, Rect},
    text::{Line, Span},
    widgets::Paragraph,
};

use super::{format, theme::Theme, widgets::sparkline::Spark};
use crate::app::state::AppState;

pub fn render(frame: &mut Frame<'_>, area: Rect, state: &AppState, theme: &Theme) {
    if !super::non_empty(area) {
        return;
    }
    let host = &state.host;
    let cpu = format!("CPU {}", format::percent(host.cpu_pct));
    let mem = match (host.mem_used, host.mem_total) {
        (Some(used), Some(total)) => format!(
            "MEM {} ({} / {})",
            format::percent(host.mem_pct),
            format::bytes(used),
            format::bytes(total)
        ),
        _ => format!("MEM {}", format::percent(host.mem_pct)),
    };
    let net = format!(
        "NET {} {} {}",
        theme.glyphs.arrow_down,
        format::rate(host.net_rx_bps),
        format::rate(host.net_tx_bps)
    );

    if area.height < 3 {
        let line = Line::from(vec![
            Span::styled(cpu, theme.accent),
            Span::raw("  "),
            Span::raw(mem),
            Span::raw("  "),
            Span::raw(net),
        ]);
        frame.render_widget(Paragraph::new(line), area);
        return;
    }

    let block = theme.block(" HOST ");
    let inner = block.inner(area);
    frame.render_widget(block, area);
    if inner.height < 2 {
        return;
    }

    let [cpu_area, mem_area, net_area] = Layout::horizontal([
        Constraint::Fill(1),
        Constraint::Fill(1),
        Constraint::Fill(1),
    ])
    .areas(inner);

    let cpu_values: Vec<Option<f32>> = state.history.cpu.iter().copied().collect();
    let mem_values: Vec<Option<f32>> = state.history.mem.iter().copied().collect();
    let rx_values: Vec<Option<f32>> = state.history.net_rx.iter().copied().collect();
    let max_rate = rx_values
        .iter()
        .flatten()
        .fold(1.0_f32, |acc, v| acc.max(*v));

    column(frame, cpu_area, &cpu, &cpu_values, 100.0, theme);
    column(frame, mem_area, &mem, &mem_values, 100.0, theme);
    column(frame, net_area, &net, &rx_values, max_rate, theme);
}

fn column(
    frame: &mut Frame<'_>,
    area: Rect,
    label: &str,
    values: &[Option<f32>],
    max: f32,
    theme: &Theme,
) {
    if area.height < 2 {
        return;
    }
    let [label_area, spark_area, _] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Fill(1),
    ])
    .areas(area);
    frame.render_widget(Paragraph::new(label).style(theme.accent), label_area);
    frame.render_widget(
        Spark {
            values,
            max,
            glyphs: theme.glyphs.spark,
            gap: theme.glyphs.gap,
            style: theme.accent,
        },
        spark_area,
    );
}
