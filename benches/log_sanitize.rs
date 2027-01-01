//! `log_sanitize` bench (PERFORMANCE-BUDGET §4): clean / ANSI-heavy /
//! 4 KiB truncated lines. Success: > 50 MiB/s.

use std::time::Instant;

use dockpulse::sanitize::sanitize_text;

fn bench(name: &str, input: &str, iterations: usize) {
    for _ in 0..1_000 {
        std::hint::black_box(sanitize_text(input));
    }
    let mut samples = Vec::new();
    for _ in 0..15 {
        let start = Instant::now();
        for _ in 0..iterations {
            std::hint::black_box(sanitize_text(input));
        }
        samples.push(start.elapsed());
    }
    samples.sort();
    let median = samples[samples.len() / 2];
    let bytes = input.len() as f64 * iterations as f64;
    let mib_s = bytes / median.as_secs_f64() / (1024.0 * 1024.0);
    println!(
        "BENCH log_sanitize_{name} median_ns_per_kib={} mib_s={mib_s:.1} n={} unit=ns_per_kib",
        median.as_nanos() as u64 * 1024 / (input.len() as u64 * iterations as u64),
        input.len()
    );
}

fn main() {
    let clean = "2026-01-01T00:00:00Z INFO  worker-7 processed batch 4815162342 in 12ms ok\n";
    let mut ansi = String::from("\x1b[31mERROR\x1b[0m \x1b[1mbold\x1b[0m plain ");
    while ansi.len() < 512 {
        ansi.push_str("\x1b[32mgreen\x1b[0m text \x1b]8;;http://x\x07link\x1b]8;;\x07 ");
    }
    ansi.push('\n');
    let big: String = "x".repeat(4096);
    bench("clean", clean, 20_000);
    bench("ansi_heavy", &ansi, 20_000);
    bench("truncated_4kib", &big, 5_000);
}
