//! Collector scheduler tests: bounded concurrency, sweep deadlines, epoch
//! behaviour across reconnects, and the poll pipeline (health -> inventory
//! -> stats) against the scripted mock engine. A `DelayEngine` wrapper adds
//! latency + an in-flight gauge around the mock so timing properties are
//! observable without a real daemon.

use std::{
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use dockpulse::{
    app::{
        event::AppEvent,
        state::{ContainerId, ContainerState, Health},
    },
    clock::{Clock, ManualClock},
    collect::{
        CollectorConfig, EngineCollector,
        stats::{SweepConfig, sweep},
    },
    engine::stats::PrevSample,
    engine::{
        ContainerInfo, ContainerStatsRaw, Engine, EngineFuture, LifecycleAction, LifecycleEvent,
        NetworkCounters, mock::MockEngine,
    },
};
use tokio::sync::mpsc;

const ID_A: &str = "5b1e0c3a9d21abababababababababababababababababababababababababab";

/// Mock engine with per-call latency on `stats_once` and a concurrency gauge.
struct DelayEngine {
    inner: Arc<MockEngine>,
    delay: Duration,
    in_flight: AtomicUsize,
    max_seen: AtomicUsize,
}

impl DelayEngine {
    fn new(inner: Arc<MockEngine>, delay: Duration) -> Self {
        Self {
            inner,
            delay,
            in_flight: AtomicUsize::new(0),
            max_seen: AtomicUsize::new(0),
        }
    }

    fn max_seen(&self) -> usize {
        self.max_seen.load(Ordering::SeqCst)
    }
}

impl Engine for DelayEngine {
    fn ping(&self) -> EngineFuture<'_, dockpulse::engine::EngineInfo> {
        Box::pin(async move { self.inner.ping().await })
    }

    fn list_containers(&self) -> EngineFuture<'_, Vec<ContainerInfo>> {
        Box::pin(async move { self.inner.list_containers().await })
    }

    fn inspect_container<'a>(&'a self, id: &'a ContainerId) -> EngineFuture<'a, ContainerInfo> {
        Box::pin(async move { self.inner.inspect_container(id).await })
    }

    fn stats_once<'a>(&'a self, id: &'a ContainerId) -> EngineFuture<'a, ContainerStatsRaw> {
        Box::pin(async move {
            let now = self.in_flight.fetch_add(1, Ordering::SeqCst) + 1;
            self.max_seen.fetch_max(now, Ordering::SeqCst);
            tokio::time::sleep(self.delay).await;
            self.in_flight.fetch_sub(1, Ordering::SeqCst);
            self.inner.stats_once(id).await
        })
    }

    fn events_since(
        &self,
        since_unix_ms: Option<dockpulse::clock::UnixMs>,
        until_unix_ms: dockpulse::clock::UnixMs,
    ) -> EngineFuture<'_, Vec<LifecycleEvent>> {
        Box::pin(async move { self.inner.events_since(since_unix_ms, until_unix_ms).await })
    }
}

fn running(id: &str, name: &str) -> ContainerInfo {
    ContainerInfo {
        id: ContainerId::new(id),
        name: Arc::from(name),
        image: Arc::from("img:1"),
        state: ContainerState::Running,
        health: Health::Healthy,
        ..ContainerInfo::default()
    }
}

fn stats_raw(id: &str, cpu_total_ns: u64, system_ns: u64) -> ContainerStatsRaw {
    ContainerStatsRaw {
        id: ContainerId::new(id),
        read_at_unix_ms: 0,
        cpu_total_ns: Some(cpu_total_ns),
        system_ns: Some(system_ns),
        online_cpus: Some(8),
        mem_usage: Some(1_500_000_000),
        mem_cache: Some(500_000_000),
        mem_limit_raw: Some(2_147_483_648),
        mem_partial: false,
        networks: vec![NetworkCounters {
            name: Arc::from("eth0"),
            rx_bytes: Some(1_000_000),
            tx_bytes: Some(500_000),
            rx_packets: Some(800),
            tx_packets: Some(400),
        }],
        blk_read_bytes: Some(2_000_000),
        blk_write_bytes: Some(1_000_000),
        blk_read_ops: Some(100),
        blk_write_ops: Some(50),
    }
}

fn drain(rx: &mut mpsc::Receiver<AppEvent>) -> Vec<AppEvent> {
    let mut out = Vec::new();
    while let Ok(event) = rx.try_recv() {
        out.push(event);
    }
    out
}

#[tokio::test]
async fn max_in_flight_never_exceeds_limit() {
    let inner = Arc::new(MockEngine::new());
    let ids: Vec<ContainerId> = (0..20)
        .map(|i| ContainerId::new(&format!("{i:012x}")))
        .collect();
    for id in &ids {
        inner.set_stats(
            id.clone(),
            Ok(stats_raw(&id.0, 1_000_000_000, 40_000_000_000)),
        );
    }
    let engine = DelayEngine::new(inner, Duration::from_millis(40));
    let config = SweepConfig {
        max_in_flight: 8,
        request_timeout: Duration::from_secs(5),
        deadline: Duration::from_secs(10),
        host_mem_total: None,
    };
    let mut prev: std::collections::HashMap<ContainerId, PrevSample> =
        std::collections::HashMap::new();
    let outcome = sweep(&engine, &ids, &mut prev, 0, 1_000, &config).await;
    assert_eq!(outcome.updates.len(), 20, "every target swept");
    assert!(
        engine.max_seen() <= 8,
        "concurrency exceeded the cap: {}",
        engine.max_seen()
    );
    assert!(engine.max_seen() >= 2, "sweep actually parallelises");
}

