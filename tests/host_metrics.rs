//! Phase 02 integration: mocked (FakeHost / recorded raw) sources drive the
//! reducer and renderer. Nothing here reads the test machine's real metrics.

use std::{sync::Arc, time::Duration};

use dockpulse::{
    app::{
        event::AppEvent,
        state::{AppState, Severity},
        update::update,
    },
    cli::{Mode, Settings},
    metrics::{
        HostSample, MountUsage, NetworkSample,
        derive::HostDeriver,
        source::{FakeHost, HostError, HostSource, RawDisk, RawHost, RawNetwork},
    },
    ui::{self, theme::ThemeKind},
};
use ratatui::{Terminal, backend::TestBackend, buffer::Buffer};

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
        log_limits: dockpulse::logs::LogLimits::default(),
        diag: dockpulse::config::DiagConfig::default(),
        record: dockpulse::config::RecordConfig::default(),
        record_runtime: None,
        replay_runtime: None,
        demo_speed: None,
        allow_actions: false,
        engine: dockpulse::engine::discovery::EngineKind::Auto,
    }
}

fn render(state: &AppState, width: u16, height: u16) -> String {
    let mut terminal = Terminal::new(TestBackend::new(width, height)).expect("backend");
    terminal
        .draw(|frame| ui::render(frame, state))
        .expect("draw");
    let buffer = terminal.backend().buffer();
    text(buffer)
}

