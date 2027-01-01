//! `diag_eval` bench (PERFORMANCE-BUDGET §4): 100 containers x 10 rules.
//! Success: < 500 µs/eval.

use std::{sync::Arc, time::Instant};

use dockpulse::{
    app::state::ContainerId,
    config::DiagConfig,
    diag::{ContainerFeed, ContainerSample, DiagEngine, DiagInputs, HealthObs, HostFeed},
};

fn inputs(containers: usize, samples_per: usize) -> DiagInputs {
    let mut feeds = Vec::with_capacity(containers);
    for i in 0..containers {
        let samples = (0..samples_per)
            .map(|s| ContainerSample {
                at_ms: s as u64 * 1_000,
                cpu_pct: Some(5.0 + (s as f32) * 0.1),
                mem_pct: Some(40.0),
                mem_used: Some(100_000_000),
                mem_limit: Some(256_000_000),
                restarts: Some(0),
                health: HealthObs::Healthy,
                running: true,
                ..ContainerSample::default()
            })
            .collect();
        feeds.push(ContainerFeed {
            id: ContainerId::new(&format!("{i:064x}")),
            name: Arc::from(format!("ctr-{i}")),
            samples,
            present_running: true,
        });
    }
    DiagInputs {
        host: vec![HostFeed {
            at_ms: 60_000,
            cpu_pct: Some(25.0),
            mounts: Vec::new(),
            stale: false,
        }],
        containers: feeds,
        events: Vec::new(),
    }
}

fn bench(cfg: &DiagConfig, data: &DiagInputs, label: &str) {
    let mut engine = DiagEngine::new();
    // Warm-up.
    for now in 0..20 {
        std::hint::black_box(engine.evaluate(data, cfg, 60_000 + now));
    }
    let mut samples = Vec::new();
    for round in 0..21 {
        let start = Instant::now();
        let deltas = engine.evaluate(data, cfg, 70_000 + round * 1_000);
        std::hint::black_box(&deltas);
        samples.push(start.elapsed().as_nanos() as u64);
    }
    samples.sort_unstable();
    println!(
        "BENCH diag_eval_{label} median_ns={} p95_ns={} n=100 unit=ns_per_eval",
        samples[samples.len() / 2],
        samples[(samples.len() as f64 * 0.95) as usize]
    );
}

fn bench_empty(cfg: &DiagConfig, label: &str) {
    // Engine pre-populated with 100 containers' trackers, then measured
    // with inputs carrying zero samples: isolates per-rule evals +
    // steps 4–6 from ingestion.
    let mut engine = DiagEngine::new();
    let full = inputs(100, 2);
    for now in 0..5 {
        std::hint::black_box(engine.evaluate(&full, cfg, 60_000 + now));
    }
    let empty = inputs(100, 0);
    let mut samples = Vec::new();
    for round in 0..21 {
        let start = Instant::now();
        let deltas = engine.evaluate(&empty, cfg, 70_000 + round * 1_000);
        std::hint::black_box(&deltas);
        samples.push(start.elapsed().as_nanos() as u64);
    }
    samples.sort_unstable();
    println!(
        "BENCH diag_eval_{label} median_ns={} p95_ns={} n=100 unit=ns_per_eval",
        samples[samples.len() / 2],
        samples[(samples.len() as f64 * 0.95) as usize]
    );
}

fn bench_rules(rules: &[&str]) {
    // Bisect: production-shaped inputs, one rule enabled at a time.
    let cfg = DiagConfig {
        enabled_rules: rules.iter().map(|r| (*r).to_owned()).collect(),
        ..DiagConfig::default()
    };
    let data = inputs(100, 2);
    let mut engine = DiagEngine::new();
    for now in 0..20 {
        std::hint::black_box(engine.evaluate(&data, &cfg, 60_000 + now));
    }
    let mut samples = Vec::new();
    for round in 0..21 {
        let start = Instant::now();
        let deltas = engine.evaluate(&data, &cfg, 70_000 + round * 1_000);
        std::hint::black_box(&deltas);
        samples.push(start.elapsed().as_nanos() as u64);
    }
    samples.sort_unstable();
    println!(
        "BENCH diag_eval_only_{} median_ns={} p95_ns={} n=100 unit=ns_per_eval",
        rules.join("_").to_ascii_lowercase(),
        samples[samples.len() / 2],
        samples[(samples.len() as f64 * 0.95) as usize]
    );
}

fn main() {
    let cfg = DiagConfig::default();
    for rule in ["D001", "D003", "D004", "D006", "D007", "D008"] {
        bench_rules(&[rule]);
    }
    // Production shape: the reducer buffers samples since the last
    // evaluation (every 5th 100 ms tick; stats cadence 1 s), so ~2
    // fresh samples per container per eval is the realistic fixture.
    bench(&cfg, &inputs(100, 2), "buffered2");
    // Stress shape: a full 60-sample window per container.
    bench(&cfg, &inputs(100, 60), "window60");
    bench_empty(&cfg, "nosamples");
}
