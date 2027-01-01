//! Pure derivation: raw counters in, renderable percentages/rates out.
//! No I/O, no clock reads — every input is a value, so table tests pin the
//! maths including resets, zero durations, and long gaps.

use std::{collections::HashMap, sync::Arc, time::Duration};

use super::{
    HostSample, clean_pct,
    disks::select_mounts,
    networks::{NetCounters, aggregate_rates, reconcile_networks},
    source::RawHost,
};
use crate::clock::TickMs;

/// Percentage of `used` in `total`, one decimal, clamped to `0..=100`.
/// A zero total is unavailable (`None`), never zero percent.
pub fn pct(used: u64, total: u64) -> Option<f32> {
    if total == 0 {
        return None;
    }
    clean_pct(used as f32 * 100.0 / total as f32)
}

/// Bytes/second between two cumulative counters.
/// Returns `(rate, reset)`: zero duration yields `(0, false)`; a decreasing
/// counter (reset/wrap) yields `(0, true)`. Callers that must not show a
/// misleading rate turn the reset case into `None`.
pub fn rate(prev: u64, cur: u64, dt: Duration) -> (u64, bool) {
    if dt.is_zero() {
        return (0, false);
    }
    if cur < prev {
        return (0, true);
    }
    let secs = dt.as_secs_f64();
    if !secs.is_finite() || secs <= 0.0 {
        return (0, false);
    }
    let value = (cur - prev) as f64 / secs;
    (value.round() as u64, false)
}

/// Previous counters needed for rate maths. Replaced wholesale each sample,
/// which is what re-baselines removed interfaces and reset counters.
#[derive(Debug, Default)]
struct Baseline {
    at_ms: u64,
    networks: HashMap<Arc<str>, NetCounters>,
    disk_read_total: Option<u64>,
    disk_write_total: Option<u64>,
}

/// Stateful deriver: successive calls diff against the previous raw sample.
/// Rates are suppressed (`None`) when the gap exceeds three expected
/// intervals (suspend/pause safety), after a counter reset, or when there is
/// no valid duration.
#[derive(Debug)]
pub struct HostDeriver {
    baseline: Option<Baseline>,
    expected_interval: Duration,
}

impl HostDeriver {
    pub fn new(expected_interval: Duration) -> Self {
        Self {
            baseline: None,
            expected_interval,
        }
    }

    /// A gap this large makes any rate meaningless (machine slept, display
    /// was paused for a long while, collector stalled).
    fn max_gap_ms(&self) -> u64 {
        let ms = u64::try_from(self.expected_interval.as_millis()).unwrap_or(u64::MAX);
        ms.saturating_mul(3).max(1)
    }

    fn rate_opt(&self, prev: Option<u64>, cur: Option<u64>, dt_ms: u64) -> Option<u64> {
        let (prev, cur) = (prev?, cur?);
        if dt_ms == 0 || dt_ms > self.max_gap_ms() {
            return None;
        }
        let (value, reset) = rate(prev, cur, Duration::from_millis(dt_ms));
        (!reset).then_some(value)
    }

    pub fn derive(&mut self, raw: &RawHost, at_tick: TickMs) -> Arc<HostSample> {
        let prev = self.baseline.take();
        let dt_ms = prev
            .as_ref()
            .map_or(0, |p| raw.at_ms.saturating_sub(p.at_ms));

        let mut sample = HostSample {
            at_ms: at_tick,
            cpu_pct: raw.cpu_pct.and_then(clean_pct),
            per_core_pct: raw.per_core_pct.clone(),
            mem_used: raw.mem_used,
            mem_total: raw.mem_total,
            mem_available: raw.mem_available,
            mem_free: raw.mem_free,
            swap_used: raw.swap_used,
            swap_total: raw.swap_total,
            load1: raw.load1,
            uptime_s: raw.uptime_s,
            mounts: select_mounts(&raw.disks, super::MAX_MOUNTS),
            os: raw.os.clone().map(Arc::from),
            kernel: raw.kernel.clone().map(Arc::from),
            ..HostSample::default()
        };

        // Memory/swap percentages and totals: a zero total is unavailable.
        sample.mem_pct = match (raw.mem_used, raw.mem_total) {
            (Some(used), Some(total)) => pct(used, total),
            _ => None,
        };
        if raw.mem_total == Some(0) {
            sample.mem_used = None;
            sample.mem_total = None;
            sample.mem_available = None;
            sample.mem_free = None;
        }
        sample.swap_pct = match (raw.swap_used, raw.swap_total) {
            (Some(used), Some(total)) => pct(used, total),
            _ => None,
        };
        if raw.swap_total == Some(0) {
            sample.swap_used = None;
            sample.swap_total = None;
        }

        // Network: per-interface reconciliation against the baseline map.
        let empty = HashMap::new();
        let prev_nets = prev.as_ref().map_or(&empty, |p| &p.networks);
        sample.networks = reconcile_networks(prev_nets, &raw.networks, dt_ms, self.max_gap_ms());
        let (agg_rx, agg_tx) = aggregate_rates(&sample.networks);
        sample.net_rx_bps = agg_rx.map(|v| v as f32);
        sample.net_tx_bps = agg_tx.map(|v| v as f32);

        // Disk I/O aggregate rates.
        sample.disk_read_bps = self
            .rate_opt(
                prev.as_ref().and_then(|p| p.disk_read_total),
                raw.disk_read_total,
                dt_ms,
            )
            .map(|v| v as f32);
        sample.disk_write_bps = self
            .rate_opt(
                prev.as_ref().and_then(|p| p.disk_write_total),
                raw.disk_write_total,
                dt_ms,
            )
            .map(|v| v as f32);

        sample.normalize();

        // Re-baseline wholesale: interfaces/disks that vanished drop out, new
        // ones start diffing from this sample.
        let mut networks = HashMap::with_capacity(raw.networks.len());
        for net in &raw.networks {
            networks.insert(
                Arc::from(net.name.as_str()),
                NetCounters {
                    rx_bytes: net.rx_bytes,
                    tx_bytes: net.tx_bytes,
                    rx_packets: net.rx_packets,
                    tx_packets: net.tx_packets,
                },
            );
        }
        self.baseline = Some(Baseline {
            at_ms: raw.at_ms,
            networks,
            disk_read_total: raw.disk_read_total,
            disk_write_total: raw.disk_write_total,
        });

        Arc::new(sample)
    }
}

