//! Deterministic offline demo: the fixed 12-minute, six-phase scenario
//! from `docs/architecture/INCIDENT-REPLAY.md` §5.1, expressed as an
//! in-memory `Vec<RecordEnvelope>` and played through the same replay
//! engine (and the same app reducer) as a recorded file (Phase 06).
//!
//! Every value is an integer function of simulated seconds: no RNG, no
//! clock, no Docker, no network. `demo --record` dumps exactly these
//! envelopes as `dockpulse.record/1` lines, byte-identical across runs.

use std::sync::Arc;

use crate::app::state::{
    ContainerId, ContainerRow, ContainerState, Health, LogLine, Severity, Trend,
};
use crate::engine::LogStreamKind;
use crate::metrics::HostSample;
use crate::record::{
    limits::SCHEMA,
    schema::{
        ContainerStatBody, EndBody, HeaderBody, HeaderHost, HeaderOptions, HostMetricBody,
        InventoryBody, InventoryContainer, LogBody, RecordEnvelope, RecordEvent,
    },
};

/// Simulated duration in seconds (12 minutes).
pub const DURATION_S: u64 = 720;

const MIB: u64 = 1024 * 1024;
const GIB: u64 = 1024 * MIB;
const HOST_MEM_TOTAL: u64 = 16 * GIB;
const API_LIMIT: u64 = 512 * MIB;

/// Builds the full envelope list: header, one group per simulated
/// second (`host_metric`, `inventory`, one `container_stat` per
/// container, any `log` lines), and a closing `end`. Sequences are
/// assigned strictly +1 from the header's 1; timestamps are relative
/// milliseconds with `recorded_at_ms = 0`.
pub fn scenario() -> Vec<RecordEnvelope> {
    let mut events: Vec<RecordEnvelope> = Vec::with_capacity(720 * 6);
    let mut seq: u64 = 0;
    macro_rules! push {
        ($t_ms:expr, $event:expr $(,)?) => {{
            seq += 1;
            events.push(RecordEnvelope {
                seq,
                t_ms: $t_ms,
                event: $event,
            });
        }};
    }

    push!(
        0,
        RecordEvent::Header(HeaderBody {
            schema: SCHEMA.to_owned(),
            tool_version: env!("CARGO_PKG_VERSION").to_owned(),
            recorded_at_ms: 0,
            tick_ms: 1_000,
            first_seq: 1,
            options: HeaderOptions {
                include_logs: true,
                stats_every: 1_000,
                // In-memory demo: no file cap applies.
                max_bytes: 0,
            },
            host: HeaderHost::default(),
        }),
    );

    for t in 0..=DURATION_S {
        let t_ms = t * 1_000;
        let host = host_at(t);
        push!(t_ms, RecordEvent::HostMetric(host_metric_body(&host)));
        let rows = [api_at(t), db_at(t), proxy_at(t)];
        push!(
            t_ms,
            RecordEvent::Inventory(InventoryBody {
                containers: rows.iter().map(|r| inventory_entry(r, t)).collect(),
            }),
        );
        for row in &rows {
            push!(t_ms, RecordEvent::ContainerStat(stat_body(row)));
        }
        for line in logs_at(t) {
            push!(
                t_ms,
                RecordEvent::Log(LogBody {
                    container: Some(crate::engine::short_id(&line.container).to_string()),
                    stream: match line.stream {
                        LogStreamKind::Stdout => "stdout".to_owned(),
                        LogStreamKind::Stderr => "stderr".to_owned(),
                    },
                    text: line.text.to_string(),
                }),
            );
        }
    }

    let last_seq = seq;
    push!(
        DURATION_S * 1_000,
        RecordEvent::End(EndBody {
            reason: "duration".to_owned(),
            last_seq,
            events: last_seq,
            dropped_total: 0,
            truncated: false,
        }),
    );
    events
}

