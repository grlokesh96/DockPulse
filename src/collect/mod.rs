//! Engine collector: the only task that talks to the container engine.
//!
//! One sequential poll loop per connection — ping (on (re)connect), events,
//! inventory, stats — so epochs, baselines, and the event cursor can never
//! race each other. Results flow to the UI thread as `AppEvent`s over a
//! bounded channel with `try_send` (drop when saturated; the next cycle
//! re-sends truth). Connection failures drive `engine::health`'s backoff
//! machine; per-container failures degrade locally only.

pub mod events;
pub mod inventory;
pub mod stats;

use std::{
    collections::{HashMap, HashSet},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::Duration,
};

use tokio::sync::mpsc;

use crate::{
    app::{event::AppEvent, state::ContainerId},
    clock::{Clock, TickMs},
    engine::{
        discovery::{connect_source, EngineSource},
        health::HealthMachine,
        stats::PrevSample,
        ConnectionState, ContainerInfo, Engine, EngineError, EngineHealth,
    },
};

/// Bounded engine channel. The UI drains up to 256 events per batch, so this
/// only fills when the UI is wedged — in which case dropping beats blocking.
pub const ENGINE_QUEUE: usize = 64;

/// Per-request engine timeout (also the connect timeout in the adapter).
pub const REQUEST_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Debug, Clone)]
pub struct CollectorConfig {
    /// Cycle cadence (the CLI refresh interval in monitor mode).
    pub interval: Duration,
    pub host_mem_total: Option<u64>,
}

impl CollectorConfig {
    pub fn new(interval: Duration, host_mem_total: Option<u64>) -> Self {
        Self {
            interval,
            host_mem_total,
        }
    }

    fn sweep_config(&self) -> stats::SweepConfig {
        let mut config = stats::SweepConfig::new(self.interval, REQUEST_TIMEOUT);
        config.host_mem_total = self.host_mem_total;
        config
    }
}

impl Default for CollectorConfig {
    fn default() -> Self {
        Self {
            interval: Duration::from_secs(1),
            host_mem_total: None,
        }
    }
}

/// What a poll asks the production loop to do next.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PollOutcome {
    /// Cycle finished; sleep one interval, then poll again.
    CycleComplete,
    /// Something failed; sleep the given delay. The loop additionally drops
    /// to a fresh connect when `is_connected()` turned false.
    RetryAfter(Duration),
}

/// Signature of the last health snapshot actually sent to the UI. Snapshots
/// are resent only when something visible changed.
#[derive(Debug, PartialEq)]
struct HealthSig {
    state: ConnectionState,
    epoch: u32,
    failures: u32,
    message: Option<String>,
}

impl HealthSig {
    fn of(health: &EngineHealth) -> Self {
        Self {
            state: health.state,
            epoch: health.epoch,
            failures: health.consecutive_failures,
            message: health.message.clone(),
        }
    }
}

/// Stateful collector. Owns the health machine, stats baselines, last
/// inventory, pending-inspect set, and event cursor for one connection
/// lifecycle. `poll_once` is the unit-testable seam.
pub struct EngineCollector {
    config: CollectorConfig,
    clock: Arc<dyn Clock>,
    machine: HealthMachine,
    connected: bool,
    epoch: u32,
    prev: HashMap<ContainerId, PrevSample>,
    known: HashMap<ContainerId, ContainerInfo>,
    inspect_needed: HashSet<ContainerId>,
    event_cursor: Option<crate::clock::UnixMs>,
    last_health_sig: Option<HealthSig>,
}

impl EngineCollector {
    pub fn new(config: CollectorConfig, clock: Arc<dyn Clock>) -> Self {
        Self {
            config,
            clock,
            machine: HealthMachine::new(),
            connected: false,
            epoch: 0,
            prev: HashMap::new(),
            known: HashMap::new(),
            inspect_needed: HashSet::new(),
            event_cursor: None,
            last_health_sig: None,
        }
    }

    pub const fn is_connected(&self) -> bool {
        self.connected
    }

    pub const fn epoch(&self) -> u32 {
        self.epoch
    }

    fn send(&self, tx: &mpsc::Sender<AppEvent>, event: AppEvent) {
        // Bounded channel: drop under saturation rather than blocking the
        // collector (and with it, reconnect timing) behind the UI.
        let _ = tx.try_send(event);
    }

