//! Host metric types, derivation, sources, and the background collector.
//!
//! `None` always means "unavailable on this platform / not yet sampled" and is
//! rendered as `-`, never as zero. All `sysinfo` calls live behind
//! [`source::HostSource`] in this module tree; nothing else imports `sysinfo`.

pub mod collector;
pub mod derive;
pub mod disks;
pub mod history;
pub mod host;
pub mod networks;
pub mod source;

use std::sync::Arc;

use crate::clock::TickMs;

/// Maximum mounts kept in one sample (sorted by used percentage, descending).
pub const MAX_MOUNTS: usize = 8;
/// Maximum per-core values kept; extras are folded into one aggregate entry.
pub const MAX_PER_CORE: usize = 256;
/// Maximum network interfaces kept in one sample (sorted by name).
pub const MAX_INTERFACES: usize = 32;

/// Usage of one mounted filesystem.
#[derive(Debug, Clone, PartialEq)]
pub struct MountUsage {
    /// Disk/device name as reported by the platform.
    pub name: Arc<str>,
    /// Mount point.
    pub mount_point: Arc<str>,
    pub used: u64,
    pub total: u64,
    pub available: u64,
    pub used_pct: f32,
}

/// One network interface in a derived sample. Counters are cumulative totals;
/// rates are `None` on the first sighting, after a counter reset, or after a
/// long gap between samples.
#[derive(Debug, Clone, PartialEq)]
pub struct NetworkSample {
    pub name: Arc<str>,
    pub rx_bytes: u64,
    pub tx_bytes: u64,
    pub rx_packets: u64,
    pub tx_packets: u64,
    pub rx_bps: Option<u64>,
    pub tx_bps: Option<u64>,
}

/// One derived, renderable host sample.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct HostSample {
    /// Timestamp from the application clock (ms). `0` in replay fixtures that
    /// predate stamping.
    pub at_ms: TickMs,
    pub cpu_pct: Option<f32>,
    pub per_core_pct: Vec<f32>,
    pub mem_pct: Option<f32>,
    pub mem_used: Option<u64>,
    pub mem_total: Option<u64>,
    /// Memory available for reuse; `None` where the platform does not report it.
    pub mem_available: Option<u64>,
    pub mem_free: Option<u64>,
    pub swap_pct: Option<f32>,
    pub swap_used: Option<u64>,
    pub swap_total: Option<u64>,
    /// One-minute load average; `None` on Windows.
    pub load1: Option<f32>,
    pub uptime_s: Option<u64>,
    pub net_rx_bps: Option<f32>,
    pub net_tx_bps: Option<f32>,
    pub disk_read_bps: Option<f32>,
    pub disk_write_bps: Option<f32>,
    pub mounts: Vec<MountUsage>,
    pub networks: Vec<NetworkSample>,
    /// OS name / kernel version from the platform, captured once at startup.
    pub os: Option<Arc<str>>,
    pub kernel: Option<Arc<str>>,
    /// Samples the collector dropped (full channel) since the previous sample
    /// it managed to deliver. Folded into the state's drop counter by `update`.
    pub dropped_since_last: u32,
}

/// Rounds to one decimal place; non-finite input becomes `None`.
pub(crate) fn clean_pct(value: f32) -> Option<f32> {
    value.is_finite().then(|| {
        let clamped = value.clamp(0.0, 100.0);
        (clamped * 10.0).round() / 10.0
    })
}

impl HostSample {
    /// Enforces the documented caps and ranges. Called by the deriver and by
    /// tests that build samples directly.
    pub fn normalize(&mut self) {
        self.cpu_pct = self.cpu_pct.and_then(clean_pct);
        self.mem_pct = self.mem_pct.and_then(clean_pct);
        self.swap_pct = self.swap_pct.and_then(clean_pct);
        if let Some(load) = self.load1 {
            self.load1 = load.is_finite().then_some(load.max(0.0));
        }
        // Per-core: cap at MAX_PER_CORE, folding any remainder into the last
        // entry as an aggregate mean so the cap is visible, not silent loss.
        if self.per_core_pct.len() > MAX_PER_CORE {
            let aggregate: Vec<f32> = self.per_core_pct[MAX_PER_CORE - 1..].to_vec();
            let mean = aggregate.iter().sum::<f32>() / aggregate.len() as f32;
            self.per_core_pct.truncate(MAX_PER_CORE - 1);
            self.per_core_pct.push(mean);
        }
        for core in &mut self.per_core_pct {
            *core = clean_pct(*core).unwrap_or(0.0);
        }
        // Mounts: highest used percentage first, capped.
        self.mounts.sort_by(|a, b| {
            b.used_pct
                .partial_cmp(&a.used_pct)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        self.mounts.truncate(MAX_MOUNTS);
        // Interfaces: stable name order, capped.
        self.networks.sort_by(|a, b| a.name.cmp(&b.name));
        self.networks.truncate(MAX_INTERFACES);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mount(name: &str, pct: f32) -> MountUsage {
        MountUsage {
            name: Arc::from(name),
            mount_point: Arc::from(name),
            used: 0,
            total: 100,
            available: 0,
            used_pct: pct,
        }
    }

    #[test]
    fn unsupported_metrics_are_none_not_zero() {
        let sample = HostSample::default();
        assert_eq!(sample.cpu_pct, None);
        assert_eq!(sample.swap_used, None);
        assert_eq!(sample.swap_total, None);
        assert_eq!(sample.load1, None);
        assert!(sample.mounts.is_empty() && sample.networks.is_empty());
    }

    #[test]
    fn mounts_are_sorted_and_capped_at_8() {
        let mut sample = HostSample {
            mounts: (0..12)
                .map(|i| mount(&format!("/m{i}"), i as f32 * 10.0))
                .collect(),
            ..HostSample::default()
        };
        sample.normalize();
        assert_eq!(sample.mounts.len(), MAX_MOUNTS);
        assert_eq!(sample.mounts[0].used_pct, 110.0);
        assert!(
            sample
                .mounts
                .windows(2)
                .all(|w| w[0].used_pct >= w[1].used_pct)
        );
    }

    #[test]
    fn per_core_is_capped_at_256_with_aggregate() {
        let mut sample = HostSample {
            per_core_pct: vec![10.0; 300],
            ..HostSample::default()
        };
        sample.per_core_pct[MAX_PER_CORE] = 100.0;
        sample.normalize();
        assert_eq!(sample.per_core_pct.len(), MAX_PER_CORE);
        // Last slot is the mean of entries 255..300: 44 at 10.0 plus one 100.0.
        assert_eq!(sample.per_core_pct[MAX_PER_CORE - 1], 12.0);
    }

    #[test]
    fn normalize_clamps_and_drops_non_finite_percentages() {
        let mut sample = HostSample {
            cpu_pct: Some(150.0),
            mem_pct: Some(f32::NAN),
            ..HostSample::default()
        };
        sample.normalize();
        assert_eq!(sample.cpu_pct, Some(100.0));
        assert_eq!(sample.mem_pct, None);
    }
}
