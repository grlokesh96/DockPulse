//! Pure container stats derivation: raw counters in, renderable metrics out.
//! No I/O, no clock reads — every input is a value, so table tests pin the
//! maths (CPU cores, cgroup v1/v2 memory, resets, long gaps, zero deltas).
//!
//! Formulas follow docs/architecture/DATA-FLOW.md §Unit and derivation contract:
//! - CPU % = (Δcontainer / Δsystem) × online_cpus × 100
//! - memory used = usage − cache (v1 `cache`, v2 `inactive_file`)
//! - memory % = used / limit, unlimited (`limit == 0` or ≥ host) → `None`
//! - rates = Δbytes / Δt; any counter decrease marks a reset and suppresses
//!   derived rates for that sample (baseline is replaced wholesale).

use crate::clock::TickMs;

use super::ContainerStatsRaw;

/// Previous raw counters for one container, kept by the collector.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PrevSample {
    pub cpu_total_ns: u64,
    pub system_ns: u64,
    pub online_cpus: u32,
    pub net_rx_bytes: Option<u64>,
    pub net_tx_bytes: Option<u64>,
    pub blk_read_bytes: Option<u64>,
    pub blk_write_bytes: Option<u64>,
    pub blk_read_ops: Option<u64>,
    pub blk_write_ops: Option<u64>,
    /// Collector sample tick (app clock ms).
    pub at_ms: TickMs,
}

/// Derived, renderable metrics for one container at one instant.
/// `None` always means unavailable — never a fake zero gauge.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ContainerMetrics {
    pub cpu_pct: Option<f32>,
    pub mem_used: Option<u64>,
    /// Effective limit: `None` when unlimited (0, absent, or ≥ host memory).
    pub mem_limit: Option<u64>,
    pub mem_available: Option<u64>,
    pub mem_pct: Option<f32>,
    /// True when cache bytes were missing and raw usage was kept verbatim.
    pub mem_partial: bool,
    pub net_rx_bps: Option<f32>,
    pub net_tx_bps: Option<f32>,
    pub blk_read_bps: Option<f32>,
    pub blk_write_bps: Option<f32>,
    pub net_rx_bytes: Option<u64>,
    pub net_tx_bytes: Option<u64>,
    pub blk_read_bytes: Option<u64>,
    pub blk_write_bytes: Option<u64>,
    pub blk_read_ops: Option<u64>,
    pub blk_write_ops: Option<u64>,
    /// A monotonic counter moved backwards (restart / cgroup recreation).
    pub reset: bool,
}

fn round1(value: f32) -> Option<f32> {
    value
        .is_finite()
        .then(|| (value.max(0.0) * 10.0).round() / 10.0)
}

fn pct_of(used: u64, total: u64) -> Option<f32> {
    if total == 0 {
        return None;
    }
    round1((used as f32 * 100.0 / total as f32).min(100.0))
}

/// Effective memory limit: absent, zero, or at/above host memory = unlimited.
pub fn effective_limit(raw_limit: Option<u64>, host_mem_total: Option<u64>) -> Option<u64> {
    let limit = raw_limit?;
    if limit == 0 || limit >= (1u64 << 62) {
        // Zero, or the cgroup "unlimited" sentinel (~2^63 page-counter max).
        return None;
    }
    if let Some(host) = host_mem_total
        && host > 0
        && limit >= host
    {
        return None;
    }
    Some(limit)
}

/// Builds the next baseline from a raw sample. Called after every accepted
/// sample so restarts and resets re-baseline immediately.
pub fn next_prev(raw: &ContainerStatsRaw, at_ms: TickMs) -> PrevSample {
    PrevSample {
        cpu_total_ns: raw.cpu_total_ns.unwrap_or(0),
        system_ns: raw.system_ns.unwrap_or(0),
        online_cpus: raw.online_cpus.unwrap_or(0),
        net_rx_bytes: aggregate(raw, |n| n.rx_bytes),
        net_tx_bytes: aggregate(raw, |n| n.tx_bytes),
        blk_read_bytes: raw.blk_read_bytes,
        blk_write_bytes: raw.blk_write_bytes,
        blk_read_ops: raw.blk_read_ops,
        blk_write_ops: raw.blk_write_ops,
        at_ms,
    }
}