    fn send_health_if_changed(&mut self, tx: &mpsc::Sender<AppEvent>, health: &EngineHealth) {
        let sig = HealthSig::of(health);
        if self.last_health_sig.as_ref() != Some(&sig) {
            self.last_health_sig = Some(sig);
            self.send(tx, AppEvent::EngineHealth(health.clone()));
        }
    }

    /// Records a successful round-trip. First success after a disconnect
    /// bumps the epoch once and resets all per-connection state.
    fn record_success(&mut self, tx: &mpsc::Sender<AppEvent>, at_ms: TickMs) {
        let (snapshot, bumped) = self.machine.on_success(at_ms);
        if let Some(epoch) = bumped {
            self.epoch = epoch;
            self.prev.clear();
            self.known.clear();
            self.inspect_needed.clear();
            self.event_cursor = Some(self.clock.now_unix());
        }
        self.connected = true;
        self.send_health_if_changed(tx, &snapshot);
    }

    /// Records a failure and returns the retry delay. Severe states
    /// (Disconnected/Error/Incompatible) mark the collector disconnected so
    /// the next poll re-pings before trusting the engine again.
    fn record_failure(
        &mut self,
        tx: &mpsc::Sender<AppEvent>,
        error: &EngineError,
        at_ms: TickMs,
    ) -> Duration {
        let (snapshot, delay) = self.machine.on_failure(error, at_ms);
        if !snapshot.state.is_connected()
            && !matches!(snapshot.state, ConnectionState::Reconnecting)
        {
            self.connected = false;
        }
        self.send_health_if_changed(tx, &snapshot);
        delay
    }

    /// Records a connect-phase failure (no engine handle exists yet).
    /// Returns the backoff delay before reconnecting.
    pub fn record_connect_failure(
        &mut self,
        tx: &mpsc::Sender<AppEvent>,
        error: &EngineError,
    ) -> Duration {
        self.connected = false;
        let delay = self.record_failure(tx, error, self.clock.now_tick());
        delay
    }

    /// One poll cycle against `engine`. See module docs for phase order.
    pub async fn poll_once(
        &mut self,
        engine: &dyn Engine,
        tx: &mpsc::Sender<AppEvent>,
    ) -> PollOutcome {
        let at_ms = self.clock.now_tick();
        let timeout = REQUEST_TIMEOUT;

        // (Re)connect gate: prove liveness before trusting anything else.
        if !self.connected {
            match bounded_call(timeout, engine.ping()).await {
                Ok(_) => self.record_success(tx, at_ms),
                Err(error) => {
                    let delay = self.record_failure(tx, &error, at_ms);
                    return PollOutcome::RetryAfter(delay);
                }
            }
        }

        // 1. Events: advance the cursor and flag inspections.
        let until_unix = self.clock.now_unix();
        match events::poll_events(engine, self.event_cursor, until_unix, timeout).await {
            Ok(mut polled) => {
                for event in &mut polled {
                    event.epoch = self.epoch;
                    if event.action.needs_inspect() {
                        self.inspect_needed.insert(event.id.clone());
                    }
                }
                self.event_cursor = Some(until_unix);
                self.record_success(tx, at_ms);
                if !polled.is_empty() {
                    self.send(
                        tx,
                        AppEvent::EngineEvents {
                            epoch: self.epoch,
                            events: polled,
                        },
                    );
                }
            }
            Err(error) if error.is_connection_failure() => {
                let delay = self.record_failure(tx, &error, at_ms);
                return PollOutcome::RetryAfter(delay);
            }
            Err(_) => {}
        }

        // 2. Inventory (list + targeted inspects).
        match inventory::fetch_inventory(engine, &self.known, &self.inspect_needed, timeout)
            .await
        {
            Ok(outcome) => {
                self.record_success(tx, at_ms);
                for id in &outcome.retry_inspect {
                    self.inspect_needed.insert(id.clone());
                }
                let live: HashSet<ContainerId> =
                    outcome.containers.iter().map(|c| c.id.clone()).collect();
                self.known = outcome
                    .containers
                    .iter()
                    .map(|c| (c.id.clone(), c.clone()))
                    .collect();
                self.inspect_needed.retain(|id| live.contains(id));
                stats::prune(&mut self.prev, &live);
                self.send(
                    tx,
                    AppEvent::EngineInventory {
                        epoch: self.epoch,
                        containers: outcome.containers,
                        now_unix_ms: until_unix,
                    },
                );
            }
            Err(error) if error.is_connection_failure() => {
                let delay = self.record_failure(tx, &error, at_ms);
                return PollOutcome::RetryAfter(delay);
            }
            Err(_) => {}
        }

        // 3. Stats sweep over running containers from the last inventory.
        let targets: Vec<ContainerId> = self
            .known
            .values()
            .filter(|info| info.state.wants_stats())
            .map(|info| info.id.clone())
            .collect();
        if !targets.is_empty() {
            let expected_ms = u64::try_from(self.config.interval.as_millis()).unwrap_or(1_000);
            let outcome = stats::sweep(
                engine,
                &targets,
                &mut self.prev,
                at_ms,
                expected_ms,
                &self.config.sweep_config(),
            )
            .await;
            for id in &outcome.not_found {
                self.inspect_needed.insert(id.clone());
            }
            if !outcome.updates.is_empty() {
                self.send(
                    tx,
                    AppEvent::EngineStats {
                        epoch: self.epoch,
                        at_ms,
                        updates: outcome.updates,
                    },
                );
            }
            if let Some(error) = outcome.fatal {
                let delay = self.record_failure(tx, &error, at_ms);
                return PollOutcome::RetryAfter(delay);
            }
            self.record_success(tx, at_ms);
        }

        PollOutcome::CycleComplete
    }
}

