//! Connection health state machine with bounded exponential backoff.
//!
//! The collector drives this machine from engine call outcomes; the UI only
//! reads the resulting [`EngineHealth`] snapshots. Epoch rule: the epoch
//! bumps exactly once per (re)connection — including the first — and never
//! for `Degraded -> Connected` recoveries inside one connection.

use std::time::Duration;

use crate::clock::TickMs;

use super::{ConnectionState, EngineError, EngineHealth};

/// First retry delay.
pub const BACKOFF_BASE: Duration = Duration::from_secs(1);
/// Hard cap for the exponential part (also the fixed forbidden retry).
pub const BACKOFF_CAP: Duration = Duration::from_secs(30);
/// Fixed probe interval after a permission failure: retrying faster cannot
/// fix the socket group, and hammering would only spam the daemon.
pub const FORBIDDEN_RETRY: Duration = Duration::from_secs(30);
/// Consecutive failures before a connected engine degrades, then drops.
pub const FAILURE_THRESHOLD: u32 = 3;

/// Deterministic ±20% jitter over exponential backoff (LCG, fixed seed
/// default) so tests are exact and retries never synchronize.
#[derive(Debug, Clone)]
pub struct JitterBackoff {
    attempt: u32,
    state: u64,
}

impl JitterBackoff {
    pub fn new(seed: u64) -> Self {
        Self {
            attempt: 0,
            state: seed.max(1),
        }
    }

    pub fn reset(&mut self) {
        self.attempt = 0;
    }

    fn next_rand(&mut self) -> u64 {
        // Knuth MMIX LCG constants.
        self.state = self
            .state
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        self.state >> 33
    }

    /// Next delay: `min(cap, base * 2^attempt)` scaled by a deterministic
    /// jitter factor in `[0.8, 1.2)`.
    pub fn next_delay(&mut self) -> Duration {
        let shift = self.attempt.min(10);
        let base_ms = BACKOFF_BASE.as_millis() as u64;
        let exp_ms = base_ms.saturating_mul(1u64 << shift);
        let capped = exp_ms.min(BACKOFF_CAP.as_millis() as u64);
        let jitter_permille = 800 + (self.next_rand() % 400);
        let ms = capped.saturating_mul(jitter_permille) / 1_000;
        self.attempt = self.attempt.saturating_add(1);
        Duration::from_millis(ms.max(1))
    }
}

impl Default for JitterBackoff {
    fn default() -> Self {
        Self::new(0x9E37_79B9_7F4A_7C15)
    }
}

/// The machine. `state` mirrors the snapshot's connection state.
#[derive(Debug, Clone)]
pub struct HealthMachine {
    state: ConnectionState,
    epoch: u32,
    failures: u32,
    ever_connected: bool,
    last_success_ms: Option<TickMs>,
    backoff: JitterBackoff,
}

impl HealthMachine {
    pub fn new() -> Self {
        Self {
            state: ConnectionState::Connecting,
            epoch: 0,
            failures: 0,
            ever_connected: false,
            last_success_ms: None,
            backoff: JitterBackoff::default(),
        }
    }

    pub const fn state(&self) -> ConnectionState {
        self.state
    }

    pub const fn epoch(&self) -> u32 {
        self.epoch
    }

    pub const fn failures(&self) -> u32 {
        self.failures
    }

    pub fn snapshot(&self) -> EngineHealth {
        EngineHealth {
            state: self.state,
            epoch: self.epoch,
            last_success_ms: self.last_success_ms,
            consecutive_failures: self.failures,
            retry_after_ms: None,
            message: None,
        }
    }

    /// Records a success at `at_ms`. Returns the snapshot and, when this
    /// success (re)connected the engine, the new epoch (bumped once).
    pub fn on_success(&mut self, at_ms: TickMs) -> (EngineHealth, Option<u32>) {
        let reconnecting = matches!(
            self.state,
            ConnectionState::Connecting
                | ConnectionState::Reconnecting
                | ConnectionState::Disconnected
                | ConnectionState::Error
                | ConnectionState::Disabled
        );
        self.failures = 0;
        self.backoff.reset();
        self.last_success_ms = Some(at_ms);
        self.state = ConnectionState::Connected;
        let bumped = if reconnecting || !self.ever_connected {
            self.epoch = self.epoch.saturating_add(1);
            Some(self.epoch)
        } else {
            None
        };
        self.ever_connected = true;
        let mut snap = self.snapshot();
        snap.last_success_ms = Some(at_ms);
        (snap, bumped)
    }

    /// Records a failure. Returns the snapshot plus how long the collector
    /// should wait before probing again. Per-container failures
    /// (`NotFound`, malformed single responses) leave health untouched.
    pub fn on_failure(&mut self, error: &EngineError, at_ms: TickMs) -> (EngineHealth, Duration) {
        let _ = at_ms;
        if !error.is_connection_failure() {
            return (self.snapshot(), Duration::ZERO);
        }
        self.failures = self.failures.saturating_add(1);

        let (state, delay) = match error {
            EngineError::Forbidden(_) | EngineError::Incompatible(_) => {
                // Slow, fixed retry: configuration/permission problems do
                // not heal by probing faster.
                let state = if matches!(error, EngineError::Incompatible(_)) {
                    ConnectionState::Incompatible
                } else {
                    ConnectionState::Error
                };
                (state, FORBIDDEN_RETRY)
            }
            _ if self.ever_connected && self.failures < FAILURE_THRESHOLD => {
                (ConnectionState::Degraded, self.backoff.next_delay())
            }
            _ => {
                let state = if self.ever_connected {
                    ConnectionState::Disconnected
                } else {
                    ConnectionState::Reconnecting
                };
                (state, self.backoff.next_delay())
            }
        };
        self.state = state;
        let mut snap = self.snapshot();
        snap.retry_after_ms = Some(duration_ms(delay));
        snap.message = Some(error.user_message());
        (snap, delay)
    }

