//! `replay_read` + `replay_seek` benches (PERFORMANCE-BUDGET §4):
//! a generated ~200k-event recording (~25 MiB at ~125 B/line) streamed
//! through the production `Reader`; seek p95 over 200 random seeks.
//! Success: > 200 k events/s read; seek p95 < 50 ms.

use std::{io::Write, time::Instant};

use dockpulse::{
    record::schema::{
        ContainerStatBody, HeaderBody, HeaderHost, HeaderOptions, RecordEvent, to_line,
    },
    replay::Reader,
};

const EVENTS: u64 = 200_000;

fn generate(path: &str) {
    let header = RecordEvent::Header(HeaderBody {
        schema: "dockpulse.record/1".into(),
        tool_version: "bench".into(),
        recorded_at_ms: 1_700_000_000_000,
        tick_ms: 100,
        first_seq: 1,
        options: HeaderOptions {
            include_logs: false,
            stats_every: 1_000,
            max_bytes: 0,
        },
        host: HeaderHost::default(),
    });
    let mut file = std::fs::File::create(path).expect("create bench recording");
    let mut seq = 1u64;
    writeln!(file, "{}", to_line(seq, 0, &header).expect("header")).expect("write");
    seq += 1;
    let mut buf = String::with_capacity(1 << 20);
    for i in 0..EVENTS {
        let body = RecordEvent::ContainerStat(ContainerStatBody {
            id12: format!("{:012x}", i % 100),
            cpu_pct: Some(1.5),
            mem_used: Some(50_000_000),
            mem_limit: Some(512_000_000),
            mem_pct: Some(9.8),
            net_rx_bps: None,
            net_tx_bps: None,
            blk_read_bps: None,
            blk_write_bps: None,
            restart_count: 0,
            reset: false,
        });
        buf.push_str(&to_line(seq, i * 10, &body).expect("line"));
        buf.push('\n');
        seq += 1;
        if buf.len() >= 1 << 20 {
            file.write_all(buf.as_bytes()).expect("write chunk");
            buf.clear();
        }
    }
    file.write_all(buf.as_bytes()).expect("write tail");
}

fn percentile(mut samples: Vec<u64>, q: f64) -> u64 {
    samples.sort_unstable();
    samples[(samples.len() as f64 * q) as usize]
}

fn main() {
    let path = "/tmp/dockpulse-bench-replay.jsonl";
    generate(path);
    let size = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);

    // Streaming read (index build at open excluded via reopen per pass;
    // report stream-only rate over 3 passes, median).
    let mut rates = Vec::new();
    for _ in 0..3 {
        let mut reader = Reader::open(std::path::Path::new(path)).expect("open");
        let start = Instant::now();
        let mut count = 0u64;
        while let Some(envelope) = reader.next_envelope().expect("read") {
            std::hint::black_box(&envelope.event);
            count += 1;
        }
        let secs = start.elapsed().as_secs_f64();
        rates.push(count as f64 / secs);
        assert_eq!(count, EVENTS, "header consumed at open; events streamed");
    }
    rates.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let median_rate = rates[1] as u64;
    println!(
        "BENCH replay_read median_ns={} p95_ns={} n={} unit=ns_per_event events_per_s={median_rate} file_bytes={size}",
        1_000_000_000u64 / median_rate.max(1),
        1_000_000_000u64 / median_rate.max(1),
        EVENTS
    );

    // Seek p95: random index seeks + one envelope read each.
    let mut reader = Reader::open(std::path::Path::new(path)).expect("open");
    let index: Vec<_> = reader
        .index()
        .iter()
        .map(|e| (e.offset, e.seq_before, e.line_no))
        .collect();
    assert!(!index.is_empty(), "index built");
    let mut seed = 0x1234_5678_9abc_def0u64;
    let mut samples = Vec::new();
    for _ in 0..200 {
        seed = seed.wrapping_mul(6_364_136_223_502_977_953).wrapping_add(1);
        let pick = (seed >> 33) as usize % index.len();
        let (offset, seq_before, line_no) = index[pick];
        let start = Instant::now();
        reader
            .seek_to_offset(offset, seq_before, line_no)
            .expect("seek");
        let env = reader.next_envelope().expect("read after seek");
        std::hint::black_box(env);
        samples.push(start.elapsed().as_nanos() as u64);
    }
    let sorted = samples.clone();
    println!(
        "BENCH replay_seek median_ns={} p95_ns={} n=200 unit=ns_per_seek",
        percentile(sorted.clone(), 0.5),
        percentile(sorted, 0.95)
    );
    let _ = std::fs::remove_file(path);
}
