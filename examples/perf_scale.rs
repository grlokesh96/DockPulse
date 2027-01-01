//! Phase 09 scale harness (PERFORMANCE-BUDGET §2 workloads W0–W4/W11,
//! MEMORY-MANAGEMENT §6 soak). Drives the production collector +
//! reducer topology against `MockEngine` (no daemon), plus host-sample
//! and input-latency probes. Deterministic synthetic containers;
//! see `docs/planning/PERFORMANCE-RESULTS.md` for methodology and the
//! sandbox labelling of every number this prints.
//!
//! Modes:
//!   scale --containers N --seconds S [--record] [--interval-ms M]
//!   host --samples N
//!   inputlatency --seconds S
//!   soak --containers N        (prints SOAK rss lines every 10 s)

use std::{
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use dockpulse::{
    app::{
        event::AppEvent,
        state::{AppState, ContainerState, Health},
        update::update,
    },
    cli::{Mode, Settings},
    clock::{Clock, RealClock},
    collect::{CollectorConfig, ENGINE_QUEUE, EngineCollector},
    engine::{ContainerInfo, ContainerStatsRaw, discovery::EngineKind, mock::MockEngine},
    logs::{LogLimits, LogStreamManager},
    ui::theme::ThemeKind,
};

fn settings(mode: Mode) -> Settings {
    Settings {
        mode,
        theme: ThemeKind::Dark,
        ascii: false,
        alt_screen: true,
        refresh_ms: 1_000,
        docker_host: None,
        mouse: false,
        history_samples: 60,
        log_tail: 200,
        log_limits: LogLimits::default(),
        diag: dockpulse::config::DiagConfig::default(),
        record: dockpulse::config::RecordConfig::default(),
        record_runtime: None,
        replay_runtime: None,
        demo_speed: None,
        allow_actions: false,
        engine: EngineKind::Auto,
    }
}

fn container(i: usize) -> ContainerInfo {
    ContainerInfo {
        id: dockpulse::app::state::ContainerId::new(&format!("{i:064x}")),
        name: Arc::from(format!("ctr-{i}")),
        image: Arc::from("registry.example/app:latest"),
        state: ContainerState::Running,
        health: Health::Healthy,
        ..ContainerInfo::default()
    }
}

fn raw_stats(i: usize, round: u64) -> ContainerStatsRaw {
    let base = 1_000_000_000u64 + round * 1_000_000_000;
    ContainerStatsRaw {
        id: dockpulse::app::state::ContainerId::new(&format!("{i:064x}")),
        read_at_unix_ms: 1_700_000_000_000 + round * 1_000,
        cpu_total_ns: Some(base + (i as u64) * 1_000_000),
        system_ns: Some(99_000_000_000 + round * 1_000_000_000),
        online_cpus: Some(2),
        mem_usage: Some(50_000_000 + (i as u64) * 1_000),
        mem_cache: Some(5_000_000),
        mem_limit_raw: Some(512 * 1024 * 1024),
        mem_partial: false,
        networks: Vec::new(),
        blk_read_bytes: Some(round * 4096),
        blk_write_bytes: Some(round * 8192),
        blk_read_ops: Some(round * 10),
        blk_write_ops: Some(round * 10),
    }
}

fn percentile(mut v: Vec<u64>, q: f64) -> u64 {
    if v.is_empty() {
        return 0;
    }
    v.sort_unstable();
    v[(v.len() as f64 * q).min((v.len() - 1) as f64) as usize]
}

fn rss_kb() -> u64 {
    // smaps_rollup `Rss:` (this kernel) with `/proc/self/status`
    // `VmRSS:` fallback — same resident set both ways.
    for (path, keys) in [
        ("/proc/self/smaps_rollup", &["Rss:", "VmRSS:"][..]),
        ("/proc/self/status", &["VmRSS:"][..]),
    ] {
        let text = std::fs::read_to_string(path).unwrap_or_default();
        for line in text.lines() {
            for key in keys {
                if let Some(rest) = line.strip_prefix(key)
                    && let Some(n) = rest.split_whitespace().next().and_then(|s| s.parse().ok())
                {
                    return n;
                }
            }
        }
    }
    0
}

fn cpu_seconds() -> f64 {
    // /proc/self/stat fields 14/15: utime/stime in clock ticks (100 Hz).
    let text = std::fs::read_to_string("/proc/self/stat").unwrap_or_default();
    let fields: Vec<&str> = text.split_whitespace().collect();
    let ticks = |idx: usize| {
        fields
            .get(idx)
            .and_then(|s| s.parse::<u64>().ok())
            .unwrap_or(0)
    };
    (ticks(13) + ticks(14)) as f64 * 0.01
}

fn arg(args: &[String], name: &str, default: &str) -> String {
    args.windows(2)
        .find(|w| w[0] == name)
        .map(|w| w[1].clone())
        .unwrap_or_else(|| default.to_owned())
}

async fn run_scale(containers: usize, seconds: u64, record: bool, interval_ms: u64, soak: bool) {
    let mock = Arc::new(MockEngine::new());
    let infos: Vec<ContainerInfo> = (0..containers).map(container).collect();
    mock.set_containers(infos.clone());
    for (i, info) in infos.iter().enumerate() {
        mock.set_stats(info.id.clone(), Ok(raw_stats(i, 1)));
    }
    let clock: Arc<dyn Clock> = Arc::new(RealClock::new());
    let (tx, mut rx) = tokio::sync::mpsc::channel::<AppEvent>(ENGINE_QUEUE);
    let sweeps: Arc<Mutex<Vec<u64>>> = Arc::new(Mutex::new(Vec::new()));
    let gaps: Arc<Mutex<Vec<u64>>> = Arc::new(Mutex::new(Vec::new()));

    let collector = {
        let mock = mock.clone();
        let infos = infos.clone();
        let tx = tx.clone();
        let clock = clock.clone();
        let sweeps = sweeps.clone();
        let gaps = gaps.clone();
        tokio::spawn(async move {
            let mut collector = EngineCollector::new(
                CollectorConfig::new(Duration::from_millis(interval_ms), None),
                clock,
            );
            let mut round = 0u64;
            let mut last_start: Option<Instant> = None;
            loop {
                round += 1;
                // Keep counters advancing so derive sees realistic deltas.
                for (i, info) in infos.iter().enumerate() {
                    mock.set_stats(info.id.clone(), Ok(raw_stats(i, round)));
                }
                let start = Instant::now();
                if let Some(prev) = last_start {
                    gaps.lock()
                        .expect("gaps")
                        .push(prev.elapsed().as_millis() as u64);
                }
                last_start = Some(start);
                let _ = collector.poll_once(mock.as_ref(), &tx).await;
                sweeps
                    .lock()
                    .expect("sweeps")
                    .push(start.elapsed().as_nanos() as u64);
                tokio::time::sleep(Duration::from_millis(interval_ms)).await;
            }
        })
    };

    let mut state = AppState::new(settings(if record { Mode::Record } else { Mode::Monitor }));
    if record {
        use dockpulse::record::writer::{FileSink, RecordStart};
        let file = std::fs::File::create("/tmp/dockpulse-perf-scale.jsonl").expect("rec file");
        let recorder = dockpulse::record::Recorder::start(
            FileSink::new(file),
            RecordStart {
                duration_ms: 0,
                max_bytes: 0,
                stats_every: 1_000,
                tick_ms: 100,
                include_logs: false,
                include_host: false,
                tool_version: "perf-scale".into(),
            },
        );
        state.recorder = Some(recorder);
    }

    let deadline = if soak {
        Instant::now() + Duration::from_secs(365 * 24 * 3600)
    } else {
        Instant::now() + Duration::from_secs(seconds)
    };
    let mut tick_lag: Vec<u64> = Vec::new();
    let mut applied = 0u64;
    let mut reducer_ns = 0u64;
    let mut ticker = tokio::time::interval(Duration::from_millis(100));
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut next_tick_due = Instant::now();
    let soak_start = Instant::now();
    let mut next_soak_print = soak_start + Duration::from_secs(10);
    loop {
        if Instant::now() >= deadline && !soak {
            break;
        }
        tokio::select! {
            biased;
            maybe_event = rx.recv() => {
                let Some(event) = maybe_event else { break };
                let hook_event = if record { Some(event.clone()) } else { None };
                let t0 = Instant::now();
                update(&mut state, event);
                reducer_ns += t0.elapsed().as_nanos() as u64;
                applied += 1;
                if let Some(ev) = hook_event {
                    dockpulse::app::record_hook(&mut state, &ev);
                }
            }
            _ = ticker.tick() => {
                let lag = Instant::now().saturating_duration_since(next_tick_due);
                tick_lag.push(lag.as_nanos() as u64);
                next_tick_due = Instant::now() + Duration::from_millis(100);
                let t0 = Instant::now();
                update(&mut state, AppEvent::Tick(clock.now_tick()));
                reducer_ns += t0.elapsed().as_nanos() as u64;
            }
            _ = tokio::time::sleep(Duration::from_millis(5)) => {}
        }
        if soak && Instant::now() >= next_soak_print {
            println!(
                "SOAK t_s={} rss_kb={}",
                soak_start.elapsed().as_secs(),
                rss_kb()
            );
            use std::io::Write;
            let _ = std::io::stdout().flush();
            next_soak_print += Duration::from_secs(10);
        }
    }
    collector.abort();
    let _ = collector.await;

    let sweeps = sweeps.lock().expect("sweeps").clone();
    let gaps = gaps.lock().expect("gaps").clone();
    eprintln!(
        "SCALE containers={containers} seconds={} record={record} rounds={} sweep_median_ms={:.3} sweep_p95_ms={:.3} achieved_interval_ms={} tick_lag_p50_ms={:.3} tick_lag_p99_ms={:.3} applied_events={applied} reducer_busy_pct={:.2} rss_kb={} cpu_s={:.2}",
        if soak {
            soak_start.elapsed().as_secs()
        } else {
            seconds
        },
        sweeps.len(),
        percentile(sweeps.clone(), 0.5) as f64 / 1e6,
        percentile(sweeps.clone(), 0.95) as f64 / 1e6,
        percentile(gaps, 0.5),
        percentile(tick_lag.clone(), 0.5) as f64 / 1e6,
        percentile(tick_lag, 0.99) as f64 / 1e6,
        reducer_ns as f64 / soak_start.elapsed().as_nanos().max(1) as f64 * 100.0,
        rss_kb(),
        cpu_seconds(),
    );
}

fn run_host(samples: usize) {
    use dockpulse::metrics::{host::SysinfoSource, source::HostSource};
    let t0 = Instant::now();
    let mut source = SysinfoSource::new();
    let construct_ms = t0.elapsed().as_millis();
    let mut times = Vec::new();
    for _ in 0..samples {
        let start = Instant::now();
        std::hint::black_box(source.sample().expect("sample"));
        times.push(start.elapsed().as_nanos() as u64);
    }
    println!(
        "HOST construct_ms={construct_ms} sample_median_ms={:.3} sample_p95_ms={:.3} samples={}",
        percentile(times.clone(), 0.5) as f64 / 1e6,
        percentile(times, 0.95) as f64 / 1e6,
        samples
    );
}

async fn run_input_latency(seconds: u64) {
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use dockpulse::app::run_loop;
    let mut state = AppState::new(settings(Mode::Monitor));
    update(&mut state, AppEvent::Tick(1_000));
    update(
        &mut state,
        AppEvent::EngineInventory {
            epoch: 1,
            containers: (0..10).map(container).collect(),
            now_unix_ms: 1_700_000_000_000,
        },
    );
    let (tx, mut rx) = tokio::sync::mpsc::channel::<AppEvent>(64);
    let (host_tx, host_rx) = tokio::sync::mpsc::channel::<AppEvent>(4);
    let (engine_tx, engine_rx) = tokio::sync::mpsc::channel::<AppEvent>(4);
    let (log_tx, log_rx) = tokio::sync::mpsc::channel::<AppEvent>(4);
    let draws: Arc<Mutex<Vec<Instant>>> = Arc::new(Mutex::new(Vec::new()));
    let sends: Arc<Mutex<Vec<Instant>>> = Arc::new(Mutex::new(Vec::new()));
    let clock: Arc<dyn Clock> = Arc::new(RealClock::new());
    let interrupt = std::sync::atomic::AtomicBool::new(false);
    let mut manager = LogStreamManager::disabled();
    let draws2 = draws.clone();
    let handle = tokio::spawn(async move {
        run_loop(
            &mut state,
            &mut rx,
            host_rx,
            engine_rx,
            log_rx,
            log_tx,
            &mut manager,
            engine_tx,
            None,
            clock,
            &interrupt,
            move |_state| {
                draws2.lock().expect("draws").push(Instant::now());
                Ok(())
            },
        )
        .await
    });
    let deadline = Instant::now() + Duration::from_secs(seconds);
    while Instant::now() < deadline {
        sends.lock().expect("sends").push(Instant::now());
        let _ = tx
            .send(AppEvent::Input(KeyEvent::new(
                KeyCode::Char('j'),
                KeyModifiers::NONE,
            )))
            .await;
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    drop(tx);
    drop(host_tx);
    // engine_tx/log_tx are owned by the run_loop task; closing the
    // input channel above is what ends the loop.
    let _ = tokio::time::timeout(Duration::from_secs(5), handle).await;
    let sends = sends.lock().expect("sends").clone();
    let draws = draws.lock().expect("draws").clone();
    let mut latencies = Vec::new();
    for sent in &sends {
        if let Some(draw) = draws.iter().find(|d| *d >= sent) {
            latencies.push(draw.saturating_duration_since(*sent).as_nanos() as u64);
        }
    }
    println!(
        "INPUTLATENCY keys={} measured={} median_ms={:.3} p95_ms={:.3} max_ms={:.3}",
        sends.len(),
        latencies.len(),
        percentile(latencies.clone(), 0.5) as f64 / 1e6,
        percentile(latencies.clone(), 0.95) as f64 / 1e6,
        percentile(latencies, 0.999) as f64 / 1e6,
    );
}

#[tokio::main(flavor = "current_thread")]
async fn main() {
    let args: Vec<String> = std::env::args().collect();
    let mode = args.get(1).map_or("scale", String::as_str);
    match mode {
        "host" => {
            let samples: usize = arg(&args, "--samples", "100").parse().unwrap();
            run_host(samples);
        }
        "inputlatency" => {
            let seconds: u64 = arg(&args, "--seconds", "30").parse().unwrap();
            run_input_latency(seconds).await;
        }
        "soak" => {
            let containers: usize = arg(&args, "--containers", "100").parse().unwrap();
            run_scale(containers, u64::MAX, false, 1_000, true).await;
        }
        _ => {
            let containers: usize = arg(&args, "--containers", "100").parse().unwrap();
            let seconds: u64 = arg(&args, "--seconds", "20").parse().unwrap();
            let interval_ms: u64 = arg(&args, "--interval-ms", "1000").parse().unwrap();
            let record = args.iter().any(|a| a == "--record");
            run_scale(containers, seconds, record, interval_ms, false).await;
        }
    }
    let _ = std::fs::remove_file("/tmp/dockpulse-perf-scale.jsonl");
}
