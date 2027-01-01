//! The host-source seam. [`SysinfoSource`](super::host::SysinfoSource) is the
//! production implementation; [`FakeHost`] replays recorded raw samples so
//! derivation, collector, and UI tests never depend on the test machine.

use std::fmt;

/// Why a host refresh failed. Crosses the collector/UI boundary as an event;
/// the previous values stay on screen and are marked stale by age instead.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HostError {
    RefreshFailed(String),
    /// A metric family this platform/build cannot provide at all.
    Unsupported(&'static str),
}

impl fmt::Display for HostError {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Self::RefreshFailed(msg) => write!(f, "host refresh failed: {msg}"),
            Self::Unsupported(what) => write!(f, "host metric unsupported: {what}"),
        }
    }
}

impl std::error::Error for HostError {}

/// Raw counters exactly as one refresh produced them. All rate/percent maths
/// happens in [`super::derive`]; `None` means the platform did not report it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RawHost {
    /// Monotonic ms from the source's own start instant. Only differences
    /// between successive samples are used.
    pub at_ms: u64,
    /// `None` until a second CPU refresh exists (first sample), or when the
    /// platform reports no CPUs.
    pub cpu_pct: Option<f32>,
    pub per_core_pct: Vec<f32>,
    pub mem_used: Option<u64>,
    pub mem_total: Option<u64>,
    pub mem_available: Option<u64>,
    pub mem_free: Option<u64>,
    pub swap_used: Option<u64>,
    pub swap_total: Option<u64>,
    pub load1: Option<f32>,
    pub uptime_s: Option<u64>,
    /// Cumulative bytes read/written across all disks, where reported.
    pub disk_read_total: Option<u64>,
    pub disk_write_total: Option<u64>,
    pub disks: Vec<RawDisk>,
    pub networks: Vec<RawNetwork>,
    pub os: Option<String>,
    pub kernel: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RawDisk {
    pub name: String,
    pub mount_point: String,
    pub file_system: String,
    pub total: u64,
    pub available: u64,
    pub read_total: u64,
    pub written_total: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RawNetwork {
    pub name: String,
    pub rx_bytes: u64,
    pub tx_bytes: u64,
    pub rx_packets: u64,
    pub tx_packets: u64,
}

/// One refresh of raw host counters. Implementations must not be called from
/// the terminal event loop; the collector calls them in `spawn_blocking`.
pub trait HostSource: Send {
    fn sample(&mut self) -> Result<RawHost, HostError>;
}

/// Deterministic source replaying fixed samples, then failing with
/// `Unsupported("fake host exhausted")` so tests can drive error paths.
#[derive(Debug, Default)]
pub struct FakeHost {
    samples: Vec<Result<RawHost, HostError>>,
    index: usize,
}

impl FakeHost {
    pub fn new(samples: Vec<RawHost>) -> Self {
        Self {
            samples: samples.into_iter().map(Ok).collect(),
            index: 0,
        }
    }

    pub fn with_results(samples: Vec<Result<RawHost, HostError>>) -> Self {
        Self { samples, index: 0 }
    }

    pub fn remaining(&self) -> usize {
        self.samples.len().saturating_sub(self.index)
    }
}

impl HostSource for FakeHost {
    fn sample(&mut self) -> Result<RawHost, HostError> {
        let Some(sample) = self.samples.get(self.index) else {
            return Err(HostError::Unsupported("fake host exhausted"));
        };
        self.index += 1;
        sample.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fake_host_replays_recorded_samples() {
        let mut host = FakeHost::new(vec![
            RawHost {
                at_ms: 0,
                ..RawHost::default()
            },
            RawHost {
                at_ms: 1_000,
                ..RawHost::default()
            },
        ]);
        assert_eq!(host.sample().expect("first").at_ms, 0);
        assert_eq!(host.sample().expect("second").at_ms, 1_000);
        assert_eq!(
            host.sample(),
            Err(HostError::Unsupported("fake host exhausted"))
        );
        assert_eq!(host.remaining(), 0);
    }

    #[test]
    fn fake_host_replays_errors_in_place() {
        let mut host = FakeHost::with_results(vec![
            Ok(RawHost::default()),
            Err(HostError::RefreshFailed("boom".into())),
            Ok(RawHost::default()),
        ]);
        assert!(host.sample().is_ok());
        assert_eq!(host.sample(), Err(HostError::RefreshFailed("boom".into())));
        assert!(host.sample().is_ok(), "recovers after a recorded failure");
    }
}
