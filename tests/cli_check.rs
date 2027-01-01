//! Phase 07 `check` contract: exit codes 0/1/2 (never conflating
//! execution errors with policy), stdout purity, headless operation
//! (stdin null, no TTY), `--from` recorded evaluation, and live-window
//! evaluation over `MockEngine` through the production collector.

use std::{
    future::Future,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::Arc,
    time::{Duration, Instant},
};

use dockpulse::{
    app::state::{ContainerId, ContainerState, Health},
    check::{CheckOptions, CheckSource, policy_outcome},
    cli::{CheckFormat, FailOn, Mode, Settings},
    config::DiagConfig,
    engine::{
        ContainerInfo, ContainerStatsRaw, Engine, EngineError, EngineFuture, EngineInfo,
        LifecycleEvent, mock::MockEngine,
    },
    error::exit_status,
    ui::theme::ThemeKind,
};

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/recordings")
        .join(name)
}

fn run_check(args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_dockpulse"))
        .arg("check")
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .expect("spawn dockpulse check")
}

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
        diag: DiagConfig::default(),
        record: dockpulse::config::RecordConfig::default(),
        record_runtime: None,
        replay_runtime: None,
        demo_speed: None,
        allow_actions: false,
        engine: dockpulse::engine::discovery::EngineKind::Auto,
    }
}

const LIMIT: u64 = 512 * 1024 * 1024;

fn container(id: &str, health: Health) -> ContainerInfo {
    ContainerInfo {
        id: ContainerId::new(id),
        name: Arc::from("api"),
        image: Arc::from("app:2.4.1"),
        state: ContainerState::Running,
        health,
        status: Arc::from("Up"),
        created_at_ms: None,
        started_at_ms: Some(1_700_000_000_000),
        finished_at_ms: None,
        restart_count: 0,
        exit_code: None,
        oom_killed: false,
        mem_limit: Some(LIMIT),
        ports: Vec::new(),
        compose_project: Some("shop".to_owned()),
    }
}

fn raw_stats(id: &str, mem_used: u64) -> ContainerStatsRaw {
    ContainerStatsRaw {
        id: ContainerId::new(id),
        read_at_unix_ms: 0,
        cpu_total_ns: None,
        system_ns: None,
        online_cpus: None,
        mem_usage: Some(mem_used),
        mem_cache: None,
        mem_limit_raw: Some(LIMIT),
        mem_partial: true,
        networks: Vec::new(),
        blk_read_bytes: None,
        blk_write_bytes: None,
        blk_read_ops: None,
        blk_write_ops: None,
    }
}

fn block_on<F: Future>(future: F) -> F::Output {
    tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .expect("runtime")
        .block_on(future)
}

fn live_opts() -> CheckOptions {
    CheckOptions {
        fail_on: FailOn::Critical,
        format: CheckFormat::Text,
        window: Duration::from_secs(30),
        samples: None,
        from: None,
    }
}

// ---------------------------------------------------------------------
// Binary-level exit-code matrix (recorded mode: no engine involved)
// ---------------------------------------------------------------------

#[test]
fn check_fail_on_validation_rejects_unknown_value() {
    let out = run_check(&["--fail-on", "bogus"]);
    assert_eq!(out.status.code(), Some(2));
    assert!(out.stdout.is_empty());
}

#[test]
fn check_window_and_samples_validation() {
    for args in [
        vec!["--window", "0s"],
        vec!["--window", "xyz"],
        vec!["--window", ""],
        vec!["--samples", "0"],
    ] {
        let out = run_check(&args);
        assert_eq!(out.status.code(), Some(2), "args={args:?}");
        assert!(out.stdout.is_empty(), "args={args:?}");
    }
}