fn text(buffer: &Buffer) -> String {
    let area = buffer.area;
    (0..area.height)
        .map(|y| {
            (0..area.width)
                .map(|x| buffer[(x, y)].symbol().to_owned())
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn raw_at(i: u64) -> RawHost {
    RawHost {
        at_ms: i * 1_000,
        cpu_pct: Some(20.0 + (i % 10) as f32),
        per_core_pct: vec![10.0, 20.0, 30.0, 40.0],
        mem_used: Some(8 * 1024 * 1024 * 1024),
        mem_total: Some(16 * 1024 * 1024 * 1024),
        mem_available: Some(7 * 1024 * 1024 * 1024),
        mem_free: Some(1024 * 1024 * 1024),
        swap_used: Some(512 * 1024 * 1024),
        swap_total: Some(2 * 1024 * 1024 * 1024),
        load1: Some(1.25),
        uptime_s: Some(3_600 + i),
        disk_read_total: Some(i * 1_000_000),
        disk_write_total: Some(i * 500_000),
        disks: vec![RawDisk {
            name: "sda1".into(),
            mount_point: "/".into(),
            file_system: "ext4".into(),
            total: 100 * 1024 * 1024 * 1024,
            available: 40 * 1024 * 1024 * 1024,
            ..RawDisk::default()
        }],
        networks: vec![RawNetwork {
            name: "eth0".into(),
            rx_bytes: i * 2_000_000,
            tx_bytes: i * 1_000_000,
            rx_packets: i * 100,
            tx_packets: i * 50,
        }],
        os: Some("TestOS".into()),
        kernel: Some("6.8.0-test".into()),
    }
}

#[test]
fn fake_host_drives_full_strip_snapshot() {
    let mut fake = FakeHost::new((0..60).map(raw_at).collect());
    let mut deriver = HostDeriver::new(Duration::from_secs(1));
    let mut state = AppState::new(settings());
    update(&mut state, AppEvent::Tick(0));

    for i in 0..60 {
        let raw = fake.sample().expect("recorded sample");
        let sample = deriver.derive(&raw, i * 1_000);
        update(&mut state, AppEvent::HostSample(sample));
        update(&mut state, AppEvent::Tick(i * 1_000));
    }

    assert_eq!(state.host.mem_pct, Some(50.0));
    assert_eq!(state.host.swap_pct, Some(25.0));
    assert_eq!(state.host.mounts.len(), 1);
    assert_eq!(state.host.mounts[0].used_pct, 60.0);
    assert_eq!(state.host.networks[0].rx_bps, Some(2_000_000));
    assert_eq!(state.host_counters.failed_samples, 0);
    assert_eq!(state.history.cpu.len(), 60);

    let frame = render(&state, 160, 50);
    assert!(frame.contains("CPU"), "{frame}");
    assert!(frame.contains("SWAP"), "{frame}");
    assert!(frame.contains("DISK /"), "{frame}");
    assert!(frame.contains("CORES"), "{frame}");
    assert!(frame.contains("eth0"), "{frame}");
    assert!(
        frame.contains("TestOS 6.8.0-test"),
        "header OS/kernel: {frame}"
    );
}

#[test]
fn unsupported_metrics_render_as_dash() {
    // A platform with no swap, no load average, pseudo disks only, and no
    // networks: every gauge must be `-`, never a fabricated zero.
    let raw = RawHost {
        at_ms: 0,
        cpu_pct: None,
        mem_used: Some(1),
        mem_total: Some(4),
        swap_used: None,
        swap_total: None,
        load1: None,
        disks: vec![RawDisk {
            name: "tmpfs".into(),
            mount_point: "/run".into(),
            file_system: "tmpfs".into(),
            total: 100,
            available: 50,
            ..RawDisk::default()
        }],
        networks: Vec::new(),
        ..RawHost::default()
    };
    let mut deriver = HostDeriver::new(Duration::from_secs(1));
    let sample = deriver.derive(&raw, 0);
    assert!(sample.mounts.is_empty());
    assert!(sample.networks.is_empty());
    assert_eq!(sample.load1, None);
    assert_eq!(sample.net_rx_bps, None);

    let mut state = AppState::new(settings());
    update(&mut state, AppEvent::Tick(0));
    update(&mut state, AppEvent::HostSample(sample));
    let frame = render(&state, 80, 24);
    assert!(frame.contains("CPU -"), "{frame}");
    assert!(frame.contains("SWAP -"), "{frame}");
    assert!(frame.contains("DISK -"), "{frame}");
}

#[test]
fn refresh_failure_keeps_previous_values_and_flags_stale() {
    let mut state = AppState::new(settings());
    update(&mut state, AppEvent::Tick(0));
    let good = HostSample {
        at_ms: 0,
        cpu_pct: Some(42.0),
        ..HostSample::default()
    };
    update(&mut state, AppEvent::HostSample(Arc::new(good)));

    update(
        &mut state,
        AppEvent::HostError(HostError::RefreshFailed("boom".into())),
    );
    update(
        &mut state,
        AppEvent::HostError(HostError::RefreshFailed("boom again".into())),
    );

    assert_eq!(state.host.cpu_pct, Some(42.0), "previous values kept");
    assert_eq!(state.host_counters.failed_samples, 2);
    assert_eq!(state.host_counters.consecutive_failures, 2);
    assert_eq!(state.notices.len(), 1, "one notice per failure streak");
    assert_eq!(state.notices[0].severity, Severity::Warn);

    // Silence (no success, no error) is flagged stale exactly once.
    update(
        &mut state,
        AppEvent::HostSample(Arc::new(HostSample {
            at_ms: 1_000,
            cpu_pct: Some(43.0),
            ..HostSample::default()
        })),
    );
    let notices_before = state.notices.len();
    update(&mut state, AppEvent::Tick(1_000));
    update(&mut state, AppEvent::Tick(5_000));
    update(&mut state, AppEvent::Tick(6_000));
    let stale: Vec<_> = state
        .notices
        .iter()
        .filter(|n| n.text.contains("stale"))
        .collect();
    assert_eq!(
        stale.len(),
        1,
        "stale notice raised once: {:?}",
        state.notices
    );
    assert!(state.notices.len() >= notices_before);
}

#[test]
fn dropped_samples_are_counted_from_the_sample_folding() {
    let mut state = AppState::new(settings());
    update(&mut state, AppEvent::Tick(0));
    update(
        &mut state,
        AppEvent::HostSample(Arc::new(HostSample {
            at_ms: 0,
            cpu_pct: Some(1.0),
            dropped_since_last: 3,
            ..HostSample::default()
        })),
    );
    assert_eq!(state.host_counters.dropped_samples, 3);
}

#[test]
fn platform_strings_are_sanitized_before_render() {
    let mut state = AppState::new(settings());
    update(&mut state, AppEvent::Tick(0));
    let hostile = HostSample {
        at_ms: 0,
        mounts: vec![MountUsage {
            name: Arc::from("\u{1b}[2Jevil"),
            mount_point: Arc::from("/\u{1b}]0;x\u{7}"),
            used: 1,
            total: 2,
            available: 1,
            used_pct: 50.0,
        }],
        networks: vec![NetworkSample {
            name: Arc::from("eth\u{1b}[31m0"),
            rx_bytes: 0,
            tx_bytes: 0,
            rx_packets: 0,
            tx_packets: 0,
            rx_bps: None,
            tx_bps: None,
        }],
        os: Some(Arc::from("Bad\u{202e}OS")),
        kernel: None,
        ..HostSample::default()
    };
    update(&mut state, AppEvent::HostSample(Arc::new(hostile)));
    let frame = render(&state, 160, 50);
    assert!(!frame.contains('\u{1b}'), "no escape reaches the terminal");
    assert!(!frame.contains('\u{7}'));
    assert!(!state.host.mounts[0].name.contains('\u{1b}'));
    assert!(!state.host.networks[0].name.contains('\u{1b}'));
}

#[test]
fn history_never_grows_past_capacity_through_the_reducer() {
    use dockpulse::metrics::history::HostHistory;
    // Phase 04 made history capacity configurable (default 60); pin this
    // test's ring to the historical 120 via settings.
    let mut settings = settings();
    settings.history_samples = HostHistory::CAPACITY;
    let mut state = AppState::new(settings);
    update(&mut state, AppEvent::Tick(0));
    for i in 0..(HostHistory::CAPACITY as u64 * 4) {
        update(
            &mut state,
            AppEvent::HostSample(Arc::new(HostSample {
                at_ms: i * 1_000,
                cpu_pct: Some(10.0),
                ..HostSample::default()
            })),
        );
    }
    assert_eq!(state.history.cpu.len(), HostHistory::CAPACITY);
    assert_eq!(state.history.cpu.capacity(), HostHistory::CAPACITY);
    assert_eq!(state.history.swap.capacity(), HostHistory::CAPACITY);
}

#[test]
fn missing_disk_statistics_and_interfaces_stay_empty_not_zero() {
    // Mock: disk exposes a mount but no I/O totals; no interfaces at all.
    let raw = RawHost {
        at_ms: 0,
        mem_used: Some(1),
        mem_total: Some(2),
        disk_read_total: None,
        disk_write_total: None,
        disks: vec![RawDisk {
            name: "nvme0n1p1".into(),
            mount_point: "/data".into(),
            file_system: "xfs".into(),
            total: 200,
            available: 100,
            ..RawDisk::default()
        }],
        ..RawHost::default()
    };
    let mut deriver = HostDeriver::new(Duration::from_secs(1));
    let first = deriver.derive(&raw, 0);
    let mut raw2 = raw.clone();
    raw2.at_ms = 1_000;
    let second = deriver.derive(&raw2, 1_000);
    for sample in [&first, &second] {
        assert_eq!(sample.disk_read_bps, None);
        assert_eq!(sample.disk_write_bps, None);
        assert_eq!(sample.net_rx_bps, None);
        assert_eq!(sample.mounts[0].used_pct, 50.0);
    }
}
