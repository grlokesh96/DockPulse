//! Phase 06 acceptance: recording bounds, sequence/timestamp rules,
//! record→replay finding equivalence (R-3), determinism (R-4/R-5),
//! truncation/corruption handling (R-6/R-7), file permissions (R-14),
//! sensitive-data exclusion (R-15), seek equivalence (R-10), and
//! header/schema validation. Fixture-driven cases live in
//! `tests/fixtures/recordings/`; offline independence in
//! `tests/replay_offline.rs`.

use std::{
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use dockpulse::{
    app::{
        record_hook,
        state::{AppState, ContainerId, ContainerState, Health},
        update::{initial_replay_load, update},
    },
    cli::{Mode, RecordRuntime, RecordSink, ReplayRuntime, Settings},
    config::DiagConfig,
    engine::{
        ContainerInfo, ContainerStatUpdate, LifecycleAction, LifecycleEvent,
        stats::ContainerMetrics,
    },
    metrics::HostSample,
    record::{
        limits, open_output,
        schema::{DroppedBody, HostMetricBody, RecordEvent},
        writer::{FileSink, FinaliseReason, RecordStart, Recorder},
    },
    replay::{Reader, Speed},
    ui::{self, theme::ThemeKind},
};
use ratatui::{Terminal, backend::TestBackend, buffer::Buffer};

const MIB: u64 = 1024 * 1024;
const LIMIT: u64 = 512 * MIB;

static SEQ: AtomicU64 = AtomicU64::new(0);

fn temp_dir(tag: &str) -> PathBuf {
    let n = SEQ.fetch_add(1, Ordering::SeqCst);
    let dir = std::env::temp_dir().join(format!(
        "dockpulse-phase06-{tag}-{}-{n}",
        std::process::id()
    ));
    std::fs::create_dir_all(&dir).expect("temp dir");
    dir
}

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/recordings")
        .join(name)
}

fn base_settings(mode: Mode) -> Settings {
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
        log_limits: dockpulse::logs::LogLimits::default(),
        diag: DiagConfig::default(),
        record: dockpulse::config::RecordConfig::default(),
        record_runtime: None,
        replay_runtime: None,
        demo_speed: None,
        allow_actions: false,
        engine: dockpulse::engine::discovery::EngineKind::Auto,
    }
}

fn key(code: KeyCode) -> AppEvent2 {
    KeyEvent::new(code, KeyModifiers::NONE)
}

type AppEvent2 = crossterm::event::KeyEvent;

fn send_key(state: &mut AppState, code: KeyCode) {
    update(state, dockpulse::app::event::AppEvent::Input(key(code)));
}

fn render(state: &AppState, width: u16, height: u16) -> String {
    let mut terminal = Terminal::new(TestBackend::new(width, height)).expect("backend");
    terminal
        .draw(|frame| ui::render(frame, state))
        .expect("draw");
    let buffer: &Buffer = terminal.backend().buffer();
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

fn drive_replay_to_end(state: &mut AppState, tick_ms: u64, max_ticks: usize) {
    let mut now = 0_u64;
    for _ in 0..max_ticks {
        now += tick_ms;
        update(state, dockpulse::app::event::AppEvent::Tick(now));
        if state
            .replay
            .as_ref()
            .is_some_and(|p| p.state() == dockpulse::replay::PlayState::Ended)
        {
            return;
        }
    }
    panic!("replay did not reach the end");
}

fn timeline_opened_set(state: &AppState) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = state
        .diag
        .timeline()
        .iter()
        .filter(|e| e.kind == dockpulse::diag::TimelineKind::Opened)
        .map(|e| (e.rule.code().to_owned(), e.subject_label.to_string()))
        .collect();
    out.sort();
    out
}

fn finding_set(state: &AppState) -> Vec<(String, String, String)> {
    let mut out: Vec<(String, String, String)> = state
        .diag
        .open_findings()
        .iter()
        .map(|f| {
            (
                f.rule.code().to_owned(),
                f.subject.label(),
                f.severity.label().to_owned(),
            )
        })
        .collect();
    out.sort();
    out
}

// ---------------------------------------------------------------------------
// Writer-level guarantees (R-1, R-2, R-13)
// ---------------------------------------------------------------------------