fn aggregate(
    raw: &ContainerStatsRaw,
    pick: impl Fn(&super::NetworkCounters) -> Option<u64>,
) -> Option<u64> {
    if raw.networks.is_empty() {
        return None;
    }
    let mut seen = false;
    let mut total: u64 = 0;
    for net in &raw.networks {
        if let Some(v) = pick(net) {
            total = total.saturating_add(v);
            seen = true;
        }
    }
    seen.then_some(total)
}

fn decreased(prev: Option<u64>, cur: Option<u64>) -> bool {
    matches!((prev, cur), (Some(p), Some(c)) if c < p)
}

fn rate(
    prev: Option<u64>,
    cur: Option<u64>,
    dt_ms: u64,
    max_gap_ms: u64,
    reset: bool,
) -> Option<f32> {
    let (prev, cur) = (prev?, cur?);
    if reset || dt_ms == 0 || dt_ms > max_gap_ms {
        return None;
    }
    let secs = dt_ms as f64 / 1_000.0;
    if secs <= 0.0 || !secs.is_finite() {
        return None;
    }
    round1(((cur - prev) as f64 / secs) as f32)
}

/// Derives metrics for `raw` at collector tick `at_ms` against `prev`.
/// `expected_interval_ms` suppresses rates after gaps over 3× the interval.
pub fn derive(
    raw: &ContainerStatsRaw,
    prev: Option<&PrevSample>,
    at_ms: TickMs,
    expected_interval_ms: u64,
    host_mem_total: Option<u64>,
) -> ContainerMetrics {
    let mut metrics = ContainerMetrics {
        mem_partial: raw.mem_partial,
        net_rx_bytes: aggregate(raw, |n| n.rx_bytes),
        net_tx_bytes: aggregate(raw, |n| n.tx_bytes),
        blk_read_bytes: raw.blk_read_bytes,
        blk_write_bytes: raw.blk_write_bytes,
        blk_read_ops: raw.blk_read_ops,
        blk_write_ops: raw.blk_write_ops,
        ..ContainerMetrics::default()
    };

    // Memory gauges are instantaneous: available even on the first sample.
    if let Some(usage) = raw.mem_usage {
        let used = raw
            .mem_cache
            .map_or(usage, |cache| usage.saturating_sub(cache));
        metrics.mem_used = Some(used);
        metrics.mem_limit = effective_limit(raw.mem_limit_raw, host_mem_total);
        metrics.mem_pct = metrics.mem_limit.and_then(|limit| pct_of(used, limit));
        metrics.mem_available = metrics.mem_limit.map(|limit| limit.saturating_sub(used));
    }

    let Some(prev) = prev else {
        return metrics;
    };
    let dt_ms = at_ms.saturating_sub(prev.at_ms);
    let max_gap_ms = expected_interval_ms.saturating_mul(3).max(1);

    // Counter-reset policy: any decrease marks the sample; derived rates and
    // CPU are suppressed for it (the caller re-baselines from `raw`).
    let reset = decreased(Some(prev.cpu_total_ns), raw.cpu_total_ns)
        || decreased(Some(prev.system_ns), raw.system_ns)
        || decreased(prev.net_rx_bytes, metrics.net_rx_bytes)
        || decreased(prev.net_tx_bytes, metrics.net_tx_bytes)
        || decreased(prev.blk_read_bytes, raw.blk_read_bytes)
        || decreased(prev.blk_write_bytes, raw.blk_write_bytes)
        || decreased(prev.blk_read_ops, raw.blk_read_ops)
        || decreased(prev.blk_write_ops, raw.blk_write_ops);
    metrics.reset = reset;

    // CPU % — only with a sane, in-window pair of samples.
    if !reset
        && dt_ms > 0
        && dt_ms <= max_gap_ms
        && let (Some(cpu), Some(system)) = (raw.cpu_total_ns, raw.system_ns)
    {
        let dcpu = cpu.saturating_sub(prev.cpu_total_ns);
        let dsystem = system.saturating_sub(prev.system_ns);
        if dsystem > 0 {
            let online = raw
                .online_cpus
                .filter(|v| *v > 0)
                .or_else(|| (prev.online_cpus > 0).then_some(prev.online_cpus))
                .unwrap_or(1);
            let value = (dcpu as f64 / dsystem as f64) * f64::from(online) * 100.0;
            metrics.cpu_pct = round1(value as f32);
        }
    }

    metrics.net_rx_bps = rate(
        prev.net_rx_bytes,
        metrics.net_rx_bytes,
        dt_ms,
        max_gap_ms,
        reset,
    );
    metrics.net_tx_bps = rate(
        prev.net_tx_bytes,
        metrics.net_tx_bytes,
        dt_ms,
        max_gap_ms,
        reset,
    );
    metrics.blk_read_bps = rate(
        prev.blk_read_bytes,
        raw.blk_read_bytes,
        dt_ms,
        max_gap_ms,
        reset,
    );
    metrics.blk_write_bps = rate(
        prev.blk_write_bytes,
        raw.blk_write_bytes,
        dt_ms,
        max_gap_ms,
        reset,
    );
    metrics
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::NetworkCounters;
    use std::sync::Arc;

    fn raw(at_epoch: u64) -> ContainerStatsRaw {
        let _ = at_epoch;
        ContainerStatsRaw {
            id: crate::app::state::ContainerId::new("abc123"),
            read_at_unix_ms: 0,
            cpu_total_ns: Some(1_000_000_000),
            system_ns: Some(10_000_000_000),
            online_cpus: Some(4),
            mem_usage: Some(600),
            mem_cache: Some(100),
            mem_limit_raw: Some(1_000),
            mem_partial: false,
            networks: vec![NetworkCounters {
                name: Arc::from("eth0"),
                rx_bytes: Some(10_000),
                tx_bytes: Some(5_000),
                rx_packets: Some(100),
                tx_packets: Some(50),
            }],
            blk_read_bytes: Some(2_000),
            blk_write_bytes: Some(4_000),
            blk_read_ops: Some(10),
            blk_write_ops: Some(20),
        }
    }

    #[test]
    fn first_sample_yields_no_cpu() {
        let m = derive(&raw(0), None, 0, 1_000, None);
        assert_eq!(m.cpu_pct, None);
        assert_eq!(m.net_rx_bps, None);
        assert_eq!(m.mem_used, Some(500), "gauges still available");
    }

    #[test]
    fn cpu_pct_uses_online_cpus() {
        let prev_raw = raw(0);
        let prev = next_prev(&prev_raw, 0);
        let mut cur = raw(1_000);
        // Δcontainer = 250ms of CPU, Δsystem = 1s wall across 4 cores worth of
        // system time base: raw system delta of 1_000_000_000 ns.
        cur.cpu_total_ns = Some(prev.cpu_total_ns + 250_000_000);
        cur.system_ns = Some(prev.system_ns + 1_000_000_000);
        let m = derive(&cur, Some(&prev), 1_000, 1_000, None);
        // (0.25 / 1.0) * 4 * 100 = 100%
        assert_eq!(m.cpu_pct, Some(100.0));
    }

    #[test]
    fn zero_system_delta_yields_none() {
        let prev = next_prev(&raw(0), 0);
        let mut cur = raw(1_000);
        cur.cpu_total_ns = Some(prev.cpu_total_ns + 500);
        cur.system_ns = Some(prev.system_ns); // zero delta
        let m = derive(&cur, Some(&prev), 1_000, 1_000, None);
        assert_eq!(m.cpu_pct, None);
    }

    #[test]
    fn unlimited_memory_has_no_percentage() {
        let mut r = raw(0);
        r.mem_limit_raw = Some(0);
        let m = derive(&r, None, 0, 1_000, None);
        assert_eq!(m.mem_limit, None);
        assert_eq!(m.mem_pct, None);
        assert_eq!(m.mem_used, Some(500));
    }

    #[test]
    fn limit_above_host_mem_is_unlimited() {
        let mut r = raw(0);
        r.mem_limit_raw = Some(16_000);
        let m = derive(&r, None, 0, 1_000, Some(8_000));
        assert_eq!(m.mem_limit, None);
        assert_eq!(m.mem_pct, None);
        let at_host = derive(&r, None, 0, 1_000, Some(16_000));
        assert_eq!(at_host.mem_limit, None, ">= host also unlimited");
    }

    #[test]
    fn cgroup_v1_subtracts_cache() {
        let m = derive(&raw(0), None, 0, 1_000, None);
        assert_eq!(m.mem_used, Some(500));
        assert_eq!(m.mem_pct, Some(50.0));
        assert_eq!(m.mem_available, Some(500));
        assert!(!m.mem_partial);
    }

    #[test]
    fn cgroup_v2_subtracts_inactive_file() {
        // The adapter maps v2 inactive_file into mem_cache identically.
        let mut r = raw(0);
        r.mem_usage = Some(1_200);
        r.mem_cache = Some(700);
        let m = derive(&r, None, 0, 1_000, None);
        assert_eq!(m.mem_used, Some(500));
    }

    #[test]
    fn missing_cache_keeps_raw_usage_and_flags_partial() {
        let mut r = raw(0);
        r.mem_cache = None;
        r.mem_partial = true;
        let m = derive(&r, None, 0, 1_000, None);
        assert_eq!(m.mem_used, Some(600));
        assert!(m.mem_partial);
    }

    #[test]
    fn counter_reset_flags_and_zeroes_rates() {
        let prev = next_prev(&raw(0), 0);
        let mut cur = raw(1_000);
        cur.networks[0].rx_bytes = Some(10); // restarted counter
        cur.cpu_total_ns = Some(5);
        let m = derive(&cur, Some(&prev), 1_000, 1_000, None);
        assert!(m.reset);
        assert_eq!(m.net_rx_bps, None);
        assert_eq!(m.cpu_pct, None);
        assert_eq!(m.mem_used, Some(500), "gauges survive a reset");
    }

    #[test]
    fn restart_resets_baseline_without_spike() {
        let prev = next_prev(&raw(0), 0);
        let mut restarted = raw(1_000);
        restarted.cpu_total_ns = Some(100_000_000);
        restarted.system_ns = Some(prev.system_ns + 1_000_000_000);
        restarted.networks[0].rx_bytes = Some(1_000);
        let m = derive(&restarted, Some(&prev), 1_000, 1_000, None);
        assert!(m.reset, "cpu counter went backwards");
        assert_eq!(m.cpu_pct, None);
        assert_eq!(m.net_rx_bps, None);
        // Caller re-baselines; the following sample derives cleanly.
        let baseline = next_prev(&restarted, 1_000);
        let mut next = restarted.clone();
        next.cpu_total_ns = Some(100_000_000 + 250_000_000);
        next.system_ns = Some(restarted.system_ns.unwrap() + 1_000_000_000);
        next.networks[0].rx_bytes = Some(2_000);
        let m2 = derive(&next, Some(&baseline), 2_000, 1_000, None);
        assert_eq!(m2.cpu_pct, Some(100.0));
        assert_eq!(m2.net_rx_bps, Some(1_000.0));
    }

    #[test]
    fn long_gap_suppresses_rates() {
        let prev = next_prev(&raw(0), 0);
        let mut cur = raw(60_000);
        cur.networks[0].rx_bytes = Some(999_000);
        let m = derive(&cur, Some(&prev), 60_000, 1_000, None);
        assert_eq!(m.net_rx_bps, None);
        assert_eq!(m.cpu_pct, None);
    }

    #[test]
    fn rates_are_bytes_per_second() {
        let prev = next_prev(&raw(0), 0);
        let mut cur = raw(2_000);
        cur.networks[0].rx_bytes = Some(12_000);
        cur.networks[0].tx_bytes = Some(6_000);
        cur.blk_read_bytes = Some(6_000);
        cur.blk_write_bytes = Some(5_000);
        let m = derive(&cur, Some(&prev), 2_000, 1_000, None);
        assert_eq!(m.net_rx_bps, Some(1_000.0));
        assert_eq!(m.net_tx_bps, Some(500.0));
        assert_eq!(m.blk_read_bps, Some(2_000.0));
        assert_eq!(m.blk_write_bps, Some(500.0));
        assert_eq!(m.net_rx_bytes, Some(12_000));
    }

    #[test]
    fn missing_counters_stay_unavailable() {
        let prev = next_prev(&raw(0), 0);
        let mut cur = raw(1_000);
        cur.cpu_total_ns = None;
        cur.networks.clear();
        cur.blk_read_bytes = None;
        let m = derive(&cur, Some(&prev), 1_000, 1_000, None);
        assert_eq!(m.cpu_pct, None);
        assert_eq!(m.net_rx_bps, None);
        assert_eq!(m.net_rx_bytes, None);
        assert_eq!(m.blk_read_bps, None);
        assert!(!m.reset, "missing is not a reset");
    }
}
