//! `render_frame` bench (PERFORMANCE-BUDGET §4): W3-shaped state
//! (100 running containers) via ratatui `TestBackend`, 120x30 and
//! 160x50. Success: < 5 ms/frame.

use std::{sync::Arc, time::Instant};

use dockpulse::{
    app::{
        event::AppEvent,
        state::{AppState, ContainerState, Health},
        update::update,
    },
    cli::{Mode, Settings},
    engine::discovery::EngineKind,
    engine::ContainerInfo,
    logs::LogLimits,
    ui::{self, theme::ThemeKind},
};
use ratatui::{backend::TestBackend, Terminal};

fn settings() -> Settings {
    Settings {
        mode: Mode::Monitor,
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

fn state_with_containers(n: usize) -> AppState {
    let mut state = AppState::new(settings());
    update(&mut state, AppEvent::Tick(1_000));
    let containers: Vec<ContainerInfo> = (0..n)
        .map(|i| ContainerInfo {
            id: dockpulse::app::state::ContainerId::new(&format!("{i:064x}")),
            name: Arc::from(format!("container-{i}")),
            image: Arc::from("registry.example/app:latest"),
            state: ContainerState::Running,
            health: Health::Healthy,
            ..ContainerInfo::default()
        })
        .collect();
    update(
        &mut state,
        AppEvent::EngineInventory {
            epoch: 1,
            containers,
            now_unix_ms: 1_700_000_000_000,
        },
    );
    state
}

fn bench(state: &mut AppState, width: u16, height: u16, label: &str) {
    update(state, AppEvent::Resize(width, height));
    let backend = TestBackend::new(width, height);
    let mut terminal = Terminal::new(backend).expect("test terminal");
    // Warm-up (also settles the diff buffer).
    for _ in 0..20 {
        terminal.draw(|f| ui::render(f, state)).expect("draw");
    }
    let mut samples = Vec::new();
    for _ in 0..30 {
        let start = Instant::now();
        terminal.draw(|f| ui::render(f, state)).expect("draw");
        samples.push(start.elapsed().as_nanos() as u64);
    }
    samples.sort_unstable();
    println!(
        "BENCH render_frame_{label} median_ns={} p95_ns={} n={} unit=ns_per_frame",
        samples[samples.len() / 2],
        samples[(samples.len() as f64 * 0.95) as usize],
        samples.len()
    );
}

fn rss_kb() -> u64 {
    for (path, keys) in [
        ("/proc/self/smaps_rollup", &["Rss:", "VmRSS:"][..]),
        ("/proc/self/status", &["VmRSS:"][..]),
    ] {
        let text = std::fs::read_to_string(path).unwrap_or_default();
        for line in text.lines() {
            for key in keys {
                if let Some(rest) = line.strip_prefix(key) {
                    if let Some(n) = rest.split_whitespace().next().and_then(|s| s.parse().ok()) {
                        return n;
                    }
                }
            }
        }
    }
    0
}

fn frames_rss() {
    // MEMORY-MANAGEMENT §6: RSS delta over 10 000 rendered frames must
    // stay < 1% (allocator arming from the first frames excluded by
    // warming up 200 frames before the baseline read).
    let mut state = state_with_containers(100);
    let backend = TestBackend::new(120, 30);
    let mut terminal = Terminal::new(backend).expect("terminal");
    let draw = |terminal: &mut Terminal<TestBackend>, state: &mut AppState| {
        terminal
            .draw(|frame| ui::render(frame, state))
            .expect("draw");
    };
    for _ in 0..200 {
        draw(&mut terminal, &mut state);
    }
    let before = rss_kb();
    let frames: usize = std::env::var("DOCKPULSE_RENDER_FRAMES")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(10_000);
    for _ in 0..frames {
        draw(&mut terminal, &mut state);
    }
    let after = rss_kb();
    let delta_pct = if before > 0 {
        (after as f64 - before as f64) / before as f64 * 100.0
    } else {
        0.0
    };
    println!(
        "FRAMES frames={frames} rss_before_kb={before} rss_after_kb={after} delta_pct={delta_pct:.2}"
    );
}

fn main() {
    if std::env::var_os("DOCKPULSE_RENDER_FRAMES").is_some() {
        frames_rss();
        return;
    }
    let mut state = state_with_containers(100);
    bench(&mut state, 120, 30, "w3_120x30");
    bench(&mut state, 160, 50, "w3_160x50");
    let mut empty = state_with_containers(0);
    bench(&mut empty, 120, 30, "w0_120x30");
}
