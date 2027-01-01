//! `stats_derive` bench (PERFORMANCE-BUDGET §4): 1000 raw stats pairs
//! including resets and unlimited-memory containers.
//! Success: < 1 µs per container per tick. Std-only harness
//! (Criterion unavailable offline); warmup + medians, see scripts/bench.sh.

use std::time::Instant;

use dockpulse::{
    app::state::ContainerId,
    engine::{
        ContainerStatsRaw,
        stats::{PrevSample, derive},
    },
};

struct Lcg(u64);
impl Lcg {
    fn next(&mut self) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_502_977_953)
            .wrapping_add(1);
        self.0 >> 11
    }
}

fn raw(i: usize, lcg: &mut Lcg) -> (ContainerStatsRaw, PrevSample) {
    let reset = i % 97 == 0;
    let unlimited = i % 89 == 0;
    let cpu_prev = 1_000_000_000 + lcg.next() % 1_000_000;
    let raw = ContainerStatsRaw {
        id: ContainerId::new(&format!("{i:012x}")),
        read_at_unix_ms: 1_700_000_000_000,
        cpu_total_ns: Some(if reset {
            cpu_prev / 2
        } else {
            cpu_prev + 500_000_000
        }),
        system_ns: Some(99_000_000_000 + lcg.next() % 1_000_000_000),
        online_cpus: Some(4),
        mem_usage: Some(50_000_000 + lcg.next() % 200_000_000),
        mem_cache: Some(lcg.next() % 10_000_000),
        mem_limit_raw: Some(if unlimited { 0 } else { 512 * 1024 * 1024 }),
        mem_partial: false,
        networks: Vec::new(),
        blk_read_bytes: Some(lcg.next() % 1_000_000),
        blk_write_bytes: Some(lcg.next() % 1_000_000),
        blk_read_ops: Some(lcg.next() % 1_000),
        blk_write_ops: Some(lcg.next() % 1_000),
    };
    let prev = PrevSample {
        cpu_total_ns: cpu_prev,
        system_ns: raw.system_ns.unwrap() - 1_000_000_000,
        online_cpus: 4,
        net_rx_bytes: None,
        net_tx_bytes: None,
        blk_read_bytes: Some(0),
        blk_write_bytes: Some(0),
        blk_read_ops: Some(0),
        blk_write_ops: Some(0),
        at_ms: 0,
    };
    (raw, prev)
}

fn main() {
    let mut lcg = Lcg(0x9e37_79b9_7f4a_7c15);
    let fixtures: Vec<_> = (0..1000).map(|i| raw(i, &mut lcg)).collect();

    let run = |fixtures: &[(ContainerStatsRaw, PrevSample)]| -> u64 {
        let mut acc = 0u64;
        for (raw, prev) in fixtures {
            let m = derive(raw, Some(prev), 1_000, 1_000, Some(8_000_000_000));
            acc = acc.wrapping_add(m.mem_used.unwrap_or(0));
        }
        acc
    };
    // Warm-up (excluded from measurement).
    std::hint::black_box(run(&fixtures));
    let mut samples = Vec::new();
    for _ in 0..21 {
        let start = Instant::now();
        let acc = run(&fixtures);
        let elapsed = start.elapsed().as_nanos() as u64;
        std::hint::black_box(acc);
        samples.push(elapsed / fixtures.len() as u64);
    }
    samples.sort_unstable();
    let median = samples[samples.len() / 2];
    let p95 = samples[(samples.len() as f64 * 0.95) as usize];
    println!(
        "BENCH stats_derive median_ns={median} p95_ns={p95} n={} unit=ns_per_container",
        fixtures.len()
    );
}
