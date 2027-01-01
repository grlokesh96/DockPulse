//! Host strip: CPU, memory, swap, disk, and network with sparkline history.
//! One text line on short areas; bordered panels add detail rows as height
//! allows. Unavailable metrics render `-`, never zero.

use ratatui::{
    Frame,
    layout::{Constraint, Layout, Rect},
    widgets::Paragraph,
};

use super::{format, theme::Theme, widgets::sparkline::Spark};
use crate::app::{state::AppState, update::HOST_STALE_MS};
use crate::cli::Mode;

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
    let swap = match (host.swap_used, host.swap_total) {
        (Some(used), Some(total)) => format!(
            "SWAP {} ({} / {})",
            format::percent(host.swap_pct),
            format::bytes(used),
            format::bytes(total)
        ),
        _ => format!("SWAP {}", format::percent(host.swap_pct)),
    };
    let net = format!(
        "NET {} {} {}",
        theme.glyphs.arrow_down,
        format::rate(host.net_rx_bps.map(|v| v.max(0.0))),
        format::rate(host.net_tx_bps.map(|v| v.max(0.0)))
    );
    let disk = disk_summary(state);
    let stale = is_stale(state);

    if area.height < 3 {
        let mut line = format!("{cpu}  {mem}  {swap}  {net}  {disk}");
        if stale {
            line.push_str("  stale");
        }
        frame.render_widget(Paragraph::new(line), area);
        return;
    }

    let title = if stale { " HOST stale " } else { " HOST " };
    let block = theme.block(title);
    let inner = block.inner(area);
    frame.render_widget(block, area);
    if inner.height < 2 {
        return;
    }

    // Short panels (Standard class): two information-dense text lines.
    if inner.height == 2 {
        let line1 = format!("{cpu}  {mem}  {swap}");
        let mut line2 = format!("{net}  {disk}");
        if let Some(uptime) = host.uptime_s {
            line2.push_str(&format!(
                "  UP {}",
                format::duration_ms(Some(uptime.saturating_mul(1_000)))
            ));
        }
        frame.render_widget(Paragraph::new(line1), Rect { height: 1, ..inner });
        frame.render_widget(
            Paragraph::new(line2),
            Rect {
                y: inner.y + 1,
                height: 1,
                ..inner
            },
        );
        return;
    }

    // Taller panels: sparkline columns first, then one detail row per
    // remaining line (swap/disk, per-core, interfaces/mounts, I/O+uptime).
    let detail_rows = inner.height.saturating_sub(2) as usize;
    let [columns_area, detail_area] =
        Layout::vertical([Constraint::Length(2), Constraint::Fill(1)]).areas(inner);

    let [cpu_area, mem_area, net_area] = Layout::horizontal([
        Constraint::Fill(1),
        Constraint::Fill(1),
        Constraint::Fill(1),
    ])
    .areas(columns_area);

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

    if detail_rows == 0 || detail_area.height == 0 {
        return;
    }
    let mut lines: Vec<String> = Vec::with_capacity(detail_rows);
    lines.push(format!("{swap}  {disk}"));
    if detail_rows > 1 {
        lines.push(per_core_summary(state));
    }
    if detail_rows > 2 {
        lines.push(networks_summary(state, theme));
    }
    if detail_rows > 3 {
        lines.push(mounts_summary(state));
    }
    if detail_rows > 4 {
        lines.push(disk_io_summary(state));
    }

    let chunks: Vec<Rect> = Layout::vertical(
        lines
            .iter()
            .map(|_| Constraint::Length(1))
            .collect::<Vec<_>>(),
    )
    .split(detail_area)
    .to_vec();
    for (rect, line) in chunks.iter().zip(&lines) {
        if rect.height > 0 {
            frame.render_widget(Paragraph::new(line.as_str()), *rect);
        }
    }
}

/// `DISK / 45.0% (used / total)` for the busiest mount, or `DISK -`.
fn disk_summary(state: &AppState) -> String {
    match state.host.mounts.first() {
        Some(mount) => format!(
            "DISK {} {} ({} / {})",
            mount.mount_point,
            format::percent(Some(mount.used_pct)),
            format::bytes(mount.used),
            format::bytes(mount.total)
        ),
        None => "DISK -".to_owned(),
    }
}

fn is_stale(state: &AppState) -> bool {
    state.mode == Mode::Monitor
        && state
            .host_last_ok
            .is_some_and(|last| state.now.saturating_sub(last) > HOST_STALE_MS)
}

fn per_core_summary(state: &AppState) -> String {
    let cores = &state.host.per_core_pct;
    if cores.is_empty() {
        return "CORES -".to_owned();
    }
    let parts: Vec<String> = cores
        .iter()
        .enumerate()
        .take(32)
        .map(|(i, value)| format!("{}:{:.0}", i + 1, value))
        .collect();
    let mut line = format!("CORES {}", parts.join(" "));
    if cores.len() > 32 {
        line.push_str(&format!(" +{} more", cores.len() - 32));
    }
    line
}

fn networks_summary(state: &AppState, theme: &Theme) -> String {
    if state.host.networks.is_empty() {
        return "IFACES -".to_owned();
    }
    let parts: Vec<String> = state
        .host
        .networks
        .iter()
        .take(4)
        .map(|net| {
            format!(
                "{} {}{} {}{}",
                net.name,
                theme.glyphs.arrow_down,
                format::rate(net.rx_bps.map(|v| v as f32)),
                theme.glyphs.arrow_up,
                format::rate(net.tx_bps.map(|v| v as f32))
            )
        })
        .collect();
    let mut line = format!("IFACES {}", parts.join("  "));
    if state.host.networks.len() > 4 {
        line.push_str(&format!(" +{} more", state.host.networks.len() - 4));
    }
    line
}

fn mounts_summary(state: &AppState) -> String {
    if state.host.mounts.is_empty() {
        return "MOUNTS -".to_owned();
    }
    let parts: Vec<String> = state
        .host
        .mounts
        .iter()
        .map(|mount| format!("{} {:.0}%", mount.mount_point, mount.used_pct))
        .collect();
    format!("MOUNTS {}", parts.join("  "))
}

fn disk_io_summary(state: &AppState) -> String {
    let host = &state.host;
    let mut line = format!(
        "IO read {} write {}",
        format::rate(host.disk_read_bps.map(|v| v.max(0.0))),
        format::rate(host.disk_write_bps.map(|v| v.max(0.0)))
    );
    if let Some(load) = host.load1 {
        line.push_str(&format!("  LOAD {load:.2}"));
    }
    if let Some(uptime) = host.uptime_s {
        line.push_str(&format!(
            "  UP {}",
            format::duration_ms(Some(uptime.saturating_mul(1_000)))
        ));
    }
    line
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
    let [label_area, spark_area] =
        Layout::vertical([Constraint::Length(1), Constraint::Length(1)]).areas(area);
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