#[tokio::test]
async fn sweep_deadline_abandons_slow_requests() {
    let inner = Arc::new(MockEngine::new());
    let ids: Vec<ContainerId> = (0..8)
        .map(|i| ContainerId::new(&format!("{i:012x}")))
        .collect();
    for id in &ids {
        inner.set_stats(id.clone(), Ok(stats_raw(&id.0, 1, 1)));
    }
    let engine = DelayEngine::new(inner, Duration::from_millis(600));
    let config = SweepConfig {
        max_in_flight: 8,
        request_timeout: Duration::from_secs(5),
        deadline: Duration::from_millis(150),
        host_mem_total: None,
    };
    let mut prev: std::collections::HashMap<ContainerId, PrevSample> =
        std::collections::HashMap::new();
    let started = std::time::Instant::now();
    let outcome = sweep(&engine, &ids, &mut prev, 0, 1_000, &config).await;
    let elapsed = started.elapsed();
    assert!(outcome.updates.is_empty(), "all slow requests abandoned");
    assert!(prev.is_empty(), "abandoned samples never touch baselines");
    assert!(
        elapsed < Duration::from_millis(500),
        "sweep respected its deadline: {elapsed:?}"
    );
    assert!(
        elapsed >= Duration::from_millis(140),
        "deadline actually waited: {elapsed:?}"
    );
}

#[tokio::test]
async fn collector_poll_sends_health_inventory_then_stats() {
    let engine = MockEngine::new();
    engine.set_containers(vec![running(ID_A, "web")]);
    engine.set_stats(
        ContainerId::new(ID_A),
        Ok(stats_raw(ID_A, 2_500_000_000, 40_000_000_000)),
    );
    let clock = Arc::new(ManualClock::new());
    clock.set_unix(1_700_000_000_000);
    let dyn_clock: Arc<dyn Clock> = clock.clone();
    let mut collector = EngineCollector::new(
        CollectorConfig::new(Duration::from_secs(1), None),
        dyn_clock,
    );
    let (tx, mut rx) = mpsc::channel(64);

    collector.poll_once(&engine, &tx).await;
    let events = drain(&mut rx);
    assert!(
        matches!(
            events.first(),
            Some(AppEvent::EngineHealth(h)) if h.state == dockpulse::engine::ConnectionState::Connected && h.epoch == 1
        ),
        "first event is Connected epoch 1: {events:?}"
    );
    let inventory = events
        .iter()
        .find_map(|e| match e {
            AppEvent::EngineInventory {
                epoch, containers, ..
            } if *epoch == 1 => Some(containers.clone()),
            _ => None,
        })
        .expect("inventory sent");
    assert_eq!(inventory.len(), 1);
    assert_eq!(inventory[0].name.as_ref(), "web");
    let stats = events
        .iter()
        .find_map(|e| match e {
            AppEvent::EngineStats { epoch, updates, .. } if *epoch == 1 => Some(updates.clone()),
            _ => None,
        })
        .expect("stats sent");
    assert_eq!(stats[0].metrics.mem_used, Some(1_000_000_000));
    assert_eq!(
        stats[0].metrics.cpu_pct, None,
        "first sample has no baseline"
    );

    // Second cycle: +250ms CPU over +1s system on 8 cores -> 200%.
    clock.advance(1_000);
    engine.set_stats(
        ContainerId::new(ID_A),
        Ok(stats_raw(ID_A, 2_750_000_000, 41_000_000_000)),
    );
    collector.poll_once(&engine, &tx).await;
    let events2 = drain(&mut rx);
    let stats2 = events2
        .iter()
        .find_map(|e| match e {
            AppEvent::EngineStats { updates, .. } => Some(updates.clone()),
            _ => None,
        })
        .expect("second stats sent");
    assert_eq!(stats2[0].metrics.cpu_pct, Some(200.0));
}

