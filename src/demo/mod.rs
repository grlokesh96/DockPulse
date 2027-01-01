//! Deterministic offline demo: the fixed 12-minute, six-phase scenario from
//! `docs/architecture/INCIDENT-REPLAY.md` §5.1.
//!
//! Every value is an integer function of simulated seconds: no RNG, no clock,
//! no Docker, no network. The same script therefore yields the same frames.

use std::sync::Arc;

use crate::app::state::{
    ContainerId, ContainerRow, ContainerState, Finding, Health, LogLine, Severity, Trend,
};
use crate::engine::LogStreamKind;
use crate::metrics::HostSample;
use crate::replay::{ScriptEvent, Snapshot};

/// Simulated duration in seconds (12 minutes).
pub const DURATION_S: u64 = 720;

const MIB: u64 = 1024 * 1024;
const GIB: u64 = 1024 * MIB;
const HOST_MEM_TOTAL: u64 = 16 * GIB;
const API_LIMIT: u64 = 512 * MIB;

/// Builds one event per simulated second, from `t = 0` to `DURATION_S`.
pub fn scenario() -> Vec<ScriptEvent> {
    (0..=DURATION_S)
        .map(|second| ScriptEvent {
            t_ms: second * 1_000,
            snapshot: snapshot_at(second),
        })
        .collect()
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

fn snapshot_at(t: u64) -> Snapshot {
    Snapshot {
        host: host_at(t),
        containers: vec![api_at(t), db_at(t), proxy_at(t)],
        logs: logs_at(t),
        findings: findings_at(t),
    }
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
    let restarts = if t < 515 {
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

/// Open findings at `t`. Closed findings are removed, which is how recovery shows.
fn findings_at(t: u64) -> Vec<Finding> {
    let finding = |id: &'static str, severity: Severity, evidence: &str| Finding {
        id,
        severity,
        subject: Arc::from("api"),
        evidence: Arc::from(evidence),
    };
    let mut open = Vec::new();
    if (360..550).contains(&t) {
        if t < 440 {
            open.push(finding(
                "D004",
                Severity::Info,
                "suspected leak: +1.2% per 10s",
            ));
        } else {
            open.push(finding(
                "D004",
                Severity::Warn,
                "growth observed, 88% of limit",
            ));
        }
    }
    if (440..550).contains(&t) {
        open.push(finding(
            "D003",
            Severity::Warn,
            "memory pressure 88-97% of limit",
        ));
    }
    if (510..600).contains(&t) {
        open.push(finding(
            "D005",
            Severity::Crit,
            "confirmed OOM kill (oom_killed)",
        ));
    }
    if (545..600).contains(&t) {
        open.push(finding("D006", Severity::Warn, "2 restarts in 40s"));
    }
    open
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scenario_covers_twelve_minutes_once_per_second() {
        let events = scenario();
        assert_eq!(events.len() as u64, DURATION_S + 1);
        assert_eq!(events.first().map(|e| e.t_ms), Some(0));
        assert_eq!(events.last().map(|e| e.t_ms), Some(DURATION_S * 1_000));
        assert!(events.windows(2).all(|pair| pair[0].t_ms < pair[1].t_ms));
    }

    #[test]
    fn scenario_is_identical_across_builds() {
        assert_eq!(scenario(), scenario());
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
    fn restart_count_goes_from_one_to_three() {
        assert_eq!(api_at(0).restarts, 1);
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

    #[test]
    fn findings_open_in_the_documented_order() {
        assert!(
            findings_at(100).is_empty(),
            "normal operation has no findings"
        );
        assert_eq!(findings_at(360)[0].id, "D004");
        assert!(findings_at(440).iter().any(|f| f.id == "D003"));
        assert!(findings_at(510).iter().any(|f| f.id == "D005"));
        assert!(findings_at(545).iter().any(|f| f.id == "D006"));
        assert!(findings_at(700).is_empty(), "findings close after recovery");
    }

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
