//! Guarded-actions reducers: open menu, plan, confirm, cancel, and
//! apply execution results.
//!
//! This is the *only* reducer path that can emit
//! `Effect::ExecuteAction`, and it is gated three ways before
//! planning: `--allow-actions` must be set for this invocation, the
//! session must be live (no replay/demo player attached), and the
//! chosen operation must be a valid transition from the selected
//! row's current state. The runtime executor re-validates expiry,
//! identity, and state against a fresh engine inspection before any
//! mutation is sent (see `crate::actions`).

use crate::{
    actions::{ActionKind, ActionOutcome, ActionRequest, ActionResultKind, plan},
    app::{
        event::{Changed, Effect},
        state::{AppState, Overlay, Severity},
    },
    engine::short_id,
    ui::keys::Action,
};

/// Whether guarded actions may even be *planned* in this session.
/// Demo and replay always carry a player, so this is false there by
/// construction — and the CLI additionally forces `allow_actions`
/// off outside live monitor/record modes.
pub fn actions_allowed(state: &AppState) -> bool {
    state.allow_actions && state.replay.is_none()
}

/// `A` pressed: open the actions menu for the selected container.
pub fn open_actions(state: &mut AppState) -> Changed {
    if !actions_allowed(state) {
        state.notify(
            "actions are disabled: pass --allow-actions in live monitor mode",
            Severity::Warn,
        );
        return Changed::REDRAW;
    }
    let Some(row) = state.containers.selected() else {
        state.notify("no container selected", Severity::Warn);
        return Changed::REDRAW;
    };
    let cursor = default_cursor(row.state);
    state.ui.overlay = Some(Overlay::Actions { cursor });
    Changed::REDRAW
}

/// Menu cursor starts on the first operation valid for the state
/// (running → stop, exited/created → start).
fn default_cursor(state: crate::app::state::ContainerState) -> u8 {
    ActionKind::ALL
        .iter()
        .position(|kind| kind.allows(state))
        .map_or(0, |i| i as u8)
}

/// Cursor movement inside the actions menu.
pub fn actions_nav(state: &mut AppState, action: Action) -> Changed {
    let Some(Overlay::Actions { cursor }) = state.ui.overlay else {
        return Changed::NONE;
    };
    let next = match action {
        Action::Down | Action::PageDown => cursor.saturating_add(1).min(2),
        Action::Up | Action::PageUp => cursor.saturating_sub(1),
        Action::Top => 0,
        Action::Bottom => 2,
        _ => cursor,
    };
    state.ui.overlay = Some(Overlay::Actions { cursor: next });
    Changed::REDRAW
}

/// Enter in the menu: plan the chosen operation for the selected
/// row. Invalid transitions explain themselves and keep the menu
/// open; a valid plan opens the confirmation dialog (Cancel focused).
pub fn choose_action(state: &mut AppState) -> Changed {
    let Some(Overlay::Actions { cursor }) = state.ui.overlay else {
        return Changed::NONE;
    };
    let kind = ActionKind::ALL[(cursor as usize).min(2)];
    let Some(row) = state.containers.selected() else {
        state.notify("the selected container is gone", Severity::Warn);
        return Changed::REDRAW;
    };
    // Clone the row facts plan needs so the borrow ends before the
    // state mutation below.
    let row = row.clone();
    match plan(kind, &row, state.now) {
        Ok(request) => {
            state.pending_action = Some(request);
            state.ui.overlay = Some(Overlay::ConfirmAction {
                focus_confirm: false,
            });
            Changed::REDRAW
        }
        Err(error) => {
            state.notify(error.to_string(), Severity::Warn);
            Changed::REDRAW
        }
    }
}

/// Toggle which dialog button is focused (Tab/arrows/left/right).
/// `Top` forces Cancel, `Bottom` forces Confirm — focus can only
/// reach Confirm deliberately.
pub fn confirm_nav(state: &mut AppState, action: Action) -> Changed {
    let Some(Overlay::ConfirmAction { focus_confirm }) = state.ui.overlay else {
        return Changed::NONE;
    };
    let next = match action {
        Action::Top => false,
        Action::Bottom => true,
        _ => !focus_confirm,
    };
    state.ui.overlay = Some(Overlay::ConfirmAction {
        focus_confirm: next,
    });
    Changed::REDRAW
}