#[tokio::test]
async fn reconnect_bumps_epoch_once_and_resets_baselines() {
    let engine = MockEngine::new();
    engine.set_containers(vec![running(ID_A, "web")]);
    engine.set_stats(
        ContainerId::new(ID_A),
        Ok(stats_raw(ID_A, 2_500_000_000, 40_000_000_000)),
    );
    let clock = Arc::new(ManualClock::new());
    clock.set_unix(1_700_000_000_000);
    let dyn_clock: Arc<dyn Clock> = clock.clone();
    let mut collector = EngineCollector::new(
        CollectorConfig::new(Duration::from_secs(1), None),
        dyn_clock,
    );
    let (tx, mut rx) = mpsc::channel(64);

    collector.poll_once(&engine, &tx).await;
    assert_eq!(collector.epoch(), 1);
    drain(&mut rx);

    // Three consecutive connection failures: Degraded, Degraded, Disconnected.
    engine.fail_next_calls(
        3,
        dockpulse::engine::EngineError::Unavailable("down".into()),
    );
    for _ in 0..3 {
        collector.poll_once(&engine, &tx).await;
    }
    assert!(
        !collector.is_connected(),
        "third failure drops the connection"
    );

    // Recovery: exactly one epoch bump, baselines cleared (cpu None again).
    collector.poll_once(&engine, &tx).await;
    assert_eq!(collector.epoch(), 2);
    let events = drain(&mut rx);
    let connected_v2 = events
        .iter()
        .filter(|e| {
            matches!(
                e,
                AppEvent::EngineHealth(h)
                    if h.state == dockpulse::engine::ConnectionState::Connected && h.epoch == 2
            )
        })
        .count();
    assert_eq!(connected_v2, 1, "epoch bumped exactly once: {events:?}");
    let stats = events
        .iter()
        .rev()
        .find_map(|e| match e {
            AppEvent::EngineStats { updates, .. } => Some(updates.clone()),
            _ => None,
        })
        .expect("stats after reconnect");
    assert_eq!(
        stats[0].metrics.cpu_pct, None,
        "new epoch starts without a baseline (no spike)"
    );
}

#[tokio::test]
async fn died_event_flags_inspect_on_next_poll() {
    let engine = MockEngine::new();
    engine.set_containers(vec![running(ID_A, "web")]);
    engine.set_stats(
        ContainerId::new(ID_A),
        Ok(stats_raw(ID_A, 2_500_000_000, 40_000_000_000)),
    );
    let clock = Arc::new(ManualClock::new());
    clock.set_unix(1_700_000_000_000);
    let dyn_clock: Arc<dyn Clock> = clock.clone();
    let mut collector = EngineCollector::new(
        CollectorConfig::new(Duration::from_secs(1), None),
        dyn_clock,
    );
    let (tx, mut rx) = mpsc::channel(64);

    collector.poll_once(&engine, &tx).await;
    drain(&mut rx);
    assert_eq!(
        engine.calls("inspect_container"),
        1,
        "new container inspected"
    );

    let mut exited = running(ID_A, "web");
    exited.state = ContainerState::Exited;
    exited.exit_code = Some(3);
    engine.set_inspect(ContainerId::new(ID_A), Ok(exited));
    engine.push_events(vec![LifecycleEvent {
        epoch: 0,
        id: ContainerId::new(ID_A),
        action: LifecycleAction::Died,
        exit_code: Some(3),
        oom_killed: false,
        at_unix_ms: Some(1_700_000_000_500),
    }]);

    clock.advance(1_000);
    collector.poll_once(&engine, &tx).await;
    let events = drain(&mut rx);
    assert!(
        events.iter().any(|e| matches!(
            e,
            AppEvent::EngineEvents { events, .. }
                if events.iter().any(|ev| ev.action == LifecycleAction::Died)
        )),
        "die event forwarded: {events:?}"
    );
    let inventory = events
        .iter()
        .find_map(|e| match e {
            AppEvent::EngineInventory { containers, .. } => Some(containers.clone()),
            _ => None,
        })
        .expect("inventory on second poll");
    assert_eq!(inventory[0].state, ContainerState::Exited);
    assert_eq!(inventory[0].exit_code, Some(3));
    assert_eq!(
        engine.calls("inspect_container"),
        2,
        "the Died event forced a fresh inspect"
    );
}

#[tokio::test]
async fn vanished_stats_target_flags_inspect_and_skips_update() {
    let engine = MockEngine::new();
    engine.set_containers(vec![running(ID_A, "web")]);
    engine.set_stats(
        ContainerId::new(ID_A),
        Ok(stats_raw(ID_A, 2_500_000_000, 40_000_000_000)),
    );
    let clock = Arc::new(ManualClock::new());
    clock.set_unix(1_700_000_000_000);
    let dyn_clock: Arc<dyn Clock> = clock.clone();
    let mut collector = EngineCollector::new(
        CollectorConfig::new(Duration::from_secs(1), None),
        dyn_clock,
    );
    let (tx, mut rx) = mpsc::channel(64);

    collector.poll_once(&engine, &tx).await;
    drain(&mut rx);

    engine.set_stats(
        ContainerId::new(ID_A),
        Err(dockpulse::engine::EngineError::NotFound("gone".into())),
    );
    clock.advance(1_000);
    collector.poll_once(&engine, &tx).await;
    let events = drain(&mut rx);
    assert!(
        !events
            .iter()
            .any(|e| matches!(e, AppEvent::EngineStats { .. })),
        "no stats update for a vanished target: {events:?}"
    );
    assert_eq!(
        engine.calls("inspect_container"),
        1,
        "flag applies next cycle, not this inventory"
    );

    clock.advance(1_000);
    collector.poll_once(&engine, &tx).await;
    assert_eq!(
        engine.calls("inspect_container"),
        2,
        "next poll re-inspects the vanished target"
    );
}