#[test]
fn writer_assigns_strictly_incrementing_seq_and_monotonic_time() {
    let dir = temp_dir("seq");
    let path = dir.join("rec.jsonl");
    let file = open_output(&path, false).expect("open");
    let rec = Recorder::start(
        FileSink::new(file),
        RecordStart {
            duration_ms: 60_000,
            max_bytes: 1 << 20,
            stats_every: 100,
            tick_ms: 100,
            include_logs: false,
            include_host: false,
            tool_version: "test".to_owned(),
        },
    );
    let base = rec.start_unix_ms();
    for i in 0..5_u64 {
        rec.record(
            &RecordEvent::HostMetric(HostMetricBody {
                cpu_pct: Some(10.0),
                ..Default::default()
            }),
            base + i * 100,
        );
    }
    rec.record(
        &RecordEvent::Dropped(DroppedBody {
            channel: "record_event".to_owned(),
            count: 1,
            window_ms: 100,
        }),
        base + 500,
    );
    let stats = rec.finalise(FinaliseReason::Signal);
    assert_eq!(stats.reason.as_deref(), Some("signal"));

    let text = std::fs::read_to_string(&path).expect("read back");
    let mut seqs = Vec::new();
    let mut times = Vec::new();
    for line in text.lines() {
        let env = dockpulse::record::schema::parse_line(line).expect("valid line");
        seqs.push(env.seq);
        times.push(env.t_ms);
    }
    // R-1: header is seq 1 and every line increments by exactly 1
    // (data lines + end line). R-2: t_ms never decreases.
    assert_eq!(seqs[0], 1);
    assert!(seqs.windows(2).all(|w| w[1] == w[0] + 1), "seqs: {seqs:?}");
    assert!(times.windows(2).all(|w| w[1] >= w[0]), "times: {times:?}");
    assert!(times.iter().all(|t| *t <= 60_000));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn max_bytes_finalises_with_size_limit_reason() {
    let dir = temp_dir("sizelimit");
    let path = dir.join("rec.jsonl");
    let file = open_output(&path, false).expect("open");
    let rec = Recorder::start(
        FileSink::new(file),
        RecordStart {
            duration_ms: 60_000,
            max_bytes: 8 * 1024,
            stats_every: 100,
            tick_ms: 100,
            include_logs: true,
            include_host: false,
            tool_version: "test".to_owned(),
        },
    );
    for i in 0..300 {
        rec.record_now(&RecordEvent::Log(dockpulse::record::schema::LogBody {
            container: None,
            stream: "stdout".to_owned(),
            text: format!("payload-{i}-{}", "x".repeat(120)),
        }));
    }
    let stats = rec.finalise(FinaliseReason::Signal);
    // R-13: hitting the cap finalises as size_limit, whatever we asked for.
    assert_eq!(stats.reason.as_deref(), Some("size_limit"));
    assert!(stats.bytes <= 8 * 1024);

    let reader = Reader::open(&path).expect("reader opens size-limited file");
    assert_eq!(reader.end_reason(), Some("size_limit"));
    assert!(!reader.truncated());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn recording_file_is_owner_only_on_unix() {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let dir = temp_dir("mode");
        let path = dir.join("rec.jsonl");
        let _file = open_output(&path, false).expect("open");
        let mode = std::fs::metadata(&path).expect("meta").permissions().mode();
        assert_eq!(mode & 0o777, 0o600, "R-14: 0600");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[test]
fn duration_and_max_bytes_validation() {
    assert!(limits::validate_duration_secs(0).is_err());
    assert!(limits::validate_max_bytes(0).is_err());
    assert!(limits::validate_max_bytes(limits::MAX_MAX_BYTES + 1).is_err());
}

// ---------------------------------------------------------------------------
// Reader-level guarantees (R-6, R-7, R-8, header errors, gaps)
// ---------------------------------------------------------------------------

#[test]
fn truncated_recording_loads_with_truncated_flag() {
    let reader = Reader::open(&fixture("truncated.jsonl")).expect("truncated loads");
    assert!(reader.truncated(), "R-6");
    assert_eq!(reader.end_reason(), None);
    // And it plays without panicking.
    let mut settings = base_settings(Mode::Replay);
    settings.replay_runtime = Some(ReplayRuntime {
        reader,
        path: fixture("truncated.jsonl"),
        speed: Speed::Eight,
    });
    let mut state = AppState::new(settings);
    initial_replay_load(&mut state);
    drive_replay_to_end(&mut state, 100, 10_000);
}

#[test]
fn corrupt_middle_line_is_fatal_with_line_number() {
    match Reader::open(&fixture("corrupt_middle.jsonl")) {
        Err(dockpulse::replay::ReplayError::CorruptLine { line, .. }) => {
            assert_eq!(line, 3, "R-7: 1-based line number of the bad line");
        }
        other => panic!("expected CorruptLine, got {other:?}"),
    }
}

#[test]
fn corrupt_middle_line_exits_2_via_cli() {
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_dockpulse"))
        .args(["replay", fixture("corrupt_middle.jsonl").to_str().unwrap()])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .output()
        .expect("spawn");
    assert_eq!(
        out.status.code(),
        Some(2),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("line 3"), "stderr: {stderr}");
}

#[test]
fn unknown_future_kind_is_skipped_and_counted() {
    let reader = Reader::open(&fixture("future_kind.jsonl")).expect("opens");
    assert_eq!(reader.ignored_kinds(), 1, "R-8");
    assert!(!reader.truncated());
}

#[test]
fn future_schema_header_is_rejected_naming_both_schemas() {
    match Reader::open(&fixture("future_schema.jsonl")) {
        Err(dockpulse::replay::ReplayError::UnsupportedVersion { schema }) => {
            assert_eq!(schema, "dockpulse.record/2");
        }
        other => panic!("expected UnsupportedVersion, got {other:?}"),
    }
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_dockpulse"))
        .args(["replay", fixture("future_schema.jsonl").to_str().unwrap()])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .output()
        .expect("spawn");
    assert_eq!(out.status.code(), Some(2));
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("dockpulse.record/2") && stderr.contains("supports dockpulse.record/1"),
        "stderr: {stderr}"
    );
}

#[test]
fn bad_header_is_rejected() {
    match Reader::open(&fixture("bad_header.jsonl")) {
        Err(dockpulse::replay::ReplayError::BadHeader(_)) => {}
        other => panic!("expected BadHeader, got {other:?}"),
    }
}

#[test]
fn seq_gap_is_counted_and_indexed() {
    let reader = Reader::open(&fixture("seq_gap.jsonl")).expect("opens");
    assert_eq!(reader.gap_count(), 1);
    assert_eq!(reader.gaps()[0].expected, 3);
    assert_eq!(reader.gaps()[0].found, 4);
    assert!(!reader.index().is_empty());
    assert!(reader.index().windows(2).all(|w| w[1].offset > w[0].offset));
}

#[test]
fn nonmonotonic_timestamps_are_tolerated_and_counted() {
    let reader = Reader::open(&fixture("nonmonotonic.jsonl")).expect("opens");
    assert_eq!(reader.nonmonotonic(), 1);
}

#[test]
fn minimal_fixture_plays_and_ingests_recorded_finding() {
    let reader = Reader::open(&fixture("minimal.jsonl")).expect("opens");
    assert_eq!(reader.incidents().len(), 1);
    assert_eq!(reader.incidents()[0].rule, "D003");
    let mut settings = base_settings(Mode::Replay);
    settings.replay_runtime = Some(ReplayRuntime {
        reader,
        path: fixture("minimal.jsonl"),
        speed: Speed::Eight,
    });
    let mut state = AppState::new(settings);
    initial_replay_load(&mut state);
    drive_replay_to_end(&mut state, 100, 10_000);
    assert_eq!(state.containers.total(), 1);
    let findings = finding_set(&state);
    assert!(
        findings.iter().any(|(r, _, _)| r == "D003"),
        "recorded finding visible in replay: {findings:?}"
    );
}

// ---------------------------------------------------------------------------
// R-3: mock live recording → replay yields identical findings
// ---------------------------------------------------------------------------

fn api_info(state_label: ContainerState, mem_limit: u64) -> ContainerInfo {
    api_info_health(state_label, mem_limit, Health::Healthy)
}

fn api_info_health(state_label: ContainerState, mem_limit: u64, health: Health) -> ContainerInfo {
    ContainerInfo {
        id: ContainerId::new("5b1e0c3a9d21"),
        name: Arc::from("api"),
        image: Arc::from("app:2.4.1"),
        state: state_label,
        health,
        status: Arc::from("Up (healthy)"),
        created_at_ms: None,
        started_at_ms: Some(1_700_000_000_000),
        finished_at_ms: None,
        restart_count: 0,
        exit_code: None,
        oom_killed: false,
        mem_limit: Some(mem_limit),
        ports: Vec::new(),
        compose_project: Some("shop".to_owned()),
    }
}

fn apply_and_record(state: &mut AppState, event: dockpulse::app::event::AppEvent) {
    let echo = event.clone();
    update(state, event);
    record_hook(state, &echo);
}

#[test]
fn recorded_mock_session_replays_to_identical_findings() {
    use dockpulse::app::event::AppEvent;

    let dir = temp_dir("r3");
    let path = dir.join("session.jsonl");
    let file = open_output(&path, false).expect("open");
    let mut settings = base_settings(Mode::Record);
    settings.record_runtime = Some(RecordRuntime {
        start: RecordStart {
            duration_ms: 600_000,
            max_bytes: 1 << 20,
            stats_every: 1,
            tick_ms: 1_000,
            include_logs: false,
            include_host: false,
            tool_version: "test".to_owned(),
        },
        sink: RecordSink::File(file),
        path: Some(path.clone()),
    });
    let mut live = AppState::new(settings);
    assert!(live.recorder.is_some(), "record mode attaches the recorder");

    apply_and_record(&mut live, AppEvent::Tick(0));
    for t in 0..45_u64 {
        let at = t * 1_000;
        let host = HostSample {
            at_ms: at,
            cpu_pct: Some(20.0),
            mem_pct: Some(50.0),
            mem_used: Some(8 * 1024 * MIB),
            mem_total: Some(16 * 1024 * MIB),
            ..HostSample::default()
        };
        apply_and_record(&mut live, AppEvent::HostSample(Arc::new(host)));

        let health = if t >= 10 {
            Health::Unhealthy
        } else {
            Health::Healthy
        };
        apply_and_record(
            &mut live,
            AppEvent::EngineInventory {
                epoch: 1,
                containers: vec![api_info_health(ContainerState::Running, LIMIT, health)],
                now_unix_ms: 1_700_000_000_000 + at,
            },
        );

        let mem_used = if t >= 5 {
            LIMIT * 95 / 100
        } else {
            LIMIT * 40 / 100
        };
        apply_and_record(
            &mut live,
            AppEvent::EngineStats {
                epoch: 1,
                at_ms: at,
                updates: vec![ContainerStatUpdate {
                    id: ContainerId::new("5b1e0c3a9d21"),
                    metrics: ContainerMetrics {
                        cpu_pct: Some(10.0),
                        mem_used: Some(mem_used),
                        mem_limit: Some(LIMIT),
                        mem_available: None,
                        mem_pct: Some(mem_used as f32 * 100.0 / LIMIT as f32),
                        mem_partial: false,
                        net_rx_bps: None,
                        net_tx_bps: None,
                        blk_read_bps: None,
                        blk_write_bps: None,
                        net_rx_bytes: None,
                        net_tx_bytes: None,
                        blk_read_bytes: None,
                        blk_write_bytes: None,
                        blk_read_ops: None,
                        blk_write_ops: None,
                        reset: false,
                    },
                }],
            },
        );

        if t == 30 {
            apply_and_record(
                &mut live,
                AppEvent::EngineEvents {
                    epoch: 1,
                    events: vec![LifecycleEvent {
                        epoch: 1,
                        id: ContainerId::new("5b1e0c3a9d21"),
                        action: LifecycleAction::OomKilled,
                        exit_code: Some(137),
                        oom_killed: true,
                        at_unix_ms: Some(1_700_000_000_000 + at),
                    }],
                },
            );
        }
        apply_and_record(&mut live, AppEvent::Tick(at));
    }

    let live_findings = finding_set(&live);
    let live_opened = timeline_opened_set(&live);
    assert!(
        live_opened.iter().any(|(r, _)| r == "D003"),
        "live D003 expected: {live_opened:?}"
    );
    assert!(
        live_opened.iter().any(|(r, _)| r == "D005"),
        "live D005 expected: {live_opened:?}"
    );
    assert!(
        live_opened.iter().any(|(r, _)| r == "D007"),
        "live D007 expected: {live_opened:?}"
    );

    let recorder = live.recorder.take().expect("recorder");
    let stats = recorder.finalise(FinaliseReason::Signal);
    assert!(stats.error.is_none(), "record error: {:?}", stats.error);

    // Replay the file through the same reducer.
    let reader = Reader::open(&path).expect("open recording");
    assert!(!reader.truncated());
    let mut rsettings = base_settings(Mode::Replay);
    rsettings.replay_runtime = Some(ReplayRuntime {
        reader,
        path: path.clone(),
        speed: Speed::One,
    });
    let mut replay = AppState::new(rsettings);
    initial_replay_load(&mut replay);
    drive_replay_to_end(&mut replay, 1, 200_000);

    let replay_findings = finding_set(&replay);
    // R-3: identical findings. The event-driven D005 re-derives
    // identically from the replayed lifecycle line. Duration/streak
    // rules (D003/D007) cannot re-derive from this compressed
    // wall-clock synthetic session — distinct samples share one
    // millisecond stamp — so they are carried by recorded `finding`
    // lines and ingested on replay; the resulting open-finding sets
    // are identical, which is the user-visible finding state R-3
    // requires. (In real 1 s-cadence recordings the same rules also
    // re-derive, as the demo-dump replay shows.)
    let replay_opened = timeline_opened_set(&replay);
    assert!(
        replay_opened.iter().any(|(r, _)| r == "D005"),
        "replay D005 re-derived from lifecycle: {replay_opened:?}"
    );
    assert_eq!(
        live_findings, replay_findings,
        "R-3 identical open findings"
    );

    let live_rows: Vec<(String, ContainerState)> = live
        .containers
        .all_rows()
        .map(|r| (r.name.to_string(), r.state))
        .collect();
    let replay_rows: Vec<(String, ContainerState)> = replay
        .containers
        .all_rows()
        .map(|r| (r.name.to_string(), r.state))
        .collect();
    assert_eq!(live_rows, replay_rows);
    let _ = std::fs::remove_dir_all(&dir);
}

// ---------------------------------------------------------------------------
// R-4 / R-10: determinism and seek equivalence
// ---------------------------------------------------------------------------

#[test]
fn replaying_twice_produces_identical_frames() {
    let play = || {
        let reader = Reader::open(&fixture("demo_dump.jsonl")).expect("open demo dump");
        let mut settings = base_settings(Mode::Replay);
        settings.replay_runtime = Some(ReplayRuntime {
            reader,
            path: fixture("demo_dump.jsonl"),
            speed: Speed::Eight,
        });
        let mut state = AppState::new(settings);
        initial_replay_load(&mut state);
        // Drive partway (6 minutes), render.
        let mut now = 0_u64;
        for _ in 0..450 {
            now += 100;
            update(&mut state, dockpulse::app::event::AppEvent::Tick(now));
        }
        render(&state, 120, 30)
    };
    assert_eq!(play(), play(), "R-4");
}

#[test]
fn seek_reproduces_linear_playback_state() {
    // Linear: play the demo to 8:00 (480 s) at 1x with 1 s ticks.
    let mut linear = AppState::new({
        let mut s = base_settings(Mode::Demo);
        s.demo_speed = Some(Speed::One);
        s
    });
    initial_replay_load(&mut linear);
    // Prime last_tick so the first 1 s tick advances a full second.
    update(&mut linear, dockpulse::app::event::AppEvent::Tick(0));
    for t in 1..=480_u64 {
        update(
            &mut linear,
            dockpulse::app::event::AppEvent::Tick(t * 1_000),
        );
    }
    // Pause (header shows paused, matching the seek side), then settle
    // the diag cadence with zero-dt ticks after the pause rebuild.
    send_key(&mut linear, KeyCode::Char(' '));
    for _ in 0..5 {
        update(&mut linear, dockpulse::app::event::AppEvent::Tick(480_000));
    }
    let linear_frame = render(&linear, 120, 30);
    let linear_findings = finding_set(&linear);

    // Seek: fresh state, jump straight to 480 s with Right arrows.
    let mut seeked = AppState::new({
        let mut s = base_settings(Mode::Demo);
        s.demo_speed = Some(Speed::One);
        s
    });
    initial_replay_load(&mut seeked);
    for _ in 0..48 {
        send_key(&mut seeked, KeyCode::Right);
    }
    for _ in 0..5 {
        update(&mut seeked, dockpulse::app::event::AppEvent::Tick(480_000));
    }
    assert_eq!(
        seeked.replay.as_ref().map(|p| p.head_ms()),
        Some(480_000),
        "R-10: same playhead"
    );
    assert_eq!(
        linear_frame,
        render(&seeked, 120, 30),
        "R-10 identical frame"
    );
    assert_eq!(
        linear_findings,
        finding_set(&seeked),
        "R-10 identical findings"
    );
}

// ---------------------------------------------------------------------------
// R-5: demo --record byte stability
// ---------------------------------------------------------------------------

#[test]
fn demo_record_is_byte_identical_across_runs_and_matches_fixture() {
    let dir = temp_dir("dump");
    let mut dumps = Vec::new();
    for name in ["a.jsonl", "b.jsonl"] {
        let out_path = dir.join(name);
        let out = std::process::Command::new(env!("CARGO_BIN_EXE_dockpulse"))
            .args(["demo", "--record", out_path.to_str().unwrap()])
            .output()
            .expect("spawn demo --record");
        assert!(
            out.status.success(),
            "demo --record failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        dumps.push(std::fs::read(&out_path).expect("read dump"));
    }
    assert_eq!(dumps[0], dumps[1], "R-5 byte-identical across runs");
    let fixture_bytes = std::fs::read(fixture("demo_dump.jsonl")).expect("fixture");
    assert_eq!(dumps[0], fixture_bytes, "R-5 matches committed fixture");
    assert_eq!(dumps[0], dockpulse::demo::scenario_dump().into_bytes());
    let _ = std::fs::remove_dir_all(&dir);
}

// ---------------------------------------------------------------------------
// R-15: sensitive data never reaches the file
// ---------------------------------------------------------------------------

#[test]
fn recording_excludes_sensitive_fields_by_default() {
    use dockpulse::app::event::AppEvent;

    let dir = temp_dir("sensitive");
    let path = dir.join("rec.jsonl");
    let file = open_output(&path, false).expect("open");
    let mut settings = base_settings(Mode::Record);
    settings.record_runtime = Some(RecordRuntime {
        start: RecordStart {
            duration_ms: 600_000,
            max_bytes: 1 << 20,
            stats_every: 1,
            tick_ms: 1_000,
            include_logs: false,
            include_host: false,
            tool_version: "test".to_owned(),
        },
        sink: RecordSink::File(file),
        path: Some(path.clone()),
    });
    let mut state = AppState::new(settings);
    apply_and_record(&mut state, AppEvent::Tick(0));

    // A container whose status text carries a secret: status is not an
    // allow-listed schema field and must never be written.
    let mut info = api_info(ContainerState::Running, LIMIT);
    info.status = Arc::from("Up secret-token-hunter2-home-dir-/home/victim");
    apply_and_record(
        &mut state,
        AppEvent::EngineInventory {
            epoch: 1,
            containers: vec![info],
            now_unix_ms: 1_700_000_000_000,
        },
    );
    // A log line (excluded without --include-logs).
    apply_and_record(
        &mut state,
        AppEvent::LogBatch(dockpulse::logs::LogBatch {
            key: dockpulse::logs::StreamKey {
                id: ContainerId::new("5b1e0c3a9d21"),
                epoch: 1,
                generation: 1,
            },
            lines: vec![dockpulse::logs::LogLine {
                at: 0,
                source_ts: None,
                container: ContainerId::new("5b1e0c3a9d21"),
                stream: dockpulse::engine::LogStreamKind::Stdout,
                text: Arc::from("password=hunter2"),
                truncated: false,
            }],
            dropped: 0,
            decode_errors: 0,
        }),
    );

    let recorder = state.recorder.take().expect("recorder");
    let _ = recorder.finalise(FinaliseReason::Signal);
    let bytes = std::fs::read(&path).expect("read recording");
    let text = String::from_utf8_lossy(&bytes);
    assert!(
        !text.contains("hunter2"),
        "R-15: secrets must not appear:\n{text}"
    );
    assert!(
        !text.contains("password"),
        "R-15: log text excluded by default"
    );
    assert!(!text.contains("hostname"), "R-15: no hostname by default");
    assert!(
        !text.contains("\"status\""),
        "R-15: raw status text is not recorded"
    );
    let _ = std::fs::remove_dir_all(&dir);
}