#[test]
fn check_from_demo_critical_violates_exit_1() {
    let out = run_check(&[
        "--from",
        fixture("demo_dump.jsonl").to_str().unwrap(),
        "--fail-on",
        "critical",
        "--format",
        "json",
    ]);
    assert_eq!(
        out.status.code(),
        Some(1),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(!out.stdout.contains(&0x1b), "ANSI leaked into check JSON");
    let parsed: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(parsed["schema"], "dockpulse.check/1");
    assert_eq!(parsed["outcome"], "violated");
    assert_eq!(parsed["evidence_sufficient"], true);
    let findings = parsed["findings"].as_array().unwrap();
    assert!(
        findings
            .iter()
            .any(|f| f["rule"] == "D005" && f["severity"] == "crit"),
        "findings: {findings:?}"
    );
}

#[test]
fn check_from_demo_unhealthy_policy_passes_exit_0() {
    // The demo ends healthy, so the health policy passes even though
    // critical findings occurred mid-recording.
    let out = run_check(&[
        "--from",
        fixture("demo_dump.jsonl").to_str().unwrap(),
        "--fail-on",
        "unhealthy",
        "--format",
        "json",
    ]);
    assert_eq!(
        out.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let parsed: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(parsed["outcome"], "passed");
}

#[test]
fn check_from_minimal_warn_only() {
    // Minimal fixture: one recorded warn finding, sufficient evidence.
    let crit = run_check(&[
        "--from",
        fixture("minimal.jsonl").to_str().unwrap(),
        "--fail-on",
        "critical",
    ]);
    assert_eq!(
        crit.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&crit.stderr)
    );
    let text = String::from_utf8_lossy(&crit.stdout);
    assert!(text.contains("PASSED"), "text: {text}");

    let any = run_check(&[
        "--from",
        fixture("minimal.jsonl").to_str().unwrap(),
        "--fail-on",
        "any",
    ]);
    assert_eq!(any.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&any.stdout).contains("VIOLATED"));
}

#[test]
fn check_from_truncated_is_insufficient_evidence_exit_2() {
    // Truncated fixture: a container is inventoried but no stats sample
    // ever arrives — missing evidence is exit 2 with a JSON document.
    let out = run_check(&[
        "--from",
        fixture("truncated.jsonl").to_str().unwrap(),
        "--format",
        "json",
    ]);
    assert_eq!(out.status.code(), Some(2));
    let parsed: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(parsed["outcome"], "insufficient_evidence");
    assert_eq!(parsed["evidence_sufficient"], false);
    assert_eq!(parsed["source"]["completeness"], "truncated");
}

#[test]
fn check_from_corrupt_exits_2_without_stdout() {
    let out = run_check(&[
        "--from",
        fixture("corrupt_middle.jsonl").to_str().unwrap(),
        "--format",
        "json",
    ]);
    assert_eq!(out.status.code(), Some(2));
    assert!(out.stdout.is_empty(), "execution errors emit no document");
    assert!(String::from_utf8_lossy(&out.stderr).contains("line"));
}

#[test]
fn check_from_missing_file_exits_2_without_stdout() {
    let out = run_check(&["--from", "/nonexistent/recording.jsonl", "--format", "json"]);
    assert_eq!(out.status.code(), Some(2));
    assert!(out.stdout.is_empty());
}

