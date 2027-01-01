//! `record_serialize` bench (PERFORMANCE-BUDGET §4): ~400 B events.
//! Success: < 20 µs/event.

use std::time::Instant;

use dockpulse::record::schema::{to_line, ContainerStatBody, LifecycleBody, RecordEvent};

fn bench(name: &str, events: &[RecordEvent], iterations: usize) {
    let mut acc = 0usize;
    for _ in 0..1_000 {
        for event in events {
            acc += to_line(1, 0, event).map_or(0, |l| l.len());
        }
    }
    let mut samples = Vec::new();
    for _ in 0..15 {
        let start = Instant::now();
        for _ in 0..iterations {
            for event in events {
                acc += to_line(1, 0, event).map_or(0, |l| l.len());
            }
        }
        let elapsed = start.elapsed().as_nanos() as u64;
        samples.push(elapsed / (iterations * events.len()) as u64);
    }
    std::hint::black_box(acc);
    samples.sort_unstable();
    println!(
        "BENCH record_serialize_{name} median_ns={} p95_ns={} n={} unit=ns_per_event",
        samples[samples.len() / 2],
        samples[(samples.len() as f64 * 0.95) as usize],
        events.len()
    );
}

fn main() {
    let stats: Vec<RecordEvent> = (0..100)
        .map(|i| {
            RecordEvent::ContainerStat(ContainerStatBody {
                id12: format!("{i:012x}"),
                cpu_pct: Some(12.5),
                mem_used: Some(50_000_000),
                mem_limit: Some(512_000_000),
                mem_pct: Some(9.8),
                net_rx_bps: Some(1024.0),
                net_tx_bps: Some(2048.0),
                blk_read_bps: None,
                blk_write_bps: None,
                restart_count: 0,
                reset: false,
            })
        })
        .collect();
    let lifecycle: Vec<RecordEvent> = (0..100)
        .map(|i| {
            RecordEvent::Lifecycle(LifecycleBody {
                id12: format!("{i:012x}"),
                event: "die".into(),
                exit_code: Some(137),
                oom_killed: Some(false),
                health: None,
                at_ms: 60_000,
            })
        })
        .collect();
    bench("container_stat", &stats, 200);
    bench("lifecycle", &lifecycle, 200);
}
