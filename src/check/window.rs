//! Bounded headless sampling window (Phase 07 Task 2).
//!
//! Drives the production [`EngineCollector`] poll loop directly —
//! ping/events/inventory/stats in the Phase 03 order, one sequential
//! loop — applying every emitted [`AppEvent`] to the caller's
//! `AppState` through the shared reducer. No second collection path,
//! no terminal, and a hard deadline: a round in flight is abandoned
//! (`tokio::time::timeout`) and sleeps are clipped to what remains.

use std::{collections::HashSet, sync::Arc, time::Duration};

use tokio::sync::mpsc;

use crate::{
    app::{
        event::AppEvent,
        state::{AppState, ContainerId},
        update::update,
    },
    clock::{Clock, RealClock},
    collect::{CollectorConfig, EngineCollector},
    engine::Engine,
};

#[derive(Debug, Clone)]
pub struct WindowConfig {
    /// Poll cadence (the CLI refresh interval, clamped by the caller).
    pub interval: Duration,
    /// Target number of poll rounds.
    pub rounds: usize,
    /// Hard bound for the whole window, from sampler start.
    pub deadline: Duration,
    /// Host memory total for limit-less container percentages.
    pub host_mem_total: Option<u64>,
}

#[derive(Debug, Default)]
pub struct WindowSamples {
    /// Poll rounds that ran to completion (deadline may cut this short).
    pub rounds_completed: usize,
    /// Distinct container ids seen in any inventory.
    pub containers_seen: HashSet<ContainerId>,
    /// Distinct container ids with at least one stats sample.
    pub evaluated: HashSet<ContainerId>,
    /// The engine reported a connected state at least once.
    pub engine_connected: bool,
}

fn apply_tracked(state: &mut AppState, event: AppEvent, samples: &mut WindowSamples) {
    match &event {
        AppEvent::EngineHealth(health) => {
            if health.state.is_connected() {
                samples.engine_connected = true;
            }
        }
        AppEvent::EngineInventory { containers, .. } => {
            for container in containers {
                samples.containers_seen.insert(container.id.clone());
            }
        }
        AppEvent::EngineStats { updates, .. } => {
            for update in updates {
                samples.evaluated.insert(update.id.clone());
            }
        }
        _ => {}
    }
    update(state, event);
}

fn drain(
    state: &mut AppState,
    rx: &mut mpsc::Receiver<AppEvent>,
    samples: &mut WindowSamples,
) {
    // poll_once/host tasks enqueue synchronously before returning, so a
    // non-blocking drain sees everything this round produced.
    while let Ok(event) = rx.try_recv() {
        apply_tracked(state, event, samples);
    }
}

/// Samples `rounds` poll cycles from `engine` into `state`, bounded by
/// `config.deadline`. Returns engine-unavailable as an error (never a
/// timeout lookalike): if the engine never reported connected, the
/// caller must exit 2 rather than "pass" on empty evidence. A deadline
/// cut after at least one connected round returns the partial samples;
/// the caller judges evidence sufficiency.
pub async fn sample_window(
    engine: &dyn Engine,
    state: &mut AppState,
    tx: &mpsc::Sender<AppEvent>,
    rx: &mut mpsc::Receiver<AppEvent>,
    config: &WindowConfig,
) -> Result<WindowSamples, String> {
    let clock: Arc<dyn Clock> = Arc::new(RealClock::new());
    let tick_clock = Arc::clone(&clock);
    let mut collector = EngineCollector::new(
        CollectorConfig::new(config.interval, config.host_mem_total),
        clock,
    );
    let deadline = tokio::time::Instant::now() + config.deadline;
    let mut samples = WindowSamples::default();

    for round in 0..config.rounds {
        let now = tokio::time::Instant::now();
        if now >= deadline {
            break;
        }
        match tokio::time::timeout(
            deadline.duration_since(now),
            collector.poll_once(engine, tx),
        )
        .await
        {
            Ok(_) => samples.rounds_completed += 1,
            Err(_) => break, // hard deadline inside a poll; keep partials.
        }
        drain(state, rx, &mut samples);
        // Diagnostics evaluate on Tick cadence in the reducer (every
        // fifth tick); the TUI loop supplies ticks from its terminal
        // loop, so the headless window ticks once per round on the
        // collector clock — same reducer, same cadence semantics.
        update(state, AppEvent::Tick(tick_clock.now_tick()));
        if round + 1 < config.rounds {
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            if remaining.is_zero() {
                break;
            }
            tokio::time::sleep(config.interval.min(remaining)).await;
        }
    }
    drain(state, rx, &mut samples);

    if !samples.engine_connected {
        return Err("container engine unavailable".to_owned());
    }
    Ok(samples)
}