/// The exact bytes `demo --record` writes: one LF-terminated JSON line
/// per envelope, in order. Byte-identical across runs and platforms.
pub fn scenario_dump() -> String {
    let mut out = String::new();
    for env in scenario() {
        if let Some(line) = crate::record::schema::to_line(env.seq, env.t_ms, &env.event) {
            out.push_str(&line);
            out.push('\n');
        }
    }
    out
}

fn host_metric_body(host: &HostSample) -> HostMetricBody {
    HostMetricBody {
        cpu_pct: host.cpu_pct,
        mem_used: host.mem_used,
        mem_total: host.mem_total,
        swap_used: host.swap_used,
        net_rx_bps: host.net_rx_bps,
        net_tx_bps: host.net_tx_bps,
        disk_read_bps: host.disk_read_bps,
        disk_write_bps: host.disk_write_bps,
        load1: host.load1,
        per_core: Some(host.per_core_pct.clone()),
    }
}

fn inventory_entry(row: &ContainerRow, t: u64) -> InventoryContainer {
    InventoryContainer {
        id12: crate::engine::short_id(&row.id).to_string(),
        name: row.name.to_string(),
        image: row.image.to_string(),
        state: row.state.label().to_owned(),
        health: Some(row.health.label().to_owned()),
        compose_project: row.project.as_ref().map(|p| p.to_string()),
        ports: Vec::new(),
        started_at_ms: Some(match row.name.as_ref() {
            "api" => api_started_at(t) * 1_000,
            _ => 0,
        }),
        mem_limit: row.mem_limit,
        restart_count: row.restarts as u64,
        exit_code: row.exit_code,
        oom_killed: row.oom_killed,
    }
}

fn stat_body(row: &ContainerRow) -> ContainerStatBody {
    let mem_pct = match (row.mem_used, row.mem_limit) {
        (Some(used), Some(limit)) if limit > 0 => {
            Some(((used as f64 / limit as f64) * 1000.0).round() as f32 / 10.0)
        }
        _ => None,
    };
    ContainerStatBody {
        id12: crate::engine::short_id(&row.id).to_string(),
        cpu_pct: row.cpu_pct,
        mem_used: row.mem_used,
        mem_limit: row.mem_limit,
        mem_pct,
        net_rx_bps: row.net_rx_bps,
        net_tx_bps: row.net_tx_bps,
        blk_read_bps: row.blk_read_bps,
        blk_write_bps: row.blk_write_bps,
        restart_count: row.restarts as u64,
        reset: false,
    }
}

/// Linear integer interpolation from `(t0, v0)` to `(t1, v1)`, clamped at both ends.
fn ramp(t: u64, t0: u64, t1: u64, v0: u64, v1: u64) -> u64 {
    if t <= t0 {
        v0
    } else if t >= t1 {
        v1
    } else if v1 >= v0 {
        v0 + (v1 - v0) * (t - t0) / (t1 - t0)
    } else {
        v0 - (v0 - v1) * (t - t0) / (t1 - t0)
    }
}

/// Tenths of a percent to `f32`, e.g. `405` becomes `40.5`.
fn tenths(value: u64) -> f32 {
    value as f32 / 10.0
}