#[test]
fn check_live_engine_unavailable_is_exit_2() {
    let started = Instant::now();
    let out = run_check(&[
        "--docker-host",
        "unix:///nonexistent-dockpulse-check.sock",
        "--window",
        "1s",
        "--samples",
        "1",
        "--format",
        "json",
    ]);
    assert_eq!(out.status.code(), Some(2));
    assert!(
        out.stdout.is_empty(),
        "execution error must not emit a document"
    );
    assert!(
        String::from_utf8_lossy(&out.stderr)
            .to_lowercase()
            .contains("engine"),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(started.elapsed() < Duration::from_secs(20), "must not hang");
}

#[test]
fn help_lists_check_and_report_commands() {
    let out = Command::new(env!("CARGO_BIN_EXE_dockpulse"))
        .arg("--help")
        .stdin(Stdio::null())
        .output()
        .unwrap();
    let help = String::from_utf8_lossy(&out.stdout);
    assert!(help.contains("check"), "help:\n{help}");
    assert!(help.contains("report"), "help:\n{help}");
}

// ---------------------------------------------------------------------
// Live-window evaluation over MockEngine (production collector)
// ---------------------------------------------------------------------

#[test]
fn live_no_findings_is_exit_0() {
    let engine = Arc::new(MockEngine::new());
    engine.set_containers(vec![container("5b1e0c3a9d21", Health::Healthy)]);
    engine.set_stats(
        ContainerId::new("5b1e0c3a9d21"),
        Ok(raw_stats("5b1e0c3a9d21", LIMIT / 4)),
    );
    let outcome = block_on(dockpulse::check::evaluate_live_engine(
        engine.as_ref(),
        &live_opts(),
        &settings(),
        Duration::from_millis(1),
        10,
        Duration::from_secs(30),
    ))
    .expect("live evaluation");
    assert!(outcome.evidence_sufficient);
    assert_eq!(outcome.containers, 1);
    assert_eq!(outcome.evaluated, 1);
    assert!(
        outcome.findings.is_empty(),
        "findings: {:?}",
        outcome.findings
    );
    assert_eq!(exit_status(&policy_outcome(FailOn::Critical, &outcome)), 0);
}

#[test]
fn live_crit_with_fail_on_critical_is_exit_1() {
    let engine = Arc::new(MockEngine::new());
    engine.set_containers(vec![container("5b1e0c3a9d21", Health::Healthy)]);
    // 97% of limit, sustained: D003 must reach crit within the window.
    engine.set_stats(
        ContainerId::new("5b1e0c3a9d21"),
        Ok(raw_stats("5b1e0c3a9d21", LIMIT * 97 / 100)),
    );
    let outcome = block_on(dockpulse::check::evaluate_live_engine(
        engine.as_ref(),
        &live_opts(),
        &settings(),
        Duration::from_millis(1),
        40,
        Duration::from_secs(30),
    ))
    .expect("live evaluation");
    assert!(
        outcome
            .findings
            .iter()
            .any(|f| f.rule == "D003" && f.severity == dockpulse::diag::Severity::Crit),
        "expected crit D003, findings: {:?}",
        outcome.findings
    );
    assert_eq!(exit_status(&policy_outcome(FailOn::Critical, &outcome)), 1);
    assert_eq!(exit_status(&policy_outcome(FailOn::Any, &outcome)), 1);
}

#[test]
fn live_unhealthy_with_fail_on_unhealthy_is_exit_1() {
    let engine = Arc::new(MockEngine::new());
    engine.set_containers(vec![container("5b1e0c3a9d21", Health::Unhealthy)]);
    engine.set_stats(
        ContainerId::new("5b1e0c3a9d21"),
        Ok(raw_stats("5b1e0c3a9d21", LIMIT / 4)),
    );
    let outcome = block_on(dockpulse::check::evaluate_live_engine(
        engine.as_ref(),
        &live_opts(),
        &settings(),
        Duration::from_millis(1),
        10,
        Duration::from_secs(30),
    ))
    .expect("live evaluation");
    assert!(outcome.unhealthy);
    assert_eq!(exit_status(&policy_outcome(FailOn::Unhealthy, &outcome)), 1);
    assert_eq!(exit_status(&policy_outcome(FailOn::Critical, &outcome)), 0);
}

#[test]
fn zero_containers_is_exit_2() {
    let engine = Arc::new(MockEngine::new());
    engine.set_containers(Vec::new());
    let outcome = block_on(dockpulse::check::evaluate_live_engine(
        engine.as_ref(),
        &live_opts(),
        &settings(),
        Duration::from_millis(1),
        3,
        Duration::from_secs(30),
    ))
    .expect("connected engine, no containers");
    assert_eq!(outcome.containers, 0);
    assert!(!outcome.evidence_sufficient);
    assert_eq!(exit_status(&policy_outcome(FailOn::Any, &outcome)), 2);
}

#[test]
fn engine_unavailable_is_error_not_timeout() {
    let engine = Arc::new(MockEngine::new());
    engine.fail_ping(EngineError::Unavailable("no socket".into()));
    let started = Instant::now();
    let result = block_on(dockpulse::check::evaluate_live_engine(
        engine.as_ref(),
        &live_opts(),
        &settings(),
        Duration::from_millis(1),
        3,
        Duration::from_secs(30),
    ));
    let error = result.expect_err("unavailable engine must error");
    assert!(error.contains("unavailable"), "error: {error}");
    assert!(started.elapsed() < Duration::from_secs(10));
}

#[test]
fn collects_expected_sample_count() {
    let engine = Arc::new(MockEngine::new());
    engine.set_containers(vec![container("5b1e0c3a9d21", Health::Healthy)]);
    engine.set_stats(
        ContainerId::new("5b1e0c3a9d21"),
        Ok(raw_stats("5b1e0c3a9d21", LIMIT / 4)),
    );
    let outcome = block_on(dockpulse::check::evaluate_live_engine(
        engine.as_ref(),
        &live_opts(),
        &settings(),
        Duration::from_millis(1),
        5,
        Duration::from_secs(30),
    ))
    .expect("live evaluation");
    match outcome.source {
        CheckSource::Live {
            samples_requested,
            rounds_completed,
            ..
        } => {
            assert_eq!(samples_requested, 5);
            assert_eq!(rounds_completed, 5);
        }
        other => panic!("expected live source, got {other:?}"),
    }
}

/// Engine wrapper whose ping hangs for 30 s (deadline test double).
struct SlowPing {
    inner: Arc<MockEngine>,
}

impl Engine for SlowPing {
    fn ping(&self) -> EngineFuture<'_, EngineInfo> {
        let inner = Arc::clone(&self.inner);
        Box::pin(async move {
            tokio::time::sleep(Duration::from_secs(30)).await;
            inner.ping().await
        })
    }
    fn list_containers(&self) -> EngineFuture<'_, Vec<ContainerInfo>> {
        self.inner.list_containers()
    }
    fn inspect_container<'a>(&'a self, id: &'a ContainerId) -> EngineFuture<'a, ContainerInfo> {
        self.inner.inspect_container(id)
    }
    fn stats_once<'a>(&'a self, id: &'a ContainerId) -> EngineFuture<'a, ContainerStatsRaw> {
        self.inner.stats_once(id)
    }
    fn events_since(
        &self,
        since_unix_ms: Option<u64>,
        until_unix_ms: u64,
    ) -> EngineFuture<'_, Vec<LifecycleEvent>> {
        self.inner.events_since(since_unix_ms, until_unix_ms)
    }
}