async fn bounded_call<T>(
    timeout: Duration,
    future: impl std::future::Future<Output = Result<T, EngineError>>,
) -> Result<T, EngineError> {
    match tokio::time::timeout(timeout, future).await {
        Ok(result) => result,
        Err(_) => Err(EngineError::Timeout),
    }
}

/// Production loop: connect (with health-machine backoff), poll until the
/// connection is declared lost, repeat. Runs until `cancel` is set or the
/// UI drops the receiver. `source` decides the endpoint: a fixed one
/// (legacy/test paths) or discovery by `--engine` selection — the
/// collector re-probes on every reconnect cycle in discovery mode, so
/// a daemon that comes back (or a socket that appears) is picked up
/// without an app restart.
pub async fn run_engine_collector(
    source: EngineSource,
    config: CollectorConfig,
    clock: Arc<dyn Clock>,
    tx: mpsc::Sender<AppEvent>,
    cancel: Arc<AtomicBool>,
) {
    let mut collector = EngineCollector::new(config.clone(), clock);
    while !cancel.load(Ordering::Relaxed) {
        // An unparseable fixed endpoint is a configuration error: report
        // it through the health machine (slow fixed retry) like any other
        // connection failure instead of crashing the collector task.
        if let EngineSource::Fixed(Err(error)) = &source {
            let delay = collector.record_connect_failure(&tx, error);
            if sleep_or_cancel(delay, &cancel).await {
                return;
            }
            continue;
        }
        let engine = match tokio::time::timeout(REQUEST_TIMEOUT, connect_source(&source)).await {
            Ok(Ok((engine, _endpoint))) => engine,
            Ok(Err(error)) => {
                let delay = collector.record_connect_failure(&tx, &error);
                if sleep_or_cancel(delay, &cancel).await {
                    return;
                }
                continue;
            }
            Err(_) => {
                let delay =
                    collector.record_connect_failure(&tx, &EngineError::Timeout);
                if sleep_or_cancel(delay, &cancel).await {
                    return;
                }
                continue;
            }
        };

        loop {
            if cancel.load(Ordering::Relaxed) {
                return;
            }
            match collector.poll_once(engine.as_ref(), &tx).await {
                PollOutcome::CycleComplete => {
                    if sleep_or_cancel(config.interval, &cancel).await {
                        return;
                    }
                }
                PollOutcome::RetryAfter(delay) => {
                    if sleep_or_cancel(delay, &cancel).await {
                        return;
                    }
                    if !collector.is_connected() {
                        break;
                    }
                }
            }
        }
    }
}

async fn sleep_or_cancel(duration: Duration, cancel: &AtomicBool) -> bool {
    let mut slept = Duration::ZERO;
    let step = Duration::from_millis(50);
    while slept < duration {
        if cancel.load(Ordering::Relaxed) {
            return true;
        }
        let remaining = duration - slept;
        tokio::time::sleep(step.min(remaining)).await;
        slept += step;
    }
    cancel.load(Ordering::Relaxed)
}
