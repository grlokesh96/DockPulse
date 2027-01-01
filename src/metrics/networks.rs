//! Network interface reconciliation against the previous sample's counters.
//! Interfaces are matched by name; a vanished interface disappears (its
//! baseline is dropped by the deriver), a new one starts with no rate.

use std::{collections::HashMap, sync::Arc};

use super::{MAX_INTERFACES, NetworkSample, derive::rate, source::RawNetwork};
use std::time::Duration;

/// Cumulative counters kept as the reconciliation baseline.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct NetCounters {
    pub rx_bytes: u64,
    pub tx_bytes: u64,
    pub rx_packets: u64,
    pub tx_packets: u64,
}

fn counter_rate(prev: u64, cur: u64, dt_ms: u64, max_gap_ms: u64) -> Option<u64> {
    if dt_ms == 0 || dt_ms > max_gap_ms {
        return None;
    }
    let (value, reset) = rate(prev, cur, Duration::from_millis(dt_ms));
    (!reset).then_some(value)
}

/// Builds derived interface samples from the current raw list and the
/// previous counters. Rates are `None` for new interfaces, after resets,
/// and after gaps longer than `max_gap_ms`.
pub fn reconcile_networks(
    prev: &HashMap<Arc<str>, NetCounters>,
    cur: &[RawNetwork],
    dt_ms: u64,
    max_gap_ms: u64,
) -> Vec<NetworkSample> {
    let mut samples: Vec<NetworkSample> = cur
        .iter()
        .map(|net| {
            let before = prev.get(net.name.as_str());
            let (rx_bps, tx_bps) = match before {
                Some(before) => (
                    counter_rate(before.rx_bytes, net.rx_bytes, dt_ms, max_gap_ms),
                    counter_rate(before.tx_bytes, net.tx_bytes, dt_ms, max_gap_ms),
                ),
                None => (None, None),
            };
            NetworkSample {
                name: Arc::from(net.name.as_str()),
                rx_bytes: net.rx_bytes,
                tx_bytes: net.tx_bytes,
                rx_packets: net.rx_packets,
                tx_packets: net.tx_packets,
                rx_bps,
                tx_bps,
            }
        })
        .collect();
    samples.sort_by(|a, b| a.name.cmp(&b.name));
    samples.truncate(MAX_INTERFACES);
    samples
}

/// Aggregate receive/transmit rates: the sum over interfaces that have a
/// rate this round, or `None` when none do (never a fabricated zero sum…
/// except a genuine zero-traffic round, where every rate is `Some(0)`).
pub fn aggregate_rates(samples: &[NetworkSample]) -> (Option<u64>, Option<u64>) {
    let sum = |pick: fn(&NetworkSample) -> Option<u64>| {
        let mut any = false;
        let mut total = 0u64;
        for sample in samples {
            if let Some(value) = pick(sample) {
                any = true;
                total = total.saturating_add(value);
            }
        }
        any.then_some(total)
    };
    (sum(|s| s.rx_bps), sum(|s| s.tx_bps))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn net(name: &str, rx: u64, tx: u64) -> RawNetwork {
        RawNetwork {
            name: name.into(),
            rx_bytes: rx,
            tx_bytes: tx,
            rx_packets: rx / 10,
            tx_packets: tx / 10,
        }
    }

    fn baseline_of(samples: &[RawNetwork]) -> HashMap<Arc<str>, NetCounters> {
        samples
            .iter()
            .map(|n| {
                (
                    Arc::from(n.name.as_str()),
                    NetCounters {
                        rx_bytes: n.rx_bytes,
                        tx_bytes: n.tx_bytes,
                        rx_packets: n.rx_packets,
                        tx_packets: n.tx_packets,
                    },
                )
            })
            .collect()
    }

    #[test]
    fn network_interface_removal_rebaselines() {
        let prev = baseline_of(&[net("eth0", 1_000, 500), net("wlan0", 2_000, 100)]);
        // wlan0 vanished, eth0 advanced by 1_000 rx in 1 s.
        let cur = vec![net("eth0", 2_000, 500)];
        let samples = reconcile_networks(&prev, &cur, 1_000, 3_000);
        assert_eq!(samples.len(), 1);
        assert_eq!(samples[0].name.as_ref(), "eth0");
        assert_eq!(samples[0].rx_bps, Some(1_000));
        assert_eq!(samples[0].tx_bps, Some(0));
    }

    #[test]
    fn new_interface_has_no_rate_until_next_sample() {
        let prev = baseline_of(&[net("eth0", 1_000, 0)]);
        let cur = vec![net("eth0", 2_000, 0), net("eth1", 9_999, 9_999)];
        let samples = reconcile_networks(&prev, &cur, 1_000, 3_000);
        let eth1 = samples.iter().find(|s| s.name.as_ref() == "eth1").unwrap();
        assert_eq!(eth1.rx_bps, None);
        assert_eq!(eth1.rx_bytes, 9_999, "cumulative counters still shown");
        assert_eq!(aggregate_rates(&samples), (Some(1_000), Some(0)));
    }

    #[test]
    fn empty_and_unavailable_collections_are_safe() {
        let samples = reconcile_networks(&HashMap::new(), &[], 1_000, 3_000);
        assert!(samples.is_empty());
        assert_eq!(aggregate_rates(&samples), (None, None));
    }

    #[test]
    fn counter_reset_and_long_gap_suppress_rates() {
        let prev = baseline_of(&[net("eth0", 5_000, 5_000)]);
        let reset = reconcile_networks(&prev, &[net("eth0", 10, 12_000)], 1_000, 3_000);
        assert_eq!(reset[0].rx_bps, None, "rx counter went backwards");
        assert_eq!(reset[0].tx_bps, Some(7_000));
        let gap = reconcile_networks(&prev, &[net("eth0", 6_000, 6_000)], 10_000, 3_000);
        assert_eq!(gap[0].rx_bps, None);
        let zero_dt = reconcile_networks(&prev, &[net("eth0", 6_000, 6_000)], 0, 3_000);
        assert_eq!(zero_dt[0].rx_bps, None);
    }

    #[test]
    fn interfaces_are_sorted_and_capped() {
        let cur: Vec<RawNetwork> = (0..40).map(|i| net(&format!("eth{i:02}"), i, i)).collect();
        let samples = reconcile_networks(&HashMap::new(), &cur, 1_000, 3_000);
        assert_eq!(samples.len(), MAX_INTERFACES);
        assert!(samples.windows(2).all(|w| w[0].name < w[1].name));
    }
}
