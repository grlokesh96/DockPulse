//! Engine event application. The collector sends domain snapshots; this
//! module is the only place they become rows. Rules mirror the host path:
//! epoch-guard everything (stale-connection data is dropped, never merged),
//! sanitize every externally-sourced string, freeze display edits while
//! paused (liveness still tracked), and raise one notice per failure streak.

use crate::{
    app::{
        event::Changed,
        state::{AppState, ContainerRow, Severity, Trend},
    },
    clock::{TickMs, UnixMs},
    engine::{ContainerInfo, ContainerStatUpdate, EngineHealth, LifecycleAction, LifecycleEvent},
    sanitize,
};

/// Limits at or above this are cgroup "unlimited" sentinels (the v2 page
/// counter maximum is ~2^63), never real allocations.
const UNLIMITED_SENTINEL: u64 = 1 << 62;

fn epoch_current(state: &AppState, epoch: u32) -> bool {
    epoch != 0 && epoch >= state.engine_health.epoch
}

/// Applies a connection-health snapshot. Entering a dead state marks every
/// row stale (values stay, clearly aged) and raises one notice per streak.
pub fn apply_engine_health(state: &mut AppState, mut health: EngineHealth) -> Changed {
    if let Some(message) = &health.message {
        health.message = Some(sanitize::sanitize_text(message));
    }
    let previous = state.engine_health.state;
    let changed = state.engine_health != health;
    state.engine_health = health;
    let current = state.engine_health.state;

    if let Some(last_ok) = state.engine_health.last_success_ms {
        state.engine_last_ok = Some(last_ok);
    }

    match current {
        crate::engine::ConnectionState::Connected => {
            state.engine_error_notice_shown = false;
            state.engine_stale_notice_shown = false;
        }
        crate::engine::ConnectionState::Degraded => {
            if previous == crate::engine::ConnectionState::Connected
                && !state.engine_error_notice_shown
            {
                state.engine_error_notice_shown = true;
                state.notify(
                    "engine connection degraded - showing last known values",
                    Severity::Warn,
                );
                return Changed::REDRAW;
            }
        }
        crate::engine::ConnectionState::Disconnected
        | crate::engine::ConnectionState::Error
        | crate::engine::ConnectionState::Incompatible => {
            state.containers.mark_all_stale();
            if !state.engine_error_notice_shown {
                state.engine_error_notice_shown = true;
                let text = state
                    .engine_health
                    .message
                    .clone()
                    .unwrap_or_else(|| "engine connection lost".to_owned());
                let severity = if current == crate::engine::ConnectionState::Incompatible {
                    Severity::Crit
                } else {
                    Severity::Warn
                };
                state.notify(text, severity);
                return Changed::REDRAW;
            }
        }
        _ => {}
    }

    if changed {
        Changed::REDRAW
    } else {
        Changed::NONE
    }
}

/// Reconciles a full inventory for the current epoch. Stats fields survive
/// within one connection (inventory must not blank live gauges); a new epoch
/// starts clean because counter baselines were reset by the collector.
pub fn apply_engine_inventory(
    state: &mut AppState,
    epoch: u32,
    containers: Vec<ContainerInfo>,
    now_unix_ms: UnixMs,
) -> Changed {
    if !epoch_current(state, epoch) {
        return Changed::NONE;
    }
    state.engine_last_ok = Some(state.now);
    if state.ui.paused {
        return Changed::NONE;
    }
    if now_unix_ms > state.engine_now_unix {
        state.engine_now_unix = now_unix_ms;
    }

    let mut rows = Vec::with_capacity(containers.len());
    for info in &containers {
        let mut row = row_from_info(info, state.engine_now_unix);
        if let Some(existing) = state.containers.get(&info.id) {
            if existing.stats_epoch == epoch && epoch != 0 {
                row.cpu_pct = existing.cpu_pct;
                row.mem_used = existing.mem_used;
                row.mem_limit = existing.mem_limit;
                row.mem_available = existing.mem_available;
                row.net_rx_bps = existing.net_rx_bps;
                row.net_tx_bps = existing.net_tx_bps;
                row.blk_read_bps = existing.blk_read_bps;
                row.blk_write_bps = existing.blk_write_bps;
                row.net_rx_bytes = existing.net_rx_bytes;
                row.net_tx_bytes = existing.net_tx_bytes;
                row.blk_read_bytes = existing.blk_read_bytes;
                row.blk_write_bytes = existing.blk_write_bytes;
                row.blk_read_ops = existing.blk_read_ops;
                row.blk_write_ops = existing.blk_write_ops;
                row.stats_at_ms = existing.stats_at_ms;
                row.stats_epoch = existing.stats_epoch;
                row.trend = existing.trend;
                row.stale = existing.stale;
            }
        }
        rows.push(sanitize::sanitize_row(&row));
    }
    state.containers.reconcile(rows);
    state.engine_stale_notice_shown = false;
    Changed::REDRAW
}