fn host_at(t: u64) -> HostSample {
    // Tenths of a percent.
    let cpu = if t < 420 {
        400
    } else if t < 510 {
        ramp(t, 420, 510, 400, 460)
    } else if t < 550 {
        410
    } else {
        380
    };
    let mem = if t < 420 {
        550
    } else if t < 510 {
        ramp(t, 420, 510, 550, 710)
    } else if t < 550 {
        680
    } else {
        580
    };
    let rx = (1_100 + (t * 37) % 300) * 1_000;
    let tx = (300 + (t * 13) % 90) * 1_000;
    let swap_total = 2 * GIB;
    let swap_used = swap_total * mem / 2_000;
    HostSample {
        at_ms: t * 1_000,
        cpu_pct: Some(tenths(cpu)),
        per_core_pct: vec![
            tenths(cpu),
            tenths(cpu.saturating_sub(50)),
            tenths(cpu.saturating_sub(100)),
            tenths(cpu.saturating_sub(150)),
        ],
        mem_pct: Some(tenths(mem)),
        mem_used: Some(HOST_MEM_TOTAL * mem / 1_000),
        mem_total: Some(HOST_MEM_TOTAL),
        mem_available: Some(HOST_MEM_TOTAL * (1_000 - mem) / 1_000),
        mem_free: Some(HOST_MEM_TOTAL * (1_000 - mem) / 2_000),
        swap_pct: Some(tenths(mem / 2)),
        swap_used: Some(swap_used),
        swap_total: Some(swap_total),
        load1: Some(tenths(cpu) / 25.0),
        uptime_s: Some(t + 86_400),
        net_rx_bps: Some(rx as f32),
        net_tx_bps: Some(tx as f32),
        disk_read_bps: Some((rx / 2) as f32),
        disk_write_bps: Some((tx / 2) as f32),
        mounts: vec![crate::metrics::MountUsage {
            name: Arc::from("sda1"),
            mount_point: Arc::from("/"),
            used: 120 * GIB / 2,
            total: 120 * GIB,
            available: 60 * GIB,
            used_pct: 50.0,
        }],
        networks: vec![crate::metrics::NetworkSample {
            name: Arc::from("eth0"),
            rx_bytes: rx * (t + 1),
            tx_bytes: tx * (t + 1),
            rx_packets: (t + 1) * 10,
            tx_packets: (t + 1) * 4,
            rx_bps: Some(rx),
            tx_bps: Some(tx),
        }],
        os: None,
        kernel: None,
        dropped_since_last: 0,
    }
}

/// Start time of the current `api` instance; restarts at 515 s and 540 s.
fn api_started_at(t: u64) -> u64 {
    if t < 515 {
        0
    } else if t < 540 {
        515
    } else {
        540
    }
}

fn api_at(t: u64) -> ContainerRow {
    let killed = (510..515).contains(&t);
    // One early restart at 60 s (long before the incident), then the two
    // crash-loop restarts at 515 s / 540 s: three restart deltas inside
    // 600 s by 540 s, which is what D006 counts (Phase 05).
    let restarts = if t < 60 {
        0
    } else if t < 515 {
        1
    } else if t < 540 {
        2
    } else {
        3
    };

    let mem_used = if killed {
        None
    } else if t < 180 {
        Some(210 * MIB)
    } else if t < 420 {
        // §5.1 says "210 -> 512 MiB", but phase 3 starts at 88% of the 512 MiB
        // limit (451 MiB at 7:00). Ending here keeps the handover continuous.
        Some(ramp(t, 180, 420, 210, 451) * MIB)
    } else if t < 510 {
        Some(ramp(t, 420, 510, 451, 497) * MIB)
    } else if t < 550 {
        Some(160 * MIB)
    } else {
        Some(180 * MIB)
    };

    let cpu = if killed {
        None
    } else if t < 180 {
        Some(12.0)
    } else if t < 420 {
        Some(22.0)
    } else if t < 510 {
        Some(tenths(ramp(t, 420, 510, 300, 450)))
    } else if t < 550 {
        Some(18.0)
    } else {
        Some(12.0)
    };

    let (state, health) = if killed {
        (ContainerState::Exited, Health::None)
    } else if (515..560).contains(&t) {
        (ContainerState::Running, Health::Starting)
    } else {
        (ContainerState::Running, Health::Healthy)
    };

    let trend = if (180..510).contains(&t) {
        Trend::Up
    } else {
        Trend::Flat
    };

    ContainerRow {
        id: ContainerId::new("5b1e0c3a9d21"),
        name: Arc::from("api"),
        image: Arc::from("app:2.4.1"),
        project: Some(Arc::from("shop")),
        state,
        health,
        cpu_pct: cpu,
        mem_used,
        mem_limit: Some(API_LIMIT),
        restarts,
        uptime_ms: match state {
            ContainerState::Exited => None,
            _ => Some((t - api_started_at(t)) * 1_000),
        },
        exit_code: killed.then_some(137),
        oom_killed: killed,
        trend,
        status: Arc::from(""),
        mem_available: None,
        created_at_ms: None,
        started_at_ms: None,
        finished_at_ms: None,
        net_rx_bps: None,
        net_tx_bps: None,
        blk_read_bps: None,
        blk_write_bps: None,
        net_rx_bytes: None,
        net_tx_bytes: None,
        blk_read_bytes: None,
        blk_write_bytes: None,
        blk_read_ops: None,
        blk_write_ops: None,
        stats_at_ms: None,
        stats_epoch: 0,
        stale: false,
    }
}

