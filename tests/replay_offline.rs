//! Phase 06 offline independence (R-9): replay must work with a
//! scrubbed environment — no Docker/Podman daemon, no engine socket,
//! no network, no host collectors, no log streams. Replay is a pure
//! function of the recording file plus the shared reducer.

use std::path::{Path, PathBuf};

use dockpulse::{
    app::{
        event::AppEvent,
        state::AppState,
        update::{initial_replay_load, update},
    },
    cli::{Mode, ReplayRuntime, Settings},
    config::DiagConfig,
    replay::{Reader, Speed},
    ui::theme::ThemeKind,
};

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/recordings")
        .join(name)
}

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

fn drive_to_end(state: &mut AppState) {
    initial_replay_load(state);
    let mut now = 0_u64;
    for _ in 0..20_000 {
        now += 100;
        update(state, AppEvent::Tick(now));
        if state
            .replay
            .as_ref()
            .is_some_and(|p| p.state() == dockpulse::replay::PlayState::Ended)
        {
            return;
        }
    }
    panic!("playback did not end");
}

fn opened_timeline(state: &AppState) -> Vec<(String, u64)> {
    let mut out: Vec<(String, u64)> = state
        .diag
        .timeline()
        .iter()
        .filter(|e| e.kind == dockpulse::diag::TimelineKind::Opened)
        .map(|e| (e.rule.code().to_owned(), e.at_ms))
        .collect();
    out.sort();
    out
}

/// The demo dump file, played through the file reader, must derive the
/// same findings timeline as the identical in-memory demo — the file
/// is the only input (no daemon, socket, or collector exists here).
#[test]
fn demo_dump_file_replays_to_same_findings_as_in_memory_demo() {
    let mut memory = {
        let mut s = settings(Mode::Demo);
        s.demo_speed = Some(Speed::Eight);
        AppState::new(s)
    };
    drive_to_end(&mut memory);

    let reader = Reader::open(&fixture("demo_dump.jsonl")).expect("open dump");
    let mut file = {
        let mut s = settings(Mode::Replay);
        s.replay_runtime = Some(ReplayRuntime {
            reader,
            path: fixture("demo_dump.jsonl"),
            speed: Speed::Eight,
        });
        AppState::new(s)
    };
    drive_to_end(&mut file);

    assert_eq!(opened_timeline(&memory), opened_timeline(&file));
    assert!(
        opened_timeline(&file).iter().any(|(r, _)| r == "D004"),
        "leak finding derived from file replay: {:?}",
        opened_timeline(&file)
    );
    // No engine was ever constructed for replay: health stays Disabled.
    assert_eq!(
        file.engine_health.state,
        dockpulse::engine::ConnectionState::Disabled
    );
    assert_eq!(file.containers.total(), 3);
}

/// `demo --record` needs no environment at all: scrubbed env, no
/// DOCKER_HOST, no HOME — still exits 0 and writes the dump.
#[test]
fn demo_record_works_with_scrubbed_environment() {
    let dir = std::env::temp_dir().join(format!(
        "dockpulse-offline-{}",
        std::process::id()
    ));
    std::fs::create_dir_all(&dir).expect("temp dir");
    let out_path = dir.join("dump.jsonl");
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_dockpulse"))
        .args(["demo", "--record", out_path.to_str().unwrap()])
        .env_clear()
        .output()
        .expect("spawn");
    assert!(
        out.status.success(),
        "scrubbed-env demo --record failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(out_path.exists());
    let _ = std::fs::remove_dir_all(&dir);
}

/// `replay` with a scrubbed environment gets past file validation
/// (the only failure reachable without a TTY is the TTY guard itself);
/// no socket/daemon error may appear.
#[test]
fn replay_opens_file_offline_before_tty_guard() {
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_dockpulse"))
        .args(["replay", fixture("minimal.jsonl").to_str().unwrap()])
        .env_clear()
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .output()
        .expect("spawn");
    assert_eq!(out.status.code(), Some(2));
    let stderr = String::from_utf8_lossy(&out.stderr).to_lowercase();
    assert!(stderr.contains("interactive terminal"), "stderr: {stderr}");
    for forbidden in ["socket", "docker", "podman", "connect"] {
        assert!(
            !stderr.contains(forbidden),
            "offline replay must not mention {forbidden}: {stderr}"
        );
    }
}
