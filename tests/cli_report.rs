//! Phase 07 `report` contract (R-11/R-12): stable `dockpulse.report/1`
//! JSON (golden-pinned, ANSI-free), RFC 4180 CSV with formula guarding,
//! human text, `--output`, `--from`, and honest exit-2 errors. All runs
//! are headless: stdin null, stdout piped, no TTY anywhere.

use std::{
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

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

fn golden() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/reports/demo_report.json")
}

fn run_report(args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_dockpulse"))
        .arg("report")
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .expect("spawn dockpulse report")
}

fn stdout_string(out: &std::process::Output) -> String {
    String::from_utf8(out.stdout.clone()).expect("stdout is UTF-8")
}

#[test]
fn json_schema_is_stable_golden() {
    let out = run_report(&[
        fixture("demo_dump.jsonl").to_str().unwrap(),
        "--format",
        "json",
    ]);
    assert_eq!(
        out.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let expected = std::fs::read_to_string(golden()).expect("golden fixture");
    assert_eq!(stdout_string(&out), expected);
}

#[test]
fn json_output_has_no_escape_bytes() {
    let out = run_report(&[
        fixture("demo_dump.jsonl").to_str().unwrap(),
        "--format",
        "json",
    ]);
    assert_eq!(out.status.code(), Some(0));
    assert!(
        !out.stdout.contains(&0x1b),
        "ANSI escape leaked into JSON stdout"
    );
    let parsed: serde_json::Value =
        serde_json::from_slice(&out.stdout).expect("stdout must be valid JSON");
    assert_eq!(parsed["schema"], "dockpulse.report/1");
    assert_eq!(parsed["completeness"], "complete");
    assert!(parsed["containers"].as_array().unwrap().len() >= 3);
}

#[test]
fn report_from_file_writes_to_stdout() {
    let out = run_report(&[
        fixture("minimal.jsonl").to_str().unwrap(),
        "--format",
        "json",
    ]);
    assert_eq!(out.status.code(), Some(0));
    let parsed: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(parsed["recording"]["schema"], "dockpulse.record/1");
    // The recorded D003 finding is ingested by the reducer pass.
    let findings = parsed["findings"].as_array().unwrap();
    assert!(findings.iter().any(|f| f["rule"] == "D003"));
    assert_eq!(parsed["gaps"], serde_json::json!([]));
}

#[test]
fn report_from_flag_matches_positional() {
    let via_from = run_report(&[
        "--from",
        fixture("demo_dump.jsonl").to_str().unwrap(),
        "--format",
        "json",
    ]);
    let via_positional = run_report(&[
        fixture("demo_dump.jsonl").to_str().unwrap(),
        "--format",
        "json",
    ]);
    assert_eq!(via_from.status.code(), Some(0));
    assert_eq!(via_from.stdout, via_positional.stdout);
}

#[test]
fn report_output_path_is_respected() {
    let dir = std::env::temp_dir().join(format!("dockpulse-report-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let target = dir.join("report.json");
    let out = run_report(&[
        fixture("demo_dump.jsonl").to_str().unwrap(),
        "--format",
        "json",
        "--output",
        target.to_str().unwrap(),
    ]);
    assert_eq!(
        out.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        out.stdout.is_empty(),
        "nothing may leak to stdout with --output"
    );
    let written = std::fs::read_to_string(&target).unwrap();
    assert_eq!(written, std::fs::read_to_string(golden()).unwrap());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn report_is_deterministic_across_runs() {
    let path = fixture("demo_dump.jsonl");
    let args = [path.to_str().unwrap(), "--format", "json"];
    let first = run_report(&args);
    let second = run_report(&args);
    assert_eq!(first.stdout, second.stdout);
}

#[test]
fn truncated_recording_is_flagged() {
    let out = run_report(&[
        fixture("truncated.jsonl").to_str().unwrap(),
        "--format",
        "json",
    ]);
    assert_eq!(out.status.code(), Some(0));
    let parsed: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(parsed["completeness"], "truncated");
}

#[test]
fn seq_gaps_are_reported() {
    let out = run_report(&[
        fixture("seq_gap.jsonl").to_str().unwrap(),
        "--format",
        "json",
    ]);
    assert_eq!(out.status.code(), Some(0));
    let parsed: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let gaps = parsed["gaps"].as_array().unwrap();
    assert_eq!(gaps.len(), 1);
    assert!(gaps[0]["missing"].as_u64().unwrap() >= 1);
}

#[test]
fn corrupt_recording_exits_2_without_stdout_document() {
    let out = run_report(&[
        fixture("corrupt_middle.jsonl").to_str().unwrap(),
        "--format",
        "json",
    ]);
    assert_eq!(out.status.code(), Some(2));
    assert!(out.stdout.is_empty(), "execution errors emit no document");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("line"),
        "stderr should name the line: {stderr}"
    );
}

#[test]
fn missing_and_future_schema_recordings_exit_2() {
    let missing = run_report(&["/nonexistent/dockpulse-missing.jsonl", "--format", "json"]);
    assert_eq!(missing.status.code(), Some(2));
    assert!(missing.stdout.is_empty());

    let future = run_report(&[
        fixture("future_schema.jsonl").to_str().unwrap(),
        "--format",
        "json",
    ]);
    assert_eq!(future.status.code(), Some(2));
    assert!(future.stdout.is_empty());
    let stderr = String::from_utf8_lossy(&future.stderr).to_lowercase();
    assert!(stderr.contains("schema"), "stderr: {stderr}");
}

#[test]
fn report_requires_exactly_one_input() {
    let none = run_report(&["--format", "json"]);
    assert_eq!(none.status.code(), Some(2));
    let both = run_report(&[
        fixture("minimal.jsonl").to_str().unwrap(),
        "--from",
        fixture("demo_dump.jsonl").to_str().unwrap(),
        "--format",
        "json",
    ]);
    assert_eq!(both.status.code(), Some(2));
    assert!(both.stdout.is_empty());
}

#[test]
fn csv_output_has_no_escape_bytes_and_uses_lf() {
    let out = run_report(&[
        fixture("demo_dump.jsonl").to_str().unwrap(),
        "--format",
        "csv",
    ]);
    assert_eq!(out.status.code(), Some(0));
    assert!(!out.stdout.contains(&0x1b));
    let text = stdout_string(&out);
    assert!(!text.contains('\r'), "CSV must use LF endings");
    assert!(text.starts_with("container,image,stat,value,unit\n"));
    assert!(text.contains("finding,rule,severity,subject,first_seen_ms,last_seen_ms,evidence\n"));
    assert!(text.contains(",cpu_pct_peak,"));
    assert!(text.contains("finding,D005,crit,"));
}

#[test]
fn csv_escapes_hostile_names_and_masks_formulas() {
    // Hand-written recording: container names carry commas, quotes, a
    // newline, and a spreadsheet formula prefix.
    let dir = std::env::temp_dir().join(format!("dockpulse-hostile-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("hostile.jsonl");
    let header = r#"{"v":1,"seq":1,"t_ms":0,"kind":"header","schema":"dockpulse.record/1","tool_version":"0.1.0","recorded_at_ms":1700000000000,"tick_ms":1000,"first_seq":1,"options":{"include_logs":false,"stats_every":1000,"max_bytes":0},"host":{}}"#;
    let inventory = r#"{"v":1,"seq":2,"t_ms":0,"kind":"inventory","containers":[{"id12":"aaaaaaaaaaaa","name":"ev,\"il\"\nname","image":"im\"g,e","state":"running","health":"healthy","compose_project":null,"ports":[],"started_at_ms":0,"mem_limit":536870912,"restart_count":0,"exit_code":null,"oom_killed":false},{"id12":"bbbbbbbbbbbb","name":"=2+5","image":"-cmd","state":"running","health":"healthy","compose_project":null,"ports":[],"started_at_ms":0,"mem_limit":536870912,"restart_count":0,"exit_code":null,"oom_killed":false}]}"#;
    let end = r#"{"v":1,"seq":3,"t_ms":0,"kind":"end","reason":"duration","last_seq":3,"events":3,"dropped_total":0}"#;
    std::fs::write(&path, format!("{header}\n{inventory}\n{end}\n")).unwrap();

    let out = run_report(&[path.to_str().unwrap(), "--format", "csv"]);
    assert_eq!(
        out.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let text = stdout_string(&out);
    // RFC 4180 quoting: doubled quotes, embedded newline preserved.
    assert!(text.contains("\"ev,\"\"il\"\"\nname\""), "csv:\n{text}");
    assert!(text.contains("\"im\"\"g,e\""), "csv:\n{text}");
    // Formula-injection guard: leading ' on = and - cells.
    assert!(text.contains("'=2+5"), "csv:\n{text}");
    assert!(text.contains("'-cmd"), "csv:\n{text}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn text_format_is_human_readable() {
    let out = run_report(&[
        fixture("demo_dump.jsonl").to_str().unwrap(),
        "--format",
        "text",
    ]);
    assert_eq!(out.status.code(), Some(0));
    let text = stdout_string(&out);
    assert!(text.contains("DockPulse report"));
    assert!(text.contains("api (app:2.4.1)"));
    assert!(text.contains("crit D005"));
    assert!(!text.trim_start().starts_with('{'));
    assert!(!text.contains('\u{1b}'));
}

/// Report findings must equal replay findings for the same file: drive
/// a replay AppState to the end (the TUI path) and compare groups.
#[test]
fn report_findings_match_replay_findings() {
    let settings = || Settings {
        mode: Mode::Replay,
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
    };

    // Replay side.
    let reader = Reader::open(&fixture("demo_dump.jsonl")).unwrap();
    let mut replay_settings = settings();
    replay_settings.replay_runtime = Some(ReplayRuntime {
        reader,
        path: fixture("demo_dump.jsonl"),
        // 1x: diag evaluation timestamps use the UI tick, which at 1x
        // tracks recorded time 1:1 (the report's canonical reference).
        speed: Speed::One,
    });
    let mut state = AppState::new(replay_settings);
    initial_replay_load(&mut state);
    let mut now = 0_u64;
    for _ in 0..20_000 {
        now += 100;
        update(&mut state, AppEvent::Tick(now));
        if state
            .replay
            .as_ref()
            .is_some_and(|p| p.state() == dockpulse::replay::PlayState::Ended)
        {
            break;
        }
    }
    // Rule/subject groups and peak severities must match exactly.
    // first_seen may differ by one diagnostics-evaluation quantum
    // (500 ms): the interactive driver primes its tick counter in
    // initial_replay_load, the report pass ticks from head 0 — both
    // are legitimate cadences of the same reducer.
    let mut replay_groups: std::collections::BTreeMap<
        (String, String),
        (u64, dockpulse::diag::Severity),
    > = std::collections::BTreeMap::new();
    for entry in state.diag.timeline().iter() {
        let key = (
            entry.rule.code().to_owned(),
            entry.subject_label.to_string(),
        );
        let group = replay_groups.entry(key).or_insert((
            entry.at_ms,
            entry.severity.unwrap_or(dockpulse::diag::Severity::Info),
        ));
        if entry.kind == dockpulse::diag::TimelineKind::Opened {
            group.0 = group.0.min(entry.at_ms);
        }
        if let Some(severity) = entry.severity {
            group.1 = group.1.max(severity);
        }
    }

    // Report side.
    let base = settings();
    let summary =
        dockpulse::report::summarize(Reader::open(&fixture("demo_dump.jsonl")).unwrap(), &base)
            .unwrap();

    assert_eq!(
        replay_groups.len(),
        summary.findings.len(),
        "report finding groups must match replay groups:\nreplay={replay_groups:?}\nreport={:?}",
        summary.findings
    );
    for finding in &summary.findings {
        let (replay_first_seen, replay_severity) =
            replay_groups[&(finding.rule.clone(), finding.subject.clone())];
        assert_eq!(
            finding.severity, replay_severity,
            "{} {} peak severity",
            finding.rule, finding.subject
        );
        assert!(
            finding.first_seen_ms.abs_diff(replay_first_seen) <= 500,
            "{} {} first_seen report={} replay={} (one eval quantum tolerance)",
            finding.rule,
            finding.subject,
            finding.first_seen_ms,
            replay_first_seen
        );
    }
}
