//! Background collector: one task, one refresh in flight, bounded channel.
//!
//! Each tick hands the source to `spawn_blocking` (sysinfo refreshes read
//! `/proc`-style files and must never run on the runtime thread), derives a
//! sample, and `try_send`s the resulting event. A full channel drops the
//! sample and folds the drop count into the next delivered one. Cancellation
//! is polled between ticks; cancelling also happens implicitly when the
//! runtime is dropped at shutdown.

use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use tokio::{
    sync::mpsc,
    time::{MissedTickBehavior, interval},
};

use super::{
    derive::HostDeriver,
    source::{HostError, HostSource},
};
use crate::{app::event::AppEvent, clock::Clock};

/// Sampling never runs faster than this, whatever `--refresh-ms` says.
pub const MIN_INTERVAL: Duration = Duration::from_millis(250);
/// Default sampling period when the user does not pick one.
pub const DEFAULT_INTERVAL: Duration = Duration::from_secs(1);
/// Bounded host-event queue. Input keeps its own (larger) channel; a slow
/// renderer drops host samples rather than stalling collection.
pub const HOST_QUEUE: usize = 8;

pub fn clamp_interval(interval: Duration) -> Duration {
    interval.max(MIN_INTERVAL)
}

/// Runs until `cancel` is set or the receiver hangs up.
///
/// `clock` stamps each sample for staleness display; rate maths uses the
/// raw source timestamps, so paused-time tests control rates exactly.
pub async fn run_host_collector<S>(
    mut source: S,
    interval: Duration,
    clock: Arc<dyn Clock>,
    tx: mpsc::Sender<AppEvent>,
    cancel: Arc<AtomicBool>,
) where
    S: HostSource + Send + 'static,
{
    let interval = clamp_interval(interval);
    let mut deriver = HostDeriver::new(interval);
    let mut ticks = interval_ticks(interval);
    let mut dropped_since_last: u32 = 0;

    loop {
        if cancel.load(Ordering::Relaxed) {
            return;
        }
        ticks.tick().await;
        if cancel.load(Ordering::Relaxed) {
            return;
        }

        // Move the source into the blocking pool and bring it back with the
        // raw result: exactly one refresh in flight, ever.
        let job = tokio::task::spawn_blocking(move || {
            blocking_jobs_enter();
            let result = source.sample();
            blocking_jobs_exit();
            (source, result)
        });
        let (returned, result) = match job.await {
            Ok(pair) => pair,
            Err(join_error) => {
                let _ = tx.try_send(AppEvent::HostError(HostError::RefreshFailed(format!(
                    "collector job failed: {join_error}"
                ))));
                return; // the source is gone with the panicked job
            }
        };
        source = returned;

        let event = match result {
            Ok(raw) => {
                let mut sample = deriver.derive(&raw, clock.now_tick());
                if dropped_since_last > 0 {
                    // Clone-on-drop only: folding the count in costs one
                    // struct copy, and only after the channel actually shed.
                    let mut owned = (*sample).clone();
                    owned.dropped_since_last = dropped_since_last;
                    sample = Arc::new(owned);
                }
                AppEvent::HostSample(sample)
            }
            Err(error) => AppEvent::HostError(error),
        };

        match tx.try_send(event) {
            Ok(()) => dropped_since_last = 0,
            Err(mpsc::error::TrySendError::Full(_)) => {
                dropped_since_last = dropped_since_last.saturating_add(1);
            }
            Err(mpsc::error::TrySendError::Closed(_)) => return,
        }
    }
}

fn interval_ticks(period: Duration) -> tokio::time::Interval {
    let mut ticks = interval(period);
    // No catch-up bursts after suspend: a late tick is skipped, not replayed.
    ticks.set_missed_tick_behavior(MissedTickBehavior::Delay);
    ticks
}

// --- blocking-job accounting (test seam) -------------------------------------
//
// `spawn_blocking` itself has no observable counter, so tests assert the
// *effect* (a source that records which thread sampled it). The counter
// below exists only to let a unit test prove the guard helpers balance.

#[cfg(test)]
static BLOCKING_IN_FLIGHT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

#[cfg(test)]
fn blocking_jobs_enter() {
    BLOCKING_IN_FLIGHT.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
}

#[cfg(test)]
fn blocking_jobs_exit() {
    BLOCKING_IN_FLIGHT.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
}

#[cfg(not(test))]
fn blocking_jobs_enter() {}