impl Default for HostDeriver {
    fn default() -> Self {
        Self::new(Duration::from_secs(1))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::metrics::source::{RawDisk, RawNetwork};

    fn raw(at_ms: u64) -> RawHost {
        RawHost {
            at_ms,
            cpu_pct: Some(25.0),
            mem_used: Some(50),
            mem_total: Some(100),
            swap_used: Some(1),
            swap_total: Some(4),
            disk_read_total: Some(1_000),
            disk_write_total: Some(2_000),
            networks: vec![RawNetwork {
                name: "eth0".into(),
                rx_bytes: 10_000,
                tx_bytes: 5_000,
                rx_packets: 100,
                tx_packets: 50,
            }],
            ..RawHost::default()
        }
    }

    #[test]
    fn rate_zero_dt_is_zero() {
        assert_eq!(rate(100, 200, Duration::ZERO), (0, false));
    }

    #[test]
    fn rate_counter_reset_returns_zero_and_flag() {
        assert_eq!(rate(200, 100, Duration::from_secs(1)), (0, true));
    }

    #[test]
    fn rate_scales_by_duration_with_saturating_math() {
        assert_eq!(rate(0, 1_000, Duration::from_millis(500)), (2_000, false));
        assert_eq!(rate(1_000, 1_000, Duration::from_secs(1)), (0, false));
    }

    #[test]
    fn pct_zero_total_is_none() {
        assert_eq!(pct(10, 0), None);
        assert_eq!(pct(0, 0), None);
    }

    #[test]
    fn pct_rounds_to_one_decimal_and_clamps() {
        assert_eq!(pct(1, 3), Some(33.3));
        assert_eq!(pct(2, 3), Some(66.7));
        assert_eq!(pct(150, 100), Some(100.0));
        assert_eq!(pct(0, 100), Some(0.0));
    }

    #[test]
    fn first_sample_has_no_rates_but_has_gauges() {
        let mut deriver = HostDeriver::new(Duration::from_secs(1));
        let sample = deriver.derive(&raw(0), 0);
        assert_eq!(sample.net_rx_bps, None);
        assert_eq!(sample.disk_read_bps, None);
        assert_eq!(sample.cpu_pct, Some(25.0));
        assert_eq!(sample.mem_pct, Some(50.0));
        assert_eq!(sample.swap_pct, Some(25.0));
        assert_eq!(sample.networks[0].rx_bps, None);
        assert_eq!(sample.networks[0].rx_bytes, 10_000);
    }

    #[test]
    fn first_host_sample_has_no_cpu_when_raw_has_none() {
        let mut deriver = HostDeriver::new(Duration::from_secs(1));
        let mut first = raw(0);
        first.cpu_pct = None;
        let sample = deriver.derive(&first, 0);
        assert_eq!(sample.cpu_pct, None, "never shown as zero");
    }

    #[test]
    fn consecutive_samples_compute_rates() {
        let mut deriver = HostDeriver::new(Duration::from_secs(1));
        deriver.derive(&raw(0), 0);
        let mut next = raw(1_000);
        next.networks[0].rx_bytes = 12_000;
        next.networks[0].tx_bytes = 6_000;
        next.disk_read_total = Some(3_000);
        next.disk_write_total = Some(2_500);
        let sample = deriver.derive(&next, 1_000);
        assert_eq!(sample.net_rx_bps, Some(2_000.0));
        assert_eq!(sample.net_tx_bps, Some(1_000.0));
        assert_eq!(sample.disk_read_bps, Some(2_000.0));
        assert_eq!(sample.disk_write_bps, Some(500.0));
        assert_eq!(sample.networks[0].rx_bps, Some(2_000));
    }

    #[test]
    fn long_gap_suppresses_rate() {
        let mut deriver = HostDeriver::new(Duration::from_secs(1));
        deriver.derive(&raw(0), 0);
        let mut later = raw(60_000);
        later.networks[0].rx_bytes = 999_000;
        let sample = deriver.derive(&later, 60_000);
        assert_eq!(sample.net_rx_bps, None, "dt > 3x interval suppresses");
        assert_eq!(sample.networks[0].rx_bps, None);
        // ...but the next sample diffs against the new baseline.
        let mut next = raw(61_000);
        next.networks[0].rx_bytes = 1_000_000;
        let sample = deriver.derive(&next, 61_000);
        assert_eq!(sample.net_rx_bps, Some(1_000.0));
    }

    #[test]
    fn counter_reset_suppresses_rate_and_rebaselines() {
        let mut deriver = HostDeriver::new(Duration::from_secs(1));
        deriver.derive(&raw(1_000), 0);
        let mut reset = raw(2_000);
        reset.networks[0].rx_bytes = 100; // counter restarted at zero
        let sample = deriver.derive(&reset, 1_000);
        assert_eq!(sample.net_rx_bps, None);
        let mut next = raw(3_000);
        next.networks[0].rx_bytes = 1_100;
        let sample = deriver.derive(&next, 2_000);
        assert_eq!(sample.net_rx_bps, Some(1_000.0));
    }

    #[test]
    fn zero_total_swap_and_memory_are_unavailable() {
        let mut deriver = HostDeriver::new(Duration::from_secs(1));
        let mut sample_raw = raw(0);
        sample_raw.swap_used = Some(0);
        sample_raw.swap_total = Some(0);
        sample_raw.mem_used = Some(0);
        sample_raw.mem_total = Some(0);
        let sample = deriver.derive(&sample_raw, 0);
        assert_eq!(sample.swap_pct, None);
        assert_eq!(sample.swap_total, None);
        assert_eq!(sample.mem_pct, None);
        assert_eq!(sample.mem_total, None);
    }

    #[test]
    fn aggregate_net_sums_interfaces() {
        let mut deriver = HostDeriver::new(Duration::from_secs(1));
        deriver.derive(&raw(0), 0);
        let mut next = raw(1_000);
        next.networks = vec![
            RawNetwork {
                name: "eth0".into(),
                rx_bytes: 12_000,
                tx_bytes: 5_000,
                rx_packets: 0,
                tx_packets: 0,
            },
            RawNetwork {
                name: "wlan0".into(),
                rx_bytes: 3_000,
                tx_bytes: 7_000,
                rx_packets: 0,
                tx_packets: 0,
            },
        ];
        // wlan0 has no baseline, so only eth0 contributes this round.
        let sample = deriver.derive(&next, 1_000);
        assert_eq!(sample.net_rx_bps, Some(2_000.0));
        // Next round both are baselined.
        let mut third = next.clone();
        third.at_ms = 2_000;
        third.networks[0].rx_bytes = 13_000;
        third.networks[1].rx_bytes = 6_000;
        third.networks[1].tx_bytes = 8_000;
        let sample = deriver.derive(&third, 2_000);
        assert_eq!(sample.net_rx_bps, Some(4_000.0));
        assert_eq!(sample.net_tx_bps, Some(1_000.0));
    }

    #[test]
    fn mounts_flow_through_selection() {
        let mut deriver = HostDeriver::new(Duration::from_secs(1));
        let mut sample_raw = raw(0);
        sample_raw.disks = vec![RawDisk {
            name: "sda1".into(),
            mount_point: "/".into(),
            file_system: "ext4".into(),
            total: 200,
            available: 50,
            ..RawDisk::default()
        }];
        let sample = deriver.derive(&sample_raw, 0);
        assert_eq!(sample.mounts.len(), 1);
        assert_eq!(sample.mounts[0].used_pct, 75.0);
    }

    #[test]
    fn non_finite_cpu_and_load_become_unavailable() {
        let mut deriver = HostDeriver::new(Duration::from_secs(1));
        let mut sample_raw = raw(0);
        sample_raw.cpu_pct = Some(f32::INFINITY);
        sample_raw.load1 = Some(f32::NAN);
        let sample = deriver.derive(&sample_raw, 0);
        assert_eq!(sample.cpu_pct, None);
        assert_eq!(sample.load1, None);
    }

    #[test]
    fn derive_stamps_the_app_tick_not_the_raw_clock() {
        let mut deriver = HostDeriver::new(Duration::from_secs(1));
        let sample = deriver.derive(&raw(123_456), 42);
        assert_eq!(sample.at_ms, 42);
    }
}