    /// Note a probe is about to happen (UI shows `Reconnecting` while the
    /// collector waits out a backoff sleep after having been connected, and
    /// `Connecting` before the first success).
    pub fn on_probe_start(&mut self) {
        self.state = if self.ever_connected {
            if self.failures >= FAILURE_THRESHOLD {
                ConnectionState::Disconnected
            } else {
                ConnectionState::Reconnecting
            }
        } else {
            ConnectionState::Connecting
        };
    }
}

impl Default for HealthMachine {
    fn default() -> Self {
        Self::new()
    }
}

fn duration_ms(d: Duration) -> u64 {
    u64::try_from(d.as_millis()).unwrap_or(u64::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unavailable() -> EngineError {
        EngineError::Unavailable("down".into())
    }

    #[test]
    fn three_failures_enter_backoff() {
        let mut m = HealthMachine::new();
        let (_, d1) = m.on_failure(&unavailable(), 0);
        assert_eq!(m.state(), ConnectionState::Reconnecting);
        assert!(d1 >= Duration::from_millis(800) && d1 <= Duration::from_millis(1_200));
        m.on_failure(&unavailable(), 1_000);
        let (_, d3) = m.on_failure(&unavailable(), 2_000);
        assert!(d3 >= d1, "backoff grows: {d3:?} vs {d1:?}");
        assert_eq!(m.failures(), 3);
    }

    #[test]
    fn backoff_doubles_to_30s_cap() {
        let mut b = JitterBackoff::new(42);
        let mut last = Duration::ZERO;
        for _ in 0..12 {
            last = b.next_delay();
            assert!(
                last <= Duration::from_millis(36_000),
                "capped+jitter: {last:?}"
            );
        }
        assert!(last >= Duration::from_secs(24), "near cap: {last:?}");
    }

    #[test]
    fn jitter_is_deterministic_with_seed() {
        let mut a = JitterBackoff::new(7);
        let mut b = JitterBackoff::new(7);
        for _ in 0..5 {
            assert_eq!(a.next_delay(), b.next_delay());
        }
        let mut c = JitterBackoff::new(8);
        let mut d = JitterBackoff::new(7);
        assert_ne!(
            c.next_delay(),
            d.next_delay(),
            "different seeds differ (first draw may collide occasionally; use attempt 1)"
        );
    }

    #[test]
    fn reconnect_bumps_epoch_once() {
        let mut m = HealthMachine::new();
        let (_, bump) = m.on_success(0);
        assert_eq!(bump, Some(1), "first connection bumps 0 -> 1");
        let (_, bump) = m.on_success(1_000);
        assert_eq!(bump, None, "steady-state success does not bump");
        m.on_failure(&unavailable(), 2_000);
        m.on_failure(&unavailable(), 3_000);
        let (_, bump) = m.on_success(4_000);
        assert_eq!(bump, None, "degraded recovery keeps the epoch");
        for _ in 0..3 {
            m.on_failure(&unavailable(), 5_000);
        }
        assert_eq!(m.state(), ConnectionState::Disconnected);
        let (_, bump) = m.on_success(9_000);
        assert_eq!(bump, Some(2), "reconnect bumps exactly once");
        let (_, bump) = m.on_success(10_000);
        assert_eq!(bump, None);
    }

    #[test]
    fn forbidden_retries_slowly_30s() {
        let mut m = HealthMachine::new();
        m.on_success(0);
        let (snap, delay) =
            m.on_failure(&EngineError::Forbidden("permission denied".into()), 1_000);
        assert_eq!(delay, FORBIDDEN_RETRY);
        assert_eq!(snap.state, ConnectionState::Error);
        assert_eq!(snap.retry_after_ms, Some(30_000));
        assert!(snap.message.unwrap().contains("socket group"));
    }

    #[test]
    fn not_found_does_not_affect_health() {
        let mut m = HealthMachine::new();
        m.on_success(0);
        let before = m.snapshot();
        let (after, delay) = m.on_failure(&EngineError::NotFound("gone".into()), 1_000);
        assert_eq!(delay, Duration::ZERO);
        assert_eq!(after.state, before.state);
        assert_eq!(m.failures(), 0);
    }

    #[test]
    fn incompatible_is_terminal_state_but_retried_slowly() {
        let mut m = HealthMachine::new();
        let (snap, delay) = m.on_failure(&EngineError::Incompatible("api too old".into()), 0);
        assert_eq!(snap.state, ConnectionState::Incompatible);
        assert_eq!(delay, FORBIDDEN_RETRY);
    }
}