fn db_at(t: u64) -> ContainerRow {
    ContainerRow {
        id: ContainerId::new("c0ffee0db001"),
        name: Arc::from("db"),
        image: Arc::from("postgres:16.3"),
        project: Some(Arc::from("shop")),
        state: ContainerState::Running,
        health: Health::Healthy,
        cpu_pct: Some(3.1),
        mem_used: Some(GIB * 14 / 10),
        mem_limit: None,
        restarts: 0,
        uptime_ms: Some(t * 1_000),
        exit_code: None,
        oom_killed: false,
        trend: Trend::Flat,

        status: Arc::from(""),
        mem_available: None,
        created_at_ms: None,
        started_at_ms: None,
        finished_at_ms: None,
        net_rx_bps: None,
        net_tx_bps: None,
        blk_read_bps: None,
        blk_write_bps: None,
        net_rx_bytes: None,
        net_tx_bytes: None,
        blk_read_bytes: None,
        blk_write_bytes: None,
        blk_read_ops: None,
        blk_write_ops: None,
        stats_at_ms: None,
        stats_epoch: 0,
        stale: false,
    }
}

fn proxy_at(t: u64) -> ContainerRow {
    ContainerRow {
        id: ContainerId::new("9e7d0a4f2b6c"),
        name: Arc::from("proxy"),
        image: Arc::from("nginx:1.27"),
        project: None,
        state: ContainerState::Running,
        health: Health::None,
        cpu_pct: Some(1.0),
        mem_used: Some(32 * MIB),
        mem_limit: None,
        restarts: 0,
        uptime_ms: Some(t * 1_000),
        exit_code: None,
        oom_killed: false,
        trend: Trend::Flat,

        status: Arc::from(""),
        mem_available: None,
        created_at_ms: None,
        started_at_ms: None,
        finished_at_ms: None,
        net_rx_bps: None,
        net_tx_bps: None,
        blk_read_bps: None,
        blk_write_bps: None,
        net_rx_bytes: None,
        net_tx_bytes: None,
        blk_read_bytes: None,
        blk_write_bytes: None,
        blk_read_ops: None,
        blk_write_ops: None,
        stats_at_ms: None,
        stats_epoch: 0,
        stale: false,
    }
}

