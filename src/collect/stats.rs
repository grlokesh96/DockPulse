//! One-shot stats sweep over every running container. Bounded concurrency
//! (never more than `max_in_flight` requests outstanding), a hard deadline
//! at 80% of the cycle interval, and per-request timeouts capped by the
//! remaining budget. Slow or missing containers simply miss this cycle —
//! their previous counters stay put and the derivation gap rule suppresses
//! the resulting rate spike next cycle.

use std::{
    collections::{HashMap, HashSet},
    time::Duration,
};

use futures_util::future::join_all;

use crate::{
    app::state::ContainerId,
    clock::TickMs,
    engine::{
        ContainerStatUpdate, Engine, EngineError,
        stats::{PrevSample, derive, next_prev},
    },
};

pub struct SweepConfig {
    /// Hard ceiling on simultaneous stats requests (spec: 8).
    pub max_in_flight: usize,
    /// Per-request timeout before the sweep deadline applies.
    pub request_timeout: Duration,
    /// Whole-sweep budget (spec: 80% of the cycle interval).
    pub deadline: Duration,
    /// Host total memory for unlimited-limit detection (`None` = unknown).
    pub host_mem_total: Option<u64>,
}

impl SweepConfig {
    pub fn new(interval: Duration, request_timeout: Duration) -> Self {
        Self {
            max_in_flight: 8,
            request_timeout,
            deadline: interval.mul_f64(0.8).max(Duration::from_millis(1)),
            host_mem_total: None,
        }
    }
}

pub struct SweepOutcome {
    pub updates: Vec<ContainerStatUpdate>,
    /// Ids the engine no longer knows (reconciled next inventory).
    pub not_found: Vec<ContainerId>,
    /// First connection-class failure; the caller records it and stops.
    pub fatal: Option<EngineError>,
}

/// Sweeps `targets` in list order, at most `max_in_flight` at a time.
/// `prev` is updated in place for every accepted sample (including resets,
/// which re-baseline immediately). Abandoned requests leave `prev` untouched.
pub async fn sweep(
    engine: &dyn Engine,
    targets: &[ContainerId],
    prev: &mut HashMap<ContainerId, PrevSample>,
    at_ms: TickMs,
    expected_interval_ms: u64,
    config: &SweepConfig,
) -> SweepOutcome {
    let started = tokio::time::Instant::now();
    let mut updates = Vec::with_capacity(targets.len());
    let mut not_found = Vec::new();
    let mut fatal: Option<EngineError> = None;

    let chunk_size = config.max_in_flight.max(1);
    for chunk in targets.chunks(chunk_size) {
        if fatal.is_some() {
            break;
        }
        let remaining = config.deadline.saturating_sub(started.elapsed());
        if remaining.is_zero() {
            break;
        }
        let per_call = remaining.min(config.request_timeout);
        let futures = chunk.iter().map(|id| {
            let id = id.clone();
            async move {
                let result = tokio::time::timeout(per_call, engine.stats_once(&id)).await;
                (id, result)
            }
        });
        for (id, result) in join_all(futures).await {
            match result {
                Ok(Ok(raw)) => {
                    if raw.id != id {
                        // Mismatched echo: never attribute counters wrongly.
                        continue;
                    }
                    let metrics = derive(
                        &raw,
                        prev.get(&id),
                        at_ms,
                        expected_interval_ms,
                        config.host_mem_total,
                    );
                    prev.insert(id.clone(), next_prev(&raw, at_ms));
                    updates.push(ContainerStatUpdate { id, metrics });
                }
                Ok(Err(EngineError::NotFound(_))) => {
                    prev.remove(&id);
                    not_found.push(id);
                }
                Ok(Err(error)) if error.is_connection_failure() => {
                    if fatal.is_none() {
                        fatal = Some(error);
                    }
                }
                Ok(Err(_)) => {}
                Err(_) => {
                    // Deadline/timeout abandonment: retry next cycle.
                }
            }
        }
    }

    SweepOutcome {
        updates,
        not_found,
        fatal,
    }
}

/// Drops baselines for containers that left the inventory.
pub fn prune(prev: &mut HashMap<ContainerId, PrevSample>, live: &HashSet<ContainerId>) {
    prev.retain(|id, _| live.contains(id));
}