/// Applies one stats sweep. Updates for rows that no longer exist (removed
/// between inventory and sweep) are skipped silently.
pub fn apply_engine_stats(
    state: &mut AppState,
    epoch: u32,
    at_ms: TickMs,
    updates: Vec<ContainerStatUpdate>,
) -> Changed {
    if !epoch_current(state, epoch) {
        return Changed::NONE;
    }
    state.engine_last_ok = Some(at_ms);
    state.engine_stale_notice_shown = false;
    state.engine_error_notice_shown = false;
    if state.ui.paused {
        return Changed::NONE;
    }

    let mut changed = false;
    for update in updates {
        let metrics = &update.metrics;
        let Some(row) = state.containers.row_mut(&update.id) else {
            continue;
        };
        row.trend = match (row.cpu_pct, metrics.cpu_pct) {
            (Some(old), Some(new)) if new > old + 0.05 => Trend::Up,
            (Some(old), Some(new)) if new < old - 0.05 => Trend::Down,
            (Some(_), Some(_)) => Trend::Flat,
            _ => Trend::Unknown,
        };
        row.cpu_pct = metrics.cpu_pct;
        row.mem_used = metrics.mem_used;
        row.mem_limit = metrics.mem_limit;
        row.mem_available = metrics.mem_available;
        row.net_rx_bps = metrics.net_rx_bps;
        row.net_tx_bps = metrics.net_tx_bps;
        row.blk_read_bps = metrics.blk_read_bps;
        row.blk_write_bps = metrics.blk_write_bps;
        row.net_rx_bytes = metrics.net_rx_bytes;
        row.net_tx_bytes = metrics.net_tx_bytes;
        row.blk_read_bytes = metrics.blk_read_bytes;
        row.blk_write_bytes = metrics.blk_write_bytes;
        row.blk_read_ops = metrics.blk_read_ops;
        row.blk_write_ops = metrics.blk_write_ops;
        row.stats_at_ms = Some(at_ms);
        row.stats_epoch = epoch;
        row.stale = false;
        changed = true;
        // Diagnostics observe the post-merge row at stats cadence.
        let sample_row = row.clone();
        super::buffer_container_sample(state, &sample_row, at_ms);
    }
    if changed {
        Changed::REDRAW
    } else {
        Changed::NONE
    }
}

/// Applies lifecycle transitions between inventories: exit/OOM facts and
/// health flips land immediately; `destroy` removes the row now instead of
/// waiting for the next reconcile.
pub fn apply_engine_events(
    state: &mut AppState,
    epoch: u32,
    events: Vec<LifecycleEvent>,
) -> Changed {
    if !epoch_current(state, epoch) {
        return Changed::NONE;
    }
    // Diagnostics react to lifecycle evidence immediately (not on the
    // 5-tick cadence): buffer the raw events for the engine.
    state.diag_pending_events.extend(events.iter().cloned());
    let had_events = !events.is_empty();
    let mut changed = false;
    for event in events {
        match event.action {
            LifecycleAction::Destroyed => {
                changed |= state.containers.remove(&event.id);
            }
            LifecycleAction::OomKilled => {
                let name = state
                    .containers
                    .get(&event.id)
                    .map_or_else(|| crate::engine::short_id(&event.id), |row| row.name.to_string());
                if let Some(row) = state.containers.row_mut(&event.id) {
                    row.oom_killed = true;
                }
                state.notify(
                    sanitize::sanitize_text(&format!("{name} was OOM-killed")),
                    Severity::Crit,
                );
                changed = true;
            }
            LifecycleAction::Died | LifecycleAction::Killed => {
                if let Some(row) = state.containers.row_mut(&event.id) {
                    if event.exit_code.is_some() {
                        row.exit_code = event.exit_code;
                    }
                    if event.oom_killed {
                        row.oom_killed = true;
                    }
                    changed = true;
                }
            }
            LifecycleAction::HealthHealthy
            | LifecycleAction::HealthUnhealthy
            | LifecycleAction::HealthStarting => {
                if let Some(row) = state.containers.row_mut(&event.id) {
                    row.health = match event.action {
                        LifecycleAction::HealthHealthy => crate::app::state::Health::Healthy,
                        LifecycleAction::HealthUnhealthy => {
                            crate::app::state::Health::Unhealthy
                        }
                        _ => crate::app::state::Health::Starting,
                    };
                    changed = true;
                }
            }
            _ => {}
        }
    }
    if had_events {
        changed |= super::run_diag_eval(state);
    }
    if changed {
        Changed::REDRAW
    } else {
        Changed::NONE
    }
}

