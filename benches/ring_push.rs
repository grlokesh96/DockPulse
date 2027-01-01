//! `ring_push` bench (PERFORMANCE-BUDGET §4): capacities 60 / 600.
//! Success: < 100 ns/op.

use std::time::Instant;

use dockpulse::metrics::history::Ring;

fn bench(capacity: usize, iterations: usize) -> (u64, u64) {
    let mut ring: Ring<Option<f32>> = Ring::with_capacity(capacity);
    for i in 0..capacity {
        ring.push(Some(i as f32));
    }
    // Warm-up.
    for i in 0..10_000 {
        ring.push(Some(i as f32));
    }
    let mut samples = Vec::new();
    for _ in 0..15 {
        let start = Instant::now();
        for i in 0..iterations {
            ring.push(Some(i as f32));
        }
        let elapsed = start.elapsed().as_nanos() as u64;
        samples.push(elapsed / iterations as u64);
    }
    std::hint::black_box(&ring);
    samples.sort_unstable();
    (
        samples[samples.len() / 2],
        samples[(samples.len() as f64 * 0.95) as usize],
    )
}

fn main() {
    for capacity in [60usize, 600] {
        let (median, p95) = bench(capacity, 100_000);
        println!(
            "BENCH ring_push median_ns={median} p95_ns={p95} n={capacity} unit=ns_per_push"
        );
    }
}
