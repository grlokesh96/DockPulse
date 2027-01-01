//! Phase 05 UI + reducer integration: diagnostics panel, incident
//! timeline, row severity glyphs, key bindings, evaluation cadence.

use std::sync::Arc;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use dockpulse::{
    app::{
        event::AppEvent,
        state::{AppState, Panel},
        update::update,
    },
    cli::{Mode, Settings},
    config::DiagConfig,
    diag::{ContainerFeed, ContainerSample, DiagInputs, HealthObs, RuleId, Severity},
    engine::{ContainerInfo, LifecycleAction, LifecycleEvent},
    ui::{self, theme::ThemeKind},
};
use ratatui::{Terminal, backend::TestBackend, buffer::Buffer};

const MIB: u64 = 1024 * 1024;
const LIMIT: u64 = 512 * MIB;

fn settings(theme: ThemeKind) -> Settings {
    Settings {
        mode: Mode::Monitor,
        theme,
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

/// A monitor-mode state with one container row (`svc`) known to the table.
fn state_with_container(theme: ThemeKind) -> AppState {
    let mut state = AppState::new(settings(theme));
    let id = dockpulse::app::state::ContainerId::new("abc123def456");
    update(
        &mut state,
        AppEvent::EngineInventory {
            epoch: 1,
            containers: vec![ContainerInfo {
                id,
                name: Arc::from("svc"),
                image: Arc::from("app:1.0"),
                state: dockpulse::app::state::ContainerState::Running,
                health: dockpulse::app::state::Health::Healthy,
                mem_limit: Some(LIMIT),
                ..Default::default()
            }],
            now_unix_ms: 0,
        },
    );
    state
}

fn mem_samples(start: u64, count: u64, pct: f32) -> Vec<ContainerSample> {
    (0..count)
        .map(|i| {
            let at = start + i * 1_000;
            ContainerSample {
                at_ms: at,
                running: true,
                health: HealthObs::Healthy,
                mem_pct: Some(pct),
                mem_used: Some((LIMIT as f64 * f64::from(pct) / 100.0) as u64),
                mem_limit: Some(LIMIT),
                ..Default::default()
            }
        })
        .collect()
}

fn evaluate_into_state(state: &mut AppState, samples: Vec<ContainerSample>, now: u64) {
    let id = dockpulse::app::state::ContainerId::new("abc123def456");
    let inputs = DiagInputs {
        containers: vec![ContainerFeed {
            id,
            name: Arc::from("svc"),
            present_running: true,
            samples,
        }],
        ..Default::default()
    };
    state.diag.evaluate(&inputs, &state.diag_config, now);
}

/// Opens a D003 crit finding (96% memory) on the test container.
fn open_crit(state: &mut AppState) {
    evaluate_into_state(state, mem_samples(0, 10, 96.0), 9_000);
    assert_eq!(
        state
            .diag
            .worst_open_for(&state.containers.all_rows().next().unwrap().id),
        Some(Severity::Crit)
    );
}

#[test]
fn panel_shows_rule_id_severity_and_evidence_snippet() {
    let mut state = state_with_container(ThemeKind::Dark);
    open_crit(&mut state);
    state.ui.focus = Panel::Diagnostics;
    let frame = render(&state, 160, 50);
    assert!(frame.contains("D003"), "{frame}");
    assert!(frame.contains("CRIT"), "{frame}");
    assert!(frame.contains("mem_pct=96.0"), "{frame}");
    assert!(frame.contains("observed"), "{frame}");
}

#[test]
fn resolved_findings_are_removed_from_the_panel() {
    let mut state = state_with_container(ThemeKind::Dark);
    open_crit(&mut state);
    // Recover: 10 samples below 80%.
    evaluate_into_state(&mut state, mem_samples(10_000, 10, 50.0), 19_000);
    assert!(state.diag.open_findings().is_empty());
    state.ui.focus = Panel::Diagnostics;
    let frame = render(&state, 160, 50);
    assert!(frame.contains("no open findings"), "{frame}");
}

#[test]
fn resolved_findings_stay_in_the_timeline() {
    let mut state = state_with_container(ThemeKind::Dark);
    open_crit(&mut state);
    evaluate_into_state(&mut state, mem_samples(10_000, 10, 50.0), 19_000);
    state.ui.focus = Panel::Incidents;
    let frame = render(&state, 160, 50);
    assert!(frame.contains("INCIDENTS"), "{frame}");
    assert!(frame.contains("D003"), "{frame}");
    assert!(frame.contains("resolved"), "{frame}");
}

#[test]
fn timeline_is_ordered_by_time() {
    let mut state = state_with_container(ThemeKind::Dark);
    open_crit(&mut state);
    evaluate_into_state(&mut state, mem_samples(10_000, 10, 50.0), 19_000);
    let times: Vec<u64> = state.diag.timeline().iter().map(|e| e.at_ms).collect();
    assert!(times.windows(2).all(|w| w[0] <= w[1]), "{times:?}");
    state.ui.focus = Panel::Incidents;
    let frame = render(&state, 160, 50);
    let opened_at = frame.find("opened").expect("opened entry");
    let resolved_at = frame.find("resolved").expect("resolved entry");
    assert!(opened_at < resolved_at, "{frame}");
}

#[test]
fn row_shows_worst_open_severity_glyph() {
    let mut state = state_with_container(ThemeKind::Dark);
    open_crit(&mut state);
    let frame = render(&state, 160, 50);
    let nurse = frame
        .lines()
        .find(|l| l.contains("svc") && l.contains("running"))
        .expect("container row");
    assert!(nurse.contains('\u{25cf}'), "crit glyph on row: {nurse}");
    assert!(nurse.find('\u{25cf}').unwrap() < nurse.find("svc").unwrap());
}

#[test]
fn no_colour_mode_keeps_glyphs() {
    let mut state = state_with_container(ThemeKind::NoColor);
    open_crit(&mut state);
    let frame = render(&state, 160, 50);
    assert!(
        frame.contains('\u{25cf}'),
        "glyph retained without colour: {frame}"
    );
    assert!(frame.contains("CRIT"), "{frame}");
}

#[test]
fn help_overlay_lists_diagnostic_keys() {
    let mut state = state_with_container(ThemeKind::Dark);
    update(
        &mut state,
        AppEvent::Input(KeyEvent::new(KeyCode::Char('?'), KeyModifiers::SHIFT)),
    );
    let frame = render(&state, 160, 50);
    assert!(frame.contains("focus diagnostics"), "{frame}");
    assert!(frame.contains("incident timeline"), "{frame}");
    assert!(frame.contains("expand evidence"), "{frame}");
}

#[test]
fn diagnostic_keys_focus_panels() {
    let mut state = state_with_container(ThemeKind::Dark);
    let press = |state: &mut AppState, c: char| {
        update(
            state,
            AppEvent::Input(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE)),
        );
    };
    press(&mut state, 'd');
    assert_eq!(state.ui.focus, Panel::Diagnostics);
    press(&mut state, 'i');
    assert_eq!(state.ui.focus, Panel::Incidents);
    press(&mut state, 'E');
    assert!(state.ui.diag_expanded);
    press(&mut state, 'E');
    assert!(!state.ui.diag_expanded);
}

#[test]
fn evaluation_runs_on_every_fifth_tick() {
    let mut state = AppState::new(settings(ThemeKind::Dark));
    for i in 1..=4u64 {
        update(&mut state, AppEvent::Tick(i * 1_000));
    }
    assert_eq!(state.diag_evals, 0);
    update(&mut state, AppEvent::Tick(5_000));
    assert_eq!(state.diag_evals, 1);
    for i in 6..=10u64 {
        update(&mut state, AppEvent::Tick(i * 1_000));
    }
    assert_eq!(state.diag_evals, 2);
}

#[test]
fn lifecycle_events_evaluate_immediately() {
    let mut state = state_with_container(ThemeKind::Dark);
    let before = state.diag_evals;
    let id = dockpulse::app::state::ContainerId::new("abc123def456");
    update(
        &mut state,
        AppEvent::EngineEvents {
            epoch: 1,
            events: vec![LifecycleEvent {
                epoch: 1,
                id: id.clone(),
                action: LifecycleAction::Died,
                exit_code: Some(137),
                oom_killed: true,
                at_unix_ms: Some(5_000),
            }],
        },
    );
    assert_eq!(state.diag_evals, before + 1, "immediate evaluation ran");
    let open = state.diag.open_findings();
    assert!(
        open.iter()
            .any(|f| f.rule == RuleId::D005 && f.severity == Severity::Crit),
        "{open:?}"
    );
}

#[test]
fn stats_samples_reach_the_engine_through_the_reducer() {
    use dockpulse::engine::ContainerStatUpdate;
    let mut state = state_with_container(ThemeKind::Dark);
    let id = dockpulse::app::state::ContainerId::new("abc123def456");
    // 20 sustained hot samples arriving as stats updates (1 s apart),
    // evaluated on the 5-tick cadence via Tick events.
    for i in 0..20u64 {
        let metrics = dockpulse::engine::stats::ContainerMetrics {
            cpu_pct: Some(95.0),
            ..dockpulse::engine::stats::ContainerMetrics::default()
        };
        update(
            &mut state,
            AppEvent::EngineStats {
                epoch: 1,
                at_ms: i * 1_000,
                updates: vec![ContainerStatUpdate {
                    id: id.clone(),
                    metrics,
                }],
            },
        );
        update(&mut state, AppEvent::Tick(i * 1_000));
    }
    let open = state.diag.open_findings();
    assert!(
        open.iter().any(|f| f.rule == RuleId::D001),
        "reducer-fed samples should open D001: {open:?}"
    );
}