/// Log lines are emitted exactly once, at their scripted second.
fn logs_at(t: u64) -> Vec<LogLine> {
    let api = ContainerId::new("5b1e0c3a9d21");
    let db = ContainerId::new("c0ffee0db001");
    let proxy = ContainerId::new("9e7d0a4f2b6c");
    let line = |container: &ContainerId, severity: Severity, text: &str| LogLine {
        at: t * 1_000,
        source_ts: None,
        container: container.clone(),
        stream: match severity {
            Severity::Info | Severity::Ok => LogStreamKind::Stdout,
            Severity::Warn | Severity::Crit => LogStreamKind::Stderr,
        },
        text: Arc::from(text),
        truncated: false,
    };
    match t {
        0 => vec![
            line(&api, Severity::Info, "server listening on :8080"),
            line(
                &db,
                Severity::Info,
                "database system is ready to accept connections",
            ),
            line(&proxy, Severity::Info, "start worker processes"),
        ],
        120 => vec![line(&api, Severity::Info, "request latency p95 38ms")],
        360 => vec![line(
            &api,
            Severity::Warn,
            "memory grew 6m without release (suspected leak)",
        )],
        440 => vec![line(&api, Severity::Warn, "memory at 88% of limit")],
        510 => vec![line(
            &api,
            Severity::Crit,
            "killed by OOM killer (exit 137)",
        )],
        515 => vec![line(&api, Severity::Info, "container started (restart 2)")],
        540 => vec![line(&api, Severity::Info, "container started (restart 3)")],
        545 => vec![line(&api, Severity::Warn, "2 restarts within 40s")],
        560 => vec![line(
            &api,
            Severity::Info,
            "health check passed (starting -> healthy)",
        )],
        _ => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scenario_covers_twelve_minutes_once_per_second() {
        let events = scenario();
        assert_eq!(events.first().map(|e| e.t_ms), Some(0));
        assert_eq!(
            events.last().map(|e| e.t_ms),
            Some(DURATION_S * 1_000),
            "the end envelope closes the 12 minutes"
        );
        assert!(
            events.windows(2).all(|pair| pair[0].t_ms <= pair[1].t_ms),
            "timestamps are non-decreasing"
        );
        assert!(
            events.windows(2).all(|pair| pair[1].seq == pair[0].seq + 1),
            "seq increases by exactly 1 per line"
        );
        assert_eq!(events.first().map(|e| e.seq), Some(1));
    }

    #[test]
    fn scenario_is_identical_across_builds() {
        assert_eq!(scenario(), scenario());
    }

    #[test]
    fn dump_is_byte_identical_across_runs() {
        assert_eq!(scenario_dump(), scenario_dump());
        let dump = scenario_dump();
        assert!(dump.ends_with('\n'));
        assert_eq!(dump.lines().count(), scenario().len());
    }

    #[test]
    fn oom_phase_matches_the_replay_table() {
        let before = api_at(509);
        assert_eq!(before.state, ContainerState::Running);
        assert!(!before.oom_killed);

        let killed = api_at(510);
        assert_eq!(killed.state, ContainerState::Exited);
        assert_eq!(killed.exit_code, Some(137));
        assert!(killed.oom_killed);
        assert!(killed.cpu_pct.is_none(), "stats disappear after the kill");
    }

    #[test]
    fn restart_count_rises_across_the_scenario() {
        assert_eq!(api_at(0).restarts, 0);
        assert_eq!(api_at(60).restarts, 1);
        assert_eq!(api_at(515).restarts, 2);
        assert_eq!(api_at(540).restarts, 3);
        assert_eq!(api_at(540).uptime_ms, Some(0));
    }

    #[test]
    fn memory_ramps_from_210_to_88_percent_then_recovers() {
        assert_eq!(api_at(0).mem_used, Some(210 * MIB));
        assert_eq!(api_at(420).mem_used, Some(451 * MIB));
        assert_eq!(api_at(700).mem_used, Some(180 * MIB));
    }

    // Open-finding assertions now live in `tests/diag_scenario.rs`, which
    // drives this script through the reducer and diagnostics engine.

    #[test]
    fn percentages_stay_in_range() {
        for t in 0..=DURATION_S {
            let host = host_at(t);
            let cpu = host.cpu_pct.unwrap_or(-1.0);
            let mem = host.mem_pct.unwrap_or(-1.0);
            assert!((0.0..=100.0).contains(&cpu), "cpu {cpu} at {t}");
            assert!((0.0..=100.0).contains(&mem), "mem {mem} at {t}");
        }
    }
}
