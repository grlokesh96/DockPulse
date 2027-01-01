//! Phase 08 guarded-action security contract: nothing executes
//! without --allow-actions, an unexpired confirmation, and a fresh
//! identity/state match; demo/replay can never execute; exactly one
//! mutation attempt is ever made. All engine calls hit MockEngine —
//! no real lifecycle operation is performed anywhere in this file.

use std::sync::Arc;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use dockpulse::{
    actions::{ActionError, ActionGuard, ActionKind, ActionOutcome, execute, plan},
    app::{
        event::{AppEvent, Effect},
        state::{AppState, ContainerState, Health, Overlay, Severity},
        update::update,
    },
    cli::{Mode, Settings},
    engine::{ContainerInfo, Engine, EngineError, discovery::EngineKind, mock::MockEngine},
    logs::LogLimits,
    ui::theme::ThemeKind,
};

const ID: &str = "a1b2c3d4e5f6a1b2c3d4e5f6a1b2c3d4e5f6a1b2c3d4e5f6a1b2c3d4e5f6a1b2";

fn settings(mode: Mode, allow_actions: bool) -> Settings {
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
        allow_actions,
        engine: EngineKind::Auto,
    }
}

fn info(state: ContainerState) -> ContainerInfo {
    ContainerInfo {
        id: dockpulse::app::state::ContainerId::new(ID),
        name: Arc::from("db-cache"),
        image: Arc::from("postgres:15"),
        state,
        health: Health::Healthy,
        ..ContainerInfo::default()
    }
}

/// Live monitor state (or demo) with one selected container and the
/// app clock at `now`.
fn state_with(mode: Mode, allow: bool, container_state: ContainerState) -> AppState {
    let mut state = AppState::new(settings(mode, allow));
    update(&mut state, AppEvent::Tick(1_000));
    update(
        &mut state,
        AppEvent::EngineInventory {
            epoch: 1,
            containers: vec![info(container_state)],
            now_unix_ms: 1_700_000_000_000,
        },
    );
    state
}

fn key(code: KeyCode) -> AppEvent {
    AppEvent::Input(KeyEvent::new(code, KeyModifiers::NONE))
}

fn shift_a() -> AppEvent {
    AppEvent::Input(KeyEvent::new(KeyCode::Char('A'), KeyModifiers::SHIFT))
}

/// Drives: A (menu) -> Enter (plan + dialog) -> Tab (focus Confirm)
/// -> Enter (activate). Returns the final Changed.
fn drive_confirm_flow(state: &mut AppState) -> dockpulse::app::event::Changed {
    update(state, shift_a());
    update(state, key(KeyCode::Enter));
    update(state, key(KeyCode::Tab));
    update(state, key(KeyCode::Enter))
}

fn execute_effects(
    changed: &dockpulse::app::event::Changed,
) -> Vec<&dockpulse::actions::ActionRequest> {
    changed
        .effects
        .iter()
        .filter_map(|effect| match effect {
            Effect::ExecuteAction(request) => Some(request),
            Effect::ActionAudit(_) => None,
            Effect::StartLogs(_) | Effect::StopLogs(_) => None,
        })
        .collect()
}

fn mock_with(state: ContainerState) -> (Arc<MockEngine>, Arc<dyn Engine>) {
    let mock = Arc::new(MockEngine::new());
    mock.set_containers(vec![info(state)]);
    let engine: Arc<dyn Engine> = mock.clone();
    (mock, engine)
}

#[test]
fn actions_are_unreachable_without_flag() {
    let mut state = state_with(Mode::Monitor, false, ContainerState::Running);
    let changed = update(&mut state, shift_a());
    assert!(
        execute_effects(&changed).is_empty(),
        "no execution may be planned without --allow-actions"
    );
    assert!(
        state.pending_action.is_none(),
        "no action may be planned without the flag"
    );
    assert!(
        !matches!(state.ui.overlay, Some(Overlay::Actions { .. })),
        "the actions menu must not exist without the flag: {:?}",
        state.ui.overlay
    );
    // And the key itself maps to nothing in this context.
    let ctx = dockpulse::app::update::actions::actions_allowed(&state);
    assert!(!ctx);
}

