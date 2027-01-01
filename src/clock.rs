//! Time seam. Every timestamp the application uses comes from a [`Clock`], so
//! tests and the demo can control time exactly.

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// Monotonic milliseconds since a clock was created.
pub type TickMs = u64;
/// Wall-clock milliseconds since the Unix epoch.
pub type UnixMs = u64;

pub trait Clock: Send + Sync {
    fn now_tick(&self) -> TickMs;
    fn now_unix(&self) -> UnixMs;
}

fn saturating_ms(duration: Duration) -> u64 {
    u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
}

/// Production clock backed by `Instant` and `SystemTime`.
#[derive(Debug)]
pub struct RealClock {
    started: Instant,
}

impl RealClock {
    pub fn new() -> Self {
        Self {
            started: Instant::now(),
        }
    }
}

impl Default for RealClock {
    fn default() -> Self {
        Self::new()
    }
}

impl Clock for RealClock {
    fn now_tick(&self) -> TickMs {
        saturating_ms(self.started.elapsed())
    }

    fn now_unix(&self) -> UnixMs {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(saturating_ms)
            .unwrap_or(0)
    }
}

/// Test clock that only moves when told to.
#[derive(Debug, Default)]
pub struct ManualClock {
    tick: AtomicU64,
    unix: AtomicU64,
}

impl ManualClock {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn advance(&self, ms: u64) {
        self.tick.fetch_add(ms, Ordering::SeqCst);
        self.unix.fetch_add(ms, Ordering::SeqCst);
    }

    pub fn set_unix(&self, ms: UnixMs) {
        self.unix.store(ms, Ordering::SeqCst);
    }

    /// Sets the monotonic tick directly (replay seeks land here).
    pub fn set_tick(&self, ms: TickMs) {
        self.tick.store(ms, Ordering::SeqCst);
    }

    /// Sets both faces at once (replay pump: tick = playhead position,
    /// unix = recording base + playhead).
    pub fn set(&self, tick_ms: TickMs, unix_ms: UnixMs) {
        self.tick.store(tick_ms, Ordering::SeqCst);
        self.unix.store(unix_ms, Ordering::SeqCst);
    }
}

impl Clock for ManualClock {
    fn now_tick(&self) -> TickMs {
        self.tick.load(Ordering::SeqCst)
    }

    fn now_unix(&self) -> UnixMs {
        self.unix.load(Ordering::SeqCst)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manual_clock_advances_exactly() {
        let clock = ManualClock::new();
        assert_eq!(clock.now_tick(), 0);
        clock.advance(250);
        clock.advance(750);
        assert_eq!(clock.now_tick(), 1_000);
        clock.set_unix(1_700_000_000_000);
        assert_eq!(clock.now_unix(), 1_700_000_000_000);
    }

    #[test]
    fn tick_is_monotonic() {
        let clock = RealClock::new();
        let mut previous = clock.now_tick();
        for _ in 0..1_000 {
            let current = clock.now_tick();
            assert!(current >= previous);
            previous = current;
        }
    }
}
