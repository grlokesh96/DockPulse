//! Phase 05 golden scenario (Task 8): the fixed 12-minute demo script,
//! driven through the real reducer + diagnostics engine, must yield the
//! INCIDENT-REPLAY §5.1 findings — and no others. Expectations live in
//! `tests/fixtures/diag/demo_timeline.json` (shared contract with the
//! Phase 06 recorder/replayer).

use dockpulse::{
    app::{event::AppEvent, state::AppState, update::update},
    cli::{Mode, Settings},
    config::DiagConfig,
    diag::{RuleId, Severity, TimelineKind},
    logs::LogLimits,
    ui::theme::ThemeKind,
};

fn settings() -> Settings {
    Settings {
        mode: Mode::Demo,
        theme: ThemeKind::Dark,
        ascii: false,
        alt_screen: true,
        refresh_ms: 1_000,
        docker_host: None,
        mouse: false,
        history_samples: 60,
        log_tail: 200,
        log_limits: LogLimits::default(),
        diag: DiagConfig::default(),
        record: dockpulse::config::RecordConfig::default(),
        record_runtime: None,
        replay_runtime: None,
        demo_speed: None,
        allow_actions: false,
        engine: dockpulse::engine::discovery::EngineKind::Auto,
    }
}

#[test]
fn demo_scenario_yields_expected_findings() {
    let fixture: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/diag/demo_timeline.json"
        ))
        .expect("fixture readable"),
    )
    .expect("fixture is valid JSON");
    let duration_s = fixture["duration_s"].as_u64().expect("duration_s");
    let subject_id12 = fixture["subject_id12"].as_str().expect("subject_id12");
    let expected = fixture["expected"].as_array().expect("expected[]");

    // Drive the demo through the reducer at 1 tick/second of sim time.
    // The demo's default playback speed is 4x (Phase 01), so pin it to 1x
    // with the `0` reset-speed key first.
    let mut state = AppState::new(settings());
    update(
        &mut state,
        AppEvent::Input(crossterm::event::KeyEvent::new(
            crossterm::event::KeyCode::Char('0'),
            crossterm::event::KeyModifiers::NONE,
        )),
    );
    for t in 0..=duration_s {
        update(&mut state, AppEvent::Tick(t * 1_000));
        if t == 400 {
            // Mid-incident: the leak is suspected, never stated as fact.
            let d004 = state
                .diag
                .open_findings()
                .into_iter()
                .find(|f| f.rule == RuleId::D004)
                .expect("D004 open at 400s");
            assert_eq!(d004.observedness, dockpulse::diag::Observedness::Suspected);
            assert_eq!(d004.evidence.get("growth_pct").is_some(), true);
        }
        if t == 516 {
            let d005 = state
                .diag
                .open_findings()
                .into_iter()
                .find(|f| f.rule == RuleId::D005)
                .expect("D005 open at 516s");
            assert_eq!(d005.severity, Severity::Crit);
            assert_eq!(d005.evidence.get("oom_killed"), Some("true"));
        }
    }

    let timeline: Vec<_> = state.diag.timeline().iter().collect();
    let opened: Vec<_> = timeline
        .iter()
        .filter(|e| e.kind == TimelineKind::Opened)
        .collect();

    // Exactly the documented findings — no extra rules fire on this script.
    let opened_rules: Vec<&str> = opened.iter().map(|e| e.rule.code()).collect();
    let mut got_rules = opened_rules.clone();
    got_rules.sort_unstable();
    let mut want_rules: Vec<&str> = expected
        .iter()
        .map(|e| e["rule"].as_str().expect("rule"))
        .collect();
    want_rules.sort_unstable();
    assert_eq!(got_rules, want_rules, "timeline: {timeline:?}");

    for exp in expected {
        let code = exp["rule"].as_str().expect("rule");
        let rule = RuleId::ALL
            .iter()
            .find(|r| r.code() == code)
            .copied()
            .expect("known rule");
        let entry = opened
            .iter()
            .find(|e| e.rule == rule)
            .unwrap_or_else(|| panic!("no Opened entry for {code}; timeline: {timeline:?}"));
        assert_eq!(
            entry.subject_label.as_ref(),
            subject_id12,
            "{code} subject"
        );
        let want_severity = match exp["severity"].as_str().expect("severity") {
            "info" => Severity::Info,
            "warn" => Severity::Warn,
            "crit" => Severity::Crit,
            other => panic!("bad severity {other}"),
        };
        assert_eq!(entry.severity, Some(want_severity), "{code} severity");
        let opened_s = entry.at_ms / 1_000;
        let min_s = exp["opened_s_min"].as_u64().expect("opened_s_min");
        let max_s = exp["opened_s_max"].as_u64().expect("opened_s_max");
        assert!(
            (min_s..=max_s).contains(&opened_s),
            "{code} opened at {opened_s}s, expected {min_s}..={max_s}s"
        );
        let resolved_by_s = exp["resolved_by_s"].as_u64().expect("resolved_by_s");
        let resolved = timeline.iter().any(|e| {
            e.rule == rule
                && e.kind == TimelineKind::Resolved
                && e.at_ms / 1_000 <= resolved_by_s
        });
        assert!(resolved, "{code} should resolve by {resolved_by_s}s");
    }

    // Observation honesty: D004 opens at info (asserted above via the
    // fixture) and stays suspected while open (asserted mid-run).

    // Nothing remains open at the end of the scenario.
    assert!(
        state.diag.open_findings().is_empty(),
        "open at end: {:?}",
        state.diag.open_findings()
    );
}