#[test]
fn missing_confirmation_sends_nothing() {
    let mut state = state_with(Mode::Monitor, true, ContainerState::Running);
    update(&mut state, shift_a());
    assert!(matches!(state.ui.overlay, Some(Overlay::Actions { .. })));
    // Running container: menu cursor defaults to Stop; Enter plans it.
    let changed = update(&mut state, key(KeyCode::Enter));
    assert!(
        execute_effects(&changed).is_empty(),
        "planning must not execute"
    );
    assert_eq!(
        state.ui.overlay,
        Some(Overlay::ConfirmAction {
            focus_confirm: false
        }),
        "Cancel must be the default focus"
    );
    let pending = state.pending_action.clone().expect("planned request");
    assert_eq!(pending.observed_state, ContainerState::Running);
    // Enter with Cancel focused cancels: audit rejection, no execution.
    let changed = update(&mut state, key(KeyCode::Enter));
    assert!(execute_effects(&changed).is_empty());
    assert!(state.pending_action.is_none());
    assert!(state.ui.overlay.is_none());
    let audit: Vec<_> = changed
        .effects
        .iter()
        .filter_map(|e| match e {
            Effect::ActionAudit(outcome) => Some(outcome.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(audit.len(), 1);
    assert_eq!(audit[0].reason.as_deref(), Some("cancelled"));
    assert_eq!(audit[0].result.label(), "rejected");
}

#[test]
fn confirmation_requires_second_enter() {
    // The pin's exact shape: first Enter (Cancel) never executes;
    // only an explicit focus move + second Enter does.
    let mut state = state_with(Mode::Monitor, true, ContainerState::Running);
    update(&mut state, shift_a());
    update(&mut state, key(KeyCode::Enter));
    assert_eq!(
        state.ui.overlay,
        Some(Overlay::ConfirmAction {
            focus_confirm: false
        })
    );
    update(&mut state, key(KeyCode::Tab));
    assert_eq!(
        state.ui.overlay,
        Some(Overlay::ConfirmAction {
            focus_confirm: true
        })
    );
    let changed = update(&mut state, key(KeyCode::Enter));
    assert_eq!(execute_effects(&changed).len(), 1, "exactly one execution");
}

#[tokio::test]
async fn correct_permission_and_confirmation_permits_mocked_action() {
    let (mock, engine) = mock_with(ContainerState::Running);
    let mut state = state_with(Mode::Monitor, true, ContainerState::Running);
    let changed = drive_confirm_flow(&mut state);
    let requests = execute_effects(&changed);
    assert_eq!(requests.len(), 1);
    let request = (*requests[0]).clone();
    assert_eq!(request.kind, ActionKind::Stop, "running defaults to stop");
    let guard = ActionGuard::confirm(request.clone(), state.now).expect("fresh confirmation");
    let done = execute(engine.as_ref(), &guard, state.now)
        .await
        .expect("mocked stop succeeds");
    assert_eq!(done.kind, ActionKind::Stop);
    assert_eq!(mock.calls("stop_container"), 1);
    assert_eq!(mock.action_calls(), 1);

    // The runtime outcome maps to a Done audit outcome.
    let outcome =
        ActionOutcome::from_result(&request, state.engine_label.clone(), Ok(done), state.now);
    assert_eq!(outcome.result.label(), "done");
    assert_eq!(outcome.reason, None);
    let changed = update(&mut state, AppEvent::ActionResult(outcome));
    assert!(
        changed
            .effects
            .iter()
            .any(|e| matches!(e, Effect::ActionAudit(_)))
    );
    assert!(
        state
            .notices
            .iter()
            .any(|n| n.text.contains("succeeded") && n.severity == Severity::Ok)
    );
}

#[test]
fn plan_rejects_invalid_transition() {
    let mut state = state_with(Mode::Monitor, true, ContainerState::Running);
    // Running row via the planner directly.
    update(&mut state, key(KeyCode::Enter)); // focus details; harmless
    let row = state.containers.selected().expect("selected row").clone();
    assert_eq!(
        plan(ActionKind::Start, &row, 0),
        Err(ActionError::InvalidTransition {
            kind: ActionKind::Start,
            state: ContainerState::Running,
        })
    );
    assert!(plan(ActionKind::Stop, &row, 0).is_ok());
    assert!(plan(ActionKind::Restart, &row, 0).is_ok());

    // Through the menu: cursor to Start (Up from Stop), Enter refuses
    // with a notice and keeps the menu open, planning nothing.
    let mut state = state_with(Mode::Monitor, true, ContainerState::Running);
    update(&mut state, shift_a());
    match state.ui.overlay {
        Some(Overlay::Actions { cursor }) => assert_eq!(cursor, 1, "stop default"),
        other => panic!("menu expected, got {other:?}"),
    }
    update(&mut state, key(KeyCode::Up));
    let changed = update(&mut state, key(KeyCode::Enter));
    assert!(execute_effects(&changed).is_empty());
    assert!(state.pending_action.is_none());
    assert!(matches!(state.ui.overlay, Some(Overlay::Actions { .. })));
    assert!(
        state
            .notices
            .iter()
            .any(|n| n.text.contains("cannot start"))
    );
}

#[tokio::test]
async fn aborts_on_id_mismatch() {
    let (mock, engine) = mock_with(ContainerState::Running);
    let mut other = info(ContainerState::Running);
    other.id =
        dockpulse::app::state::ContainerId::new("b2c3d4e5f6a1b2c3d4e5f6b2c3d4e5f6a1b2c3d4e5f6");
    mock.set_inspect(dockpulse::app::state::ContainerId::new(ID), Ok(other));
    let mut state = state_with(Mode::Monitor, true, ContainerState::Running);
    let changed = drive_confirm_flow(&mut state);
    let request = (*execute_effects(&changed)[0]).clone();
    let guard = ActionGuard::confirm(request, state.now).expect("fresh");
    let err = execute(engine.as_ref(), &guard, state.now).await;
    assert!(
        matches!(err, Err(ActionError::IdentityChanged { .. })),
        "{err:?}"
    );
    assert_eq!(mock.action_calls(), 0, "no mutation may be sent");
}

#[tokio::test]
async fn aborts_when_state_changed_between_dialog_and_call() {
    let (mock, engine) = mock_with(ContainerState::Running);
    // Container paused itself after the dialog was confirmed.
    mock.set_inspect(
        dockpulse::app::state::ContainerId::new(ID),
        Ok(info(ContainerState::Paused)),
    );
    let mut state = state_with(Mode::Monitor, true, ContainerState::Running);
    let changed = drive_confirm_flow(&mut state);
    let request = (*execute_effects(&changed)[0]).clone();
    assert_eq!(request.kind, ActionKind::Stop);
    let guard = ActionGuard::confirm(request, state.now).expect("fresh");
    let err = execute(engine.as_ref(), &guard, state.now).await;
    assert!(
        matches!(err, Err(ActionError::IdentityChanged { .. })),
        "paused != observed running must abort: {err:?}"
    );
    assert_eq!(mock.action_calls(), 0);
}

#[tokio::test]
async fn aborts_when_container_disappears_before_execution() {
    let (mock, engine) = mock_with(ContainerState::Running);
    mock.set_inspect(
        dockpulse::app::state::ContainerId::new(ID),
        Err(EngineError::NotFound("gone".into())),
    );
    let mut state = state_with(Mode::Monitor, true, ContainerState::Running);
    let changed = drive_confirm_flow(&mut state);
    let request = (*execute_effects(&changed)[0]).clone();
    let guard = ActionGuard::confirm(request, state.now).expect("fresh");
    let err = execute(engine.as_ref(), &guard, state.now).await;
    assert!(
        matches!(err, Err(ActionError::IdentityChanged { .. })),
        "disappearance must abort as identity change: {err:?}"
    );
    assert_eq!(mock.action_calls(), 0);
}

#[tokio::test]
async fn expired_confirmation_aborts() {
    let (mock, engine) = mock_with(ContainerState::Running);
    let mut state = state_with(Mode::Monitor, true, ContainerState::Running);
    let changed = drive_confirm_flow(&mut state);
    let request = (*execute_effects(&changed)[0]).clone();
    // Guard refuses an already-expired confirmation outright.
    assert_eq!(
        ActionGuard::confirm(request.clone(), request.expires_at_ms),
        Err(ActionError::Expired)
    );
    // And execute re-checks expiry even with a minted guard.
    let guard = ActionGuard::confirm(request.clone(), state.now).expect("fresh at mint");
    let err = execute(engine.as_ref(), &guard, request.expires_at_ms).await;
    assert_eq!(err, Err(ActionError::Expired));
    assert_eq!(
        mock.calls("inspect_container"),
        0,
        "expired must not even inspect"
    );
    assert_eq!(mock.action_calls(), 0);
}

#[test]
fn tick_expires_open_confirmation() {
    let mut state = state_with(Mode::Monitor, true, ContainerState::Running);
    update(&mut state, shift_a());
    let changed = update(&mut state, key(KeyCode::Enter));
    assert!(state.pending_action.is_some());
    let _ = changed;
    // 31 s later (app clock): the dialog closes itself with an audit.
    let changed = update(&mut state, AppEvent::Tick(1_000 + 31_000));
    assert!(state.ui.overlay.is_none());
    assert!(state.pending_action.is_none());
    assert!(changed.effects.iter().any(|e| matches!(
        e,
        Effect::ActionAudit(o) if o.reason.as_deref() == Some("expired")
    )));
    assert!(execute_effects(&changed).is_empty());
}

#[tokio::test(start_paused = true)]
async fn restart_is_not_retried_on_timeout() {
    let (mock, engine) = mock_with(ContainerState::Running);
    mock.set_restart_hang(true);
    let mut state = state_with(Mode::Monitor, true, ContainerState::Running);
    // Drive to a Restart plan: menu default is Stop; Down -> Restart.
    update(&mut state, shift_a());
    update(&mut state, key(KeyCode::Down));
    update(&mut state, key(KeyCode::Enter));
    update(&mut state, key(KeyCode::Tab));
    let changed = update(&mut state, key(KeyCode::Enter));
    let request = (*execute_effects(&changed)[0]).clone();
    assert_eq!(request.kind, ActionKind::Restart);
    let guard = ActionGuard::confirm(request, state.now).expect("fresh");
    let err = execute(engine.as_ref(), &guard, state.now).await;
    assert_eq!(
        err,
        Err(ActionError::Engine(EngineError::Timeout)),
        "hung restart must surface as one timeout"
    );
    assert_eq!(
        mock.restart_call_ids().len(),
        1,
        "exactly one attempt — never retried"
    );
}

#[tokio::test]
async fn no_retry_on_500() {
    let (mock, engine) = mock_with(ContainerState::Running);
    mock.set_restart_result(Err(EngineError::Api {
        status: 500,
        message: "internal server error".into(),
    }));
    let mut state = state_with(Mode::Monitor, true, ContainerState::Running);
    update(&mut state, shift_a());
    update(&mut state, key(KeyCode::Down)); // -> Restart
    update(&mut state, key(KeyCode::Enter));
    update(&mut state, key(KeyCode::Tab));
    let changed = update(&mut state, key(KeyCode::Enter));
    let request = (*execute_effects(&changed)[0]).clone();
    let guard = ActionGuard::confirm(request.clone(), state.now).expect("fresh");
    let err = execute(engine.as_ref(), &guard, state.now).await;
    assert!(matches!(
        err,
        Err(ActionError::Engine(EngineError::Api { status: 500, .. }))
    ));
    assert_eq!(mock.restart_call_ids().len(), 1, "500 must not be retried");
    // Outcome buckets as Failed/engine_error for the audit log.
    let outcome = ActionOutcome::from_result(&request, "docker x".into(), err, state.now);
    assert_eq!(outcome.result.label(), "failed");
    assert_eq!(outcome.reason.as_deref(), Some("engine_error"));
}

#[tokio::test]
async fn engine_rejection_is_recorded_without_retry() {
    let (mock, engine) = mock_with(ContainerState::Exited);
    // Engine rejects the start (e.g. image gone): one attempt, Failed.
    mock.set_start_result(Err(EngineError::NotFound("no such image".into())));
    let mut state = state_with(Mode::Monitor, true, ContainerState::Exited);
    let changed = drive_confirm_flow(&mut state);
    let request = (*execute_effects(&changed)[0]).clone();
    assert_eq!(request.kind, ActionKind::Start, "exited defaults to start");
    let guard = ActionGuard::confirm(request.clone(), state.now).expect("fresh");
    let err = execute(engine.as_ref(), &guard, state.now).await;
    assert!(matches!(
        err,
        Err(ActionError::Engine(EngineError::NotFound(_)))
    ));
    assert_eq!(mock.calls("start_container"), 1);
    let outcome = ActionOutcome::from_result(&request, "podman x".into(), err, state.now);
    assert_eq!(outcome.result.label(), "failed");
    assert_eq!(outcome.reason.as_deref(), Some("not_found"));
    assert_eq!(outcome.state_before, ContainerState::Exited);
}

#[test]
fn demo_mode_cannot_execute_actions() {
    // Even with allow_actions forced true in Settings (bypassing the
    // CLI gate), demo's replay player makes actions unreachable.
    let mut state = state_with(Mode::Demo, true, ContainerState::Running);
    assert!(!dockpulse::app::update::actions::actions_allowed(&state));
    let changed = update(&mut state, shift_a());
    assert!(execute_effects(&changed).is_empty());
    assert!(state.pending_action.is_none());
    assert!(!matches!(state.ui.overlay, Some(Overlay::Actions { .. })));
}

#[test]
fn dialog_shows_exact_api_call() {
    let mut state = state_with(Mode::Monitor, true, ContainerState::Running);
    update(&mut state, shift_a());
    update(&mut state, key(KeyCode::Down)); // Restart
    update(&mut state, key(KeyCode::Enter));
    let request = state.pending_action.clone().expect("planned");
    assert_eq!(request.kind, ActionKind::Restart);
    assert_eq!(
        request.kind.api_call(&request.id),
        "POST /containers/a1b2c3d4e5f6/restart"
    );
    let lines = dockpulse::actions::confirm::dialog_lines(&request, &state.engine_label);
    let joined = lines.join("\n");
    for needle in [
        "db-cache",
        "a1b2c3d4e5f6",
        "postgres:15",
        "running",
        "POST /containers/a1b2c3d4e5f6/restart",
    ] {
        assert!(
            joined.contains(needle),
            "dialog missing {needle:?}:\n{joined}"
        );
    }
}

#[test]
fn read_only_flag_conflicts_with_allow_actions() {
    let bin = env!("CARGO_BIN_EXE_dockpulse");
    for args in [
        vec!["--read-only", "--allow-actions"],
        vec!["--allow-actions", "--read-only"],
        vec!["--engine", "bogus"],
    ] {
        let output = std::process::Command::new(bin)
            .args(&args)
            .stdin(std::process::Stdio::null())
            .output()
            .expect("run binary");
        assert_eq!(
            output.status.code(),
            Some(2),
            "{args:?} must exit 2, got {:?}: {}",
            output.status,
            String::from_utf8_lossy(&output.stderr)
        );
    }
    // The bare opt-in parses (no TTY in test env exits 2 for the TUI
    // requirement, but not with a clap conflict error).
    let output = std::process::Command::new(bin)
        .arg("--allow-actions")
        .stdin(std::process::Stdio::null())
        .output()
        .expect("run binary");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        !stderr.contains("cannot be used with") && !stderr.contains("conflict"),
        "--allow-actions alone must not conflict: {stderr}"
    );
}

#[test]
fn recording_action_line_roundtrips_and_old_kinds_still_parse() {
    use dockpulse::record::schema::{ActionBody, RecordEvent, parse_line, to_line};
    let body = ActionBody {
        action: "restart".into(),
        id12: "a1b2c3d4e5f6".into(),
        state_before: "running".into(),
        endpoint: "podman unix:///run/podman/podman.sock".into(),
        result: "rejected".into(),
        reason: Some("identity_changed".into()),
    };
    let line =
        to_line(7, 1234, &RecordEvent::Action(body.clone())).expect("action line serializes");
    assert!(line.contains("\"kind\":\"action\""), "{line}");
    let parsed = parse_line(&line).expect("new reader parses action");
    assert_eq!(parsed.event, RecordEvent::Action(body));
    assert_eq!(parsed.seq, 7);
    assert_eq!(parsed.t_ms, 1234);

    // An old (/1) reader meets `action` as an unknown kind: skipped
    // and counted, never fatal — that is the additive-schema contract.
    let old_kinds = [
        "header",
        "host_metric",
        "inventory",
        "container_stat",
        "lifecycle",
        "finding",
        "dropped",
        "log",
        "end",
    ];
    let kind_in_line = line
        .split("\"kind\":\"")
        .nth(1)
        .and_then(|s| s.split('"').next())
        .expect("kind field");
    assert!(
        !old_kinds.contains(&kind_in_line),
        "old readers must see action as unknown-kind (skipped), got {kind_in_line}"
    );
}