/// Enter in the confirmation dialog. With Cancel focused (the
/// default) this cancels — no request reaches the engine. With
/// Confirm focused it re-checks expiry at this instant and emits
/// the single `ExecuteAction` effect; the executor re-inspects and
/// re-validates before mutating.
pub fn confirm_activate(state: &mut AppState) -> Changed {
    let Some(Overlay::ConfirmAction { focus_confirm }) = state.ui.overlay else {
        return Changed::NONE;
    };
    let Some(request) = state.pending_action.take() else {
        state.ui.overlay = None;
        return Changed::REDRAW;
    };
    state.ui.overlay = None;
    if !focus_confirm {
        return cancel_effects(state, request, "cancelled", "action cancelled");
    }
    if request.is_expired(state.now) {
        return cancel_effects(
            state,
            request,
            "expired",
            "action confirmation expired; nothing was done",
        );
    }
    let outcome_note = format!(
        "invoking {} on {} ({})…",
        request.kind.label(),
        request.name_or_id12(),
        short_id(&request.id)
    );
    state.notify(outcome_note, Severity::Info);
    Changed {
        redraw: true,
        effects: vec![Effect::ExecuteAction(request)],
    }
}

/// Shared cancel path: close the dialog, audit the rejection, tell
/// the user. Used for Esc/q and tick expiry.
fn cancel_effects(
    state: &mut AppState,
    request: ActionRequest,
    reason: &str,
    notice: &str,
) -> Changed {
    let outcome =
        ActionOutcome::local_rejection(&request, state.engine_label.clone(), reason, state.now);
    state.notify(notice.to_owned(), Severity::Warn);
    Changed {
        redraw: true,
        effects: vec![Effect::ActionAudit(outcome)],
    }
}

/// Esc/q while the confirmation dialog is open: cancel with audit.
pub fn cancel_pending(state: &mut AppState, reason: &str, notice: &str) -> Changed {
    let Some(request) = state.pending_action.take() else {
        state.ui.overlay = None;
        return Changed::REDRAW;
    };
    state.ui.overlay = None;
    cancel_effects(state, request, reason, notice)
}

/// Tick-time expiry sweep: an open confirmation whose 30 s window
/// has passed is closed and audited exactly like a cancel. Returns
/// the effects to merge into the tick's `Changed`.
pub fn expire_stale_confirmation(state: &mut AppState) -> Vec<Effect> {
    if matches!(state.ui.overlay, Some(Overlay::ConfirmAction { .. }))
        && state
            .pending_action
            .as_ref()
            .is_some_and(|request| request.is_expired(state.now))
    {
        let changed = cancel_pending(
            state,
            "expired",
            "action confirmation expired; nothing was done",
        );
        return changed.effects;
    }
    Vec::new()
}

/// The executor's answer: notice + audit effect. Recording happens
/// in the runtime (`Effect::ActionAudit`), keeping this reducer
/// I/O-free.
pub fn apply_action_result(state: &mut AppState, outcome: ActionOutcome) -> Changed {
    let id12 = short_id(&outcome.id);
    let verb = outcome.kind.label();
    let (text, severity) = match outcome.result {
        ActionResultKind::Done => (
            format!("{verb} succeeded for container {id12}"),
            Severity::Ok,
        ),
        ActionResultKind::Rejected => (
            format!(
                "action rejected: {}",
                reason_phrase(outcome.reason.as_deref())
            ),
            Severity::Warn,
        ),
        ActionResultKind::Failed => (
            format!(
                "action failed: {}",
                reason_phrase(outcome.reason.as_deref())
            ),
            Severity::Crit,
        ),
    };
    state.notify(text, severity);
    Changed {
        redraw: true,
        effects: vec![Effect::ActionAudit(outcome)],
    }
}

/// Human phrasing for the stable audit reason codes.
fn reason_phrase(code: Option<&str>) -> String {
    match code {
        Some("cancelled") => "cancelled before confirmation".to_owned(),
        Some("expired") => "confirmation expired".to_owned(),
        Some("identity_changed") => "container changed since confirmation".to_owned(),
        Some("invalid_transition") => "operation not valid for current state".to_owned(),
        Some("timeout") => "engine timed out".to_owned(),
        Some("not_found") => "container not found".to_owned(),
        Some("forbidden") => "permission denied by the engine".to_owned(),
        Some("unavailable") => "engine unavailable".to_owned(),
        Some("engine_error") => "engine reported an error".to_owned(),
        Some("incompatible") => "engine incompatible".to_owned(),
        Some("invalid_response") => "malformed engine response".to_owned(),
        Some("unsupported") => "not supported by this engine".to_owned(),
        _ => "unknown reason".to_owned(),
    }
}