#[test]
fn check_respects_window_deadline() {
    let engine = SlowPing {
        inner: Arc::new(MockEngine::new()),
    };
    let started = Instant::now();
    let result = block_on(dockpulse::check::evaluate_live_engine(
        &engine,
        &live_opts(),
        &settings(),
        Duration::from_millis(1),
        5,
        Duration::from_millis(300),
    ));
    let elapsed = started.elapsed();
    assert!(result.is_err(), "hanging engine must error, got {result:?}");
    assert!(
        elapsed < Duration::from_secs(5),
        "deadline breached: {elapsed:?}"
    );
}

#[test]
fn check_never_draws_a_frame() {
    // The rendered check documents contain no escape bytes and no
    // terminal control sequences of any kind.
    let opts = CheckOptions {
        format: CheckFormat::Json,
        ..live_opts()
    };
    let outcome = {
        let engine = Arc::new(MockEngine::new());
        engine.set_containers(vec![container("5b1e0c3a9d21", Health::Healthy)]);
        engine.set_stats(
            ContainerId::new("5b1e0c3a9d21"),
            Ok(raw_stats("5b1e0c3a9d21", LIMIT / 4)),
        );
        block_on(dockpulse::check::evaluate_live_engine(
            engine.as_ref(),
            &live_opts(),
            &settings(),
            Duration::from_millis(1),
            3,
            Duration::from_secs(30),
        ))
        .unwrap()
    };
    let rendered =
        dockpulse::check::render_check(&opts, &outcome, &policy_outcome(opts.fail_on, &outcome));
    assert!(!rendered.contains('\u{1b}'));
    assert!(rendered.starts_with('{'));
}