fn row_from_info(info: &ContainerInfo, now_unix_ms: UnixMs) -> ContainerRow {
    ContainerRow {
        id: info.id.clone(),
        name: info.name.clone(),
        image: info.image.clone(),
        project: info.compose_project.as_deref().map(std::sync::Arc::from),
        state: info.state,
        health: info.health,
        cpu_pct: None,
        mem_used: None,
        mem_limit: info
            .mem_limit
            .filter(|limit| *limit > 0 && *limit < UNLIMITED_SENTINEL),
        restarts: info.restart_count,
        uptime_ms: info.uptime_ms(now_unix_ms),
        exit_code: info.exit_code,
        oom_killed: info.oom_killed,
        trend: Trend::Unknown,
        status: info.status.clone(),
        mem_available: None,
        created_at_ms: info.created_at_ms,
        started_at_ms: info.started_at_ms,
        finished_at_ms: info.finished_at_ms,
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

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::{
        app::state::{ContainerState, Health},
        cli::{Mode, Settings},
        engine::{stats::ContainerMetrics, ConnectionState},
        ui::theme::ThemeKind,
    };

    fn monitor() -> AppState {
        AppState::new(Settings {
            mode: Mode::Monitor,
            theme: ThemeKind::Dark,
            ascii: true,
            alt_screen: true,
            refresh_ms: 1_000,
            docker_host: None,
            mouse: false,
            history_samples: 60,
            log_tail: 200,
            log_limits: crate::logs::LogLimits::default(),
            diag: crate::config::DiagConfig::default(),
            record: crate::config::RecordConfig::default(),
            record_runtime: None,
            replay_runtime: None,
            demo_speed: None,
            allow_actions: false,
            engine: crate::engine::discovery::EngineKind::Auto,
        })
    }

    fn info(name: &str) -> ContainerInfo {
        ContainerInfo {
            id: crate::app::state::ContainerId::new("aabbccdd0011"),
            name: Arc::from(name),
            image: Arc::from("img:1"),
            state: ContainerState::Running,
            health: Health::Healthy,
            status: Arc::from("Up 3 hours (healthy)"),
            started_at_ms: Some(1_000_000),
            ..ContainerInfo::default()
        }
    }

    fn health(state: ConnectionState, epoch: u32) -> EngineHealth {
        EngineHealth {
            state,
            epoch,
            ..EngineHealth::default()
        }
    }

    fn stats_update(cpu: Option<f32>) -> Vec<ContainerStatUpdate> {
        vec![ContainerStatUpdate {
            id: crate::app::state::ContainerId::new("aabbccdd0011"),
            metrics: ContainerMetrics {
                cpu_pct: cpu,
                mem_used: Some(512),
                ..ContainerMetrics::default()
            },
        }]
    }

    fn seed(state: &mut AppState) {
        apply_engine_health(state, health(ConnectionState::Connected, 1));
        apply_engine_inventory(state, 1, vec![info("web")], 1_060_000);
    }

    #[test]
    fn rows_are_stale_marked_not_dropped() {
        let mut state = monitor();
        seed(&mut state);
        assert_eq!(state.containers.total(), 1);

        apply_engine_health(&mut state, health(ConnectionState::Disconnected, 1));
        assert_eq!(state.containers.total(), 1, "row survives the outage");
        let row = state.containers.selected().expect("row present");
        assert!(row.stale, "but explicitly aged");
        assert_eq!(row.name.as_ref(), "web");
    }

    #[test]
    fn stats_from_old_epoch_are_ignored() {
        let mut state = monitor();
        seed(&mut state);
        apply_engine_stats(&mut state, 1, 100, stats_update(Some(42.0)));
        assert_eq!(state.containers.selected().unwrap().cpu_pct, Some(42.0));

        // Reconnect bumps the epoch; late epoch-1 stats must not land.
        apply_engine_health(&mut state, health(ConnectionState::Connected, 2));
        apply_engine_stats(&mut state, 1, 200, stats_update(Some(99.0)));
        assert_eq!(
            state.containers.selected().unwrap().cpu_pct,
            Some(42.0),
            "old-epoch sample dropped"
        );
        apply_engine_stats(&mut state, 2, 300, stats_update(Some(7.0)));
        assert_eq!(state.containers.selected().unwrap().cpu_pct, Some(7.0));
    }

    #[test]
    fn inventory_preserves_stats_within_epoch_and_resets_on_bump() {
        let mut state = monitor();
        seed(&mut state);
        apply_engine_stats(&mut state, 1, 100, stats_update(Some(55.0)));

        // Same-epoch inventory (rename upstream) keeps live gauges.
        apply_engine_inventory(&mut state, 1, vec![info("web-renamed")], 1_120_000);
        let row = state.containers.selected().unwrap();
        assert_eq!(row.name.as_ref(), "web-renamed");
        assert_eq!(row.cpu_pct, Some(55.0), "stats preserved within epoch");

        // New epoch: counters are meaningless, gauges reset honestly.
        apply_engine_health(&mut state, health(ConnectionState::Connected, 2));
        apply_engine_inventory(&mut state, 2, vec![info("web")], 1_180_000);
        let row = state.containers.selected().unwrap();
        assert_eq!(row.cpu_pct, None, "stats reset on epoch bump");
        assert_eq!(row.stats_epoch, 0);
    }

    #[test]
    fn disconnect_notifies_once_per_streak() {
        let mut state = monitor();
        seed(&mut state);
        apply_engine_health(&mut state, health(ConnectionState::Disconnected, 1));
        let after_first = state.notices.len();
        apply_engine_health(&mut state, health(ConnectionState::Disconnected, 1));
        assert_eq!(state.notices.len(), after_first, "no duplicate notices");
        assert!(after_first >= 1);
    }

    #[test]
    fn oom_event_marks_row_and_raises_critical_notice() {
        let mut state = monitor();
        seed(&mut state);
        let event = LifecycleEvent {
            epoch: 1,
            id: crate::app::state::ContainerId::new("aabbccdd0011"),
            action: LifecycleAction::OomKilled,
            exit_code: None,
            oom_killed: true,
            at_unix_ms: Some(1_100_000),
        };
        let changed = apply_engine_events(&mut state, 1, vec![event]);
        assert!(changed.redraw);
        assert!(state.containers.selected().unwrap().oom_killed);
        assert!(
            state.notices.iter().any(|n| n.text.contains("OOM-killed")),
            "notice raised: {:?}",
            state.notices
        );
    }

    #[test]
    fn destroyed_event_removes_row_immediately() {
        let mut state = monitor();
        seed(&mut state);
        let event = LifecycleEvent {
            epoch: 1,
            id: crate::app::state::ContainerId::new("aabbccdd0011"),
            action: LifecycleAction::Destroyed,
            exit_code: None,
            oom_killed: false,
            at_unix_ms: None,
        };
        apply_engine_events(&mut state, 1, vec![event]);
        assert_eq!(state.containers.total(), 0);
    }

    #[test]
    fn inventory_sanitizes_external_strings() {
        let mut state = monitor();
        apply_engine_health(&mut state, health(ConnectionState::Connected, 1));
        let mut hostile = info("bad\u{1}\u{202e}name");
        hostile.status = Arc::from("Up\u{7} evil");
        apply_engine_inventory(&mut state, 1, vec![hostile], 1_060_000);
        let row = state.containers.selected().unwrap();
        assert!(!row.name.chars().any(char::is_control), "controls neutralised");
        assert!(row.name.contains('?'));
        assert!(!row.status.chars().any(char::is_control));
    }

    #[test]
    fn tick_marks_engine_rows_stale_after_silence() {
        let mut state = monitor();
        seed(&mut state);
        state.now = 0;
        state.engine_last_ok = Some(0);
        // Connected but silent for > 3s (drives through the real update()).
        crate::app::update::update(&mut state, crate::app::event::AppEvent::Tick(3_001));
        let row = state.containers.selected().unwrap();
        assert!(row.stale, "silence ages the rows");
        assert!(state.engine_stale_notice_shown);
    }
}