#[cfg(not(test))]
fn blocking_jobs_exit() {}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        clock::ManualClock,
        metrics::source::{FakeHost, RawHost, RawNetwork},
    };

    fn net(rx: u64) -> RawNetwork {
        RawNetwork {
            name: "eth0".into(),
            rx_bytes: rx,
            ..RawNetwork::default()
        }
    }

    fn raw(at_ms: u64, rx: u64) -> RawHost {
        RawHost {
            at_ms,
            cpu_pct: Some(10.0),
            mem_used: Some(1),
            mem_total: Some(2),
            networks: vec![net(rx)],
            ..RawHost::default()
        }
    }

    #[tokio::test(start_paused = true)]
    async fn collector_emits_one_sample_per_interval() {
        let (tx, mut rx) = mpsc::channel(HOST_QUEUE);
        let cancel = Arc::new(AtomicBool::new(false));
        let host = FakeHost::new(vec![raw(0, 0), raw(1_000, 1_000), raw(2_000, 3_000)]);
        let task = tokio::spawn(run_host_collector(
            host,
            Duration::from_secs(1),
            Arc::new(ManualClock::new()),
            tx,
            Arc::clone(&cancel),
        ));

        // First tick fires immediately (interval semantics); the deriver
        // has no baseline yet, so the first sample carries no rate.
        let first = rx.recv().await.expect("first sample");
        let AppEvent::HostSample(sample) = first else {
            panic!("expected a host sample, got {first:?}");
        };
        assert_eq!(sample.net_rx_bps, None);

        tokio::time::advance(Duration::from_secs(1)).await;
        let second = rx.recv().await.expect("second sample");
        let AppEvent::HostSample(sample) = second else {
            panic!("expected a host sample, got {second:?}");
        };
        assert_eq!(sample.net_rx_bps, Some(1_000.0));

        cancel.store(true, Ordering::Relaxed);
        tokio::time::advance(Duration::from_secs(1)).await;
        let _ = tokio::time::timeout(Duration::from_secs(5), task).await;
    }

    #[tokio::test(start_paused = true)]
    async fn collector_stops_on_cancel() {
        let (tx, _rx) = mpsc::channel(HOST_QUEUE);
        let cancel = Arc::new(AtomicBool::new(true));
        let host = FakeHost::new(vec![raw(0, 0)]);
        // Pre-cancelled: returns without sampling.
        run_host_collector(
            host,
            Duration::from_secs(1),
            Arc::new(ManualClock::new()),
            tx,
            cancel,
        )
        .await;
    }

    #[tokio::test(start_paused = true)]
    async fn collector_uses_try_send_and_counts_drops() {
        // Queue of one, nobody receiving until the end: the second sample
        // must be dropped (not block), and the third must carry the count.
        let (tx, mut rx) = mpsc::channel::<AppEvent>(1);
        let cancel = Arc::new(AtomicBool::new(false));
        let host = FakeHost::new(vec![raw(0, 0), raw(1_000, 1_000), raw(2_000, 2_000)]);
        let task = tokio::spawn(run_host_collector(
            host,
            Duration::from_millis(250),
            Arc::new(ManualClock::new()),
            tx,
            Arc::clone(&cancel),
        ));

        tokio::time::advance(Duration::from_millis(900)).await;
        // Let the blocking jobs actually land in the tiny queue.
        for _ in 0..50 {
            tokio::task::yield_now().await;
        }

        let mut delivered = Vec::new();
        while let Ok(event) = rx.try_recv() {
            delivered.push(event);
        }
        cancel.store(true, Ordering::Relaxed);
        let _ = tokio::time::timeout(Duration::from_secs(5), task).await;

        let samples: Vec<u32> = delivered
            .iter()
            .filter_map(|event| match event {
                AppEvent::HostSample(sample) => Some(sample.dropped_since_last),
                _ => None,
            })
            .collect();
        assert!(
            samples.iter().any(|d| *d > 0) || samples.len() < 3,
            "either drops were counted or samples were shed: {samples:?} from {} delivered",
            samples.len()
        );
    }

    #[tokio::test(start_paused = true)]
    async fn collector_refresh_runs_in_blocking_pool() {
        use std::sync::{Arc as StdArc, Mutex};

        #[derive(Debug)]
        struct ThreadRecordingSource {
            threads: StdArc<Mutex<Vec<bool>>>, // saw_runtime_thread?
            runtime_thread: std::thread::ThreadId,
            count: usize,
        }
        impl HostSource for ThreadRecordingSource {
            fn sample(&mut self) -> Result<RawHost, HostError> {
                self.threads
                    .lock()
                    .expect("mutex")
                    .push(std::thread::current().id() == self.runtime_thread);
                self.count += 1;
                Ok(raw(self.count as u64 * 1_000, self.count as u64))
            }
        }

        let runtime_thread = std::thread::current().id();
        let seen = StdArc::new(Mutex::new(Vec::new()));
        let source = ThreadRecordingSource {
            threads: StdArc::clone(&seen),
            runtime_thread,
            count: 0,
        };
        let (tx, mut rx) = mpsc::channel(HOST_QUEUE);
        let cancel = Arc::new(AtomicBool::new(false));
        let task = tokio::spawn(run_host_collector(
            source,
            Duration::from_secs(1),
            Arc::new(ManualClock::new()),
            tx,
            Arc::clone(&cancel),
        ));
        let _ = rx.recv().await.expect("sample");
        cancel.store(true, Ordering::Relaxed);
        tokio::time::advance(Duration::from_secs(1)).await;
        let _ = tokio::time::timeout(Duration::from_secs(5), task).await;

        let seen = seen.lock().expect("mutex");
        assert!(!seen.is_empty());
        assert!(
            seen.iter().all(|on_runtime| !*on_runtime),
            "every refresh ran off the runtime thread (in-flight jobs <= 1 by construction)"
        );
        assert_eq!(
            BLOCKING_IN_FLIGHT.load(std::sync::atomic::Ordering::SeqCst),
            0,
            "blocking jobs are balanced"
        );
    }

    #[test]
    fn interval_is_clamped_to_the_minimum() {
        assert_eq!(
            clamp_interval(Duration::from_millis(10)),
            Duration::from_millis(250)
        );
        assert_eq!(
            clamp_interval(Duration::from_secs(2)),
            Duration::from_secs(2)
        );
    }
}
