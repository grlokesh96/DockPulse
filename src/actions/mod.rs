//! Guarded lifecycle actions: the only path from the UI to a mutating
//! engine call (ADR-0012, SECURITY §9).
//!
//! Invariants, all enforced *here* — never by UI visibility alone:
//!
//! * Exactly three operations exist: start, stop, restart. There is
//!   no delete/prune/kill/exec/cp/build/pull and no generic mutation
//!   entry point anywhere in this module.
//! * A request can only be built by [`plan`], which rejects invalid
//!   transitions for the observed state before any dialog is shown.
//! * [`execute`] is the single dispatch: it re-checks confirmation
//!   expiry, re-inspects the container through the engine, and
//!   requires the identity *and* state to match the planned snapshot
//!   exactly. Any mismatch, disappearance, or engine failure aborts
//!   **before** a mutation request is sent.
//! * Exactly one mutation attempt is made — timeouts and 5xx are
//!   never retried, because a retried restart is a second restart.
//! * Demo/replay contexts never reach this module: the reducer gates
//!   on `allow_actions && replay.is_none()` before planning, and the
//!   runtime only spawns execution for live selections.

pub mod confirm;

use std::{fmt, time::Duration};

use crate::{
    app::state::{ContainerId, ContainerRow, ContainerState},
    clock::TickMs,
    engine::{Engine, EngineError, short_id},
};

/// How long a confirmation stays valid, in app-clock milliseconds.
pub const CONFIRMATION_TTL_MS: TickMs = 30_000;
/// Deadline for the re-inspection and for the single mutation call.
pub const ACTION_TIMEOUT: Duration = Duration::from_secs(10);

/// The three permitted lifecycle operations. Closed set on purpose.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ActionKind {
    Start,
    Stop,
    Restart,
}

impl ActionKind {
    /// All operations, in menu order.
    pub const ALL: [Self; 3] = [Self::Start, Self::Stop, Self::Restart];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Start => "start",
            Self::Stop => "stop",
            Self::Restart => "restart",
        }
    }

    /// The exact API call as shown in the confirmation dialog, e.g.
    /// `POST /containers/a1b2c3d4e5f6/restart`.
    pub fn api_call(self, id: &ContainerId) -> String {
        format!("POST /containers/{}/{}", short_id(id), self.label())
    }

    /// Whether the operation is valid from `state`. Paused containers
    /// accept stop/restart (the engine unpauses as part of stopping);
    /// transient states (starting/stopping/removing/restarting for
    /// start) never accept start.
    pub const fn allows(self, state: ContainerState) -> bool {
        match self {
            Self::Start => matches!(state, ContainerState::Created | ContainerState::Exited),
            Self::Stop | Self::Restart => matches!(
                state,
                ContainerState::Running | ContainerState::Paused | ContainerState::Restarting
            ),
        }
    }
}

/// A planned action: the exact target/operation the user is asked to
/// confirm, with the display snapshot taken at plan time and the
/// confirmation deadline. Nothing in here is trusted at execution
/// time — [`execute`] re-reads the truth from the engine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActionRequest {
    pub kind: ActionKind,
    pub id: ContainerId,
    /// Container display name at plan time (sanitized upstream).
    pub name: String,
    /// Image reference at plan time.
    pub image: String,
    /// State observed when the row was planned.
    pub observed_state: ContainerState,
    /// App-clock millisecond at which confirmation expires.
    pub expires_at_ms: TickMs,
}

impl ActionRequest {
    /// The display name, falling back to the short id for unnamed
    /// containers (engines allow empty names).
    pub fn name_or_id12(&self) -> String {
        if self.name.is_empty() {
            short_id(&self.id)
        } else {
            self.name.clone()
        }
    }

    /// True when `now_ms` is at or past the confirmation deadline.
    pub fn is_expired(&self, now_ms: TickMs) -> bool {
        now_ms >= self.expires_at_ms
    }
}

/// Why an action could not be planned or executed. Every variant is
/// a hard abort: no mutation request has been sent when one is
/// returned before dispatch, and exactly one was sent when the
/// engine itself reported the failure.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ActionError {
    /// The operation is not valid for the container's state.
    InvalidTransition {
        kind: ActionKind,
        state: ContainerState,
    },
    /// The container that exists now is not the container that was
    /// confirmed (different id, or its state moved since the dialog).
    IdentityChanged { reason: String },
    /// The confirmation outlived its 30 s window.
    Expired,
    /// The engine refused or the call failed (timeout included).
    Engine(EngineError),
}

impl ActionError {
    /// Stable short code for audit records and tests.
    pub const fn code(&self) -> &'static str {
        match self {
            Self::InvalidTransition { .. } => "invalid_transition",
            Self::IdentityChanged { .. } => "identity_changed",
            Self::Expired => "expired",
            Self::Engine(EngineError::Timeout) => "timeout",
            Self::Engine(EngineError::NotFound(_)) => "not_found",
            Self::Engine(EngineError::Forbidden(_)) => "forbidden",
            Self::Engine(EngineError::Unavailable(_)) => "unavailable",
            Self::Engine(EngineError::Api { .. }) => "engine_error",
            Self::Engine(EngineError::Incompatible(_)) => "incompatible",
            Self::Engine(EngineError::InvalidResponse(_)) => "invalid_response",
            Self::Engine(EngineError::Unsupported(_)) => "unsupported",
        }
    }

    /// Audit outcome bucket: guard rejections vs engine failures.
    pub const fn was_rejected(&self) -> bool {
        matches!(
            self,
            Self::InvalidTransition { .. } | Self::IdentityChanged { .. } | Self::Expired
        )
    }
}

impl fmt::Display for ActionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidTransition { kind, state } => write!(
                f,
                "cannot {} a container that is {}",
                kind.label(),
                state.label()
            ),
            Self::IdentityChanged { reason } => {
                write!(f, "container changed since confirmation: {reason}")
            }
            Self::Expired => write!(f, "action confirmation expired; nothing was done"),
            Self::Engine(error) => write!(f, "{error}"),
        }
    }
}

impl std::error::Error for ActionError {}

/// Plans an action against the row the user selected, at app time
/// `now_ms`. Rejects invalid transitions immediately — the dialog is
/// never shown for an operation the state cannot accept. The caller
/// (reducer) is responsible for the `--allow-actions` and
/// demo/replay gates; this function only validates the transition.
pub fn plan(
    kind: ActionKind,
    row: &ContainerRow,
    now_ms: TickMs,
) -> Result<ActionRequest, ActionError> {
    if !kind.allows(row.state) {
        return Err(ActionError::InvalidTransition {
            kind,
            state: row.state,
        });
    }
    Ok(ActionRequest {
        kind,
        id: row.id.clone(),
        name: row.name.to_string(),
        image: row.image.to_string(),
        observed_state: row.state,
        expires_at_ms: now_ms.saturating_add(CONFIRMATION_TTL_MS),
    })
}

/// A confirmed plan, ready for exactly one execution attempt. Minted
/// only by [`ActionGuard::confirm`]; the runtime converts the
/// reducer's confirmed request via this same check so an expired
/// dialog can never slip through on a stale frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActionGuard {
    request: ActionRequest,
}

impl ActionGuard {
    pub fn confirm(request: ActionRequest, now_ms: TickMs) -> Result<Self, ActionError> {
        if request.is_expired(now_ms) {
            return Err(ActionError::Expired);
        }
        Ok(Self { request })
    }

    pub fn request(&self) -> &ActionRequest {
        &self.request
    }
}

/// Successful execution receipt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActionDone {
    pub kind: ActionKind,
    pub id: ContainerId,
    pub at_ms: TickMs,
}

/// The outcome of one guarded execution, carried back to the reducer
/// as an event and onward to the recording audit log. Fields are the
/// minimum operational record: operation, target (id12 at write
/// time), state at plan time, the engine endpoint label, result
/// bucket, and a stable reason code — never credentials, env values,
/// or payloads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActionOutcome {
    pub kind: ActionKind,
    pub id: ContainerId,
    pub state_before: ContainerState,
    pub endpoint: String,
    pub result: ActionResultKind,
    pub reason: Option<String>,
    pub at_ms: TickMs,
}

/// Audit bucket for an [`ActionOutcome`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActionResultKind {
    /// The engine accepted the single mutation call.
    Done,
    /// The guard refused before any mutation request was sent
    /// (identity/state mismatch, expiry, invalid transition,
    /// user cancel).
    Rejected,
    /// The one mutation attempt itself failed (engine error,
    /// timeout, disappearance mid-call).
    Failed,
}

impl ActionResultKind {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Done => "done",
            Self::Rejected => "rejected",
            Self::Failed => "failed",
        }
    }
}

impl ActionOutcome {
    /// Builds the audit outcome for a terminal guard/engine result.
    pub fn from_result(
        request: &ActionRequest,
        endpoint: String,
        result: Result<ActionDone, ActionError>,
        at_ms: TickMs,
    ) -> Self {
        let (kind, reason) = match &result {
            Ok(_) => (ActionResultKind::Done, None),
            Err(error) if error.was_rejected() => {
                (ActionResultKind::Rejected, Some(error.code().to_owned()))
            }
            Err(error) => (ActionResultKind::Failed, Some(error.code().to_owned())),
        };
        Self {
            kind: request.kind,
            id: request.id.clone(),
            state_before: request.observed_state,
            endpoint,
            result: kind,
            reason,
            at_ms,
        }
    }

    /// Builds the audit outcome for a locally-terminal decision (user
    /// cancel, plan-time rejection) where no engine call was made.
    pub fn local_rejection(
        request: &ActionRequest,
        endpoint: String,
        reason: &str,
        at_ms: TickMs,
    ) -> Self {
        Self {
            kind: request.kind,
            id: request.id.clone(),
            state_before: request.observed_state,
            endpoint,
            result: ActionResultKind::Rejected,
            reason: Some(reason.to_owned()),
            at_ms,
        }
    }
}

/// Executes a confirmed action: expiry check, live re-inspection,
/// identity + state revalidation, then exactly one mutation call
/// bounded by [`ACTION_TIMEOUT`]. No retries, ever — a timeout after
/// the request was sent may mean the operation *did* happen.
///
/// `now_ms` is the app clock at execution time; the guard's deadline
/// is re-checked against it before the engine is touched.
pub async fn execute(
    engine: &dyn Engine,
    guard: &ActionGuard,
    now_ms: TickMs,
) -> Result<ActionDone, ActionError> {
    let request = guard.request();
    if request.is_expired(now_ms) {
        return Err(ActionError::Expired);
    }
    // Re-inspect immediately before mutating. The window between this
    // check and the POST is not atomic (the engine API offers no
    // compare-and-swap); this is the documented best-effort seam —
    // any observed drift aborts before the mutation is sent.
    let fresh = tokio::time::timeout(ACTION_TIMEOUT, engine.inspect_container(&request.id))
        .await
        .map_err(|_| ActionError::Engine(EngineError::Timeout))?
        .map_err(|error| match error {
            EngineError::NotFound(_) => ActionError::IdentityChanged {
                reason: "container no longer exists".to_owned(),
            },
            other => ActionError::Engine(other),
        })?;
    if fresh.id != request.id {
        return Err(ActionError::IdentityChanged {
            reason: format!(
                "engine returned {} for {}",
                short_id(&fresh.id),
                short_id(&request.id)
            ),
        });
    }
    if !request.kind.allows(fresh.state) {
        return Err(ActionError::InvalidTransition {
            kind: request.kind,
            state: fresh.state,
        });
    }
    if fresh.state != request.observed_state {
        return Err(ActionError::IdentityChanged {
            reason: format!(
                "state changed from {} to {} since confirmation",
                request.observed_state.label(),
                fresh.state.label()
            ),
        });
    }

    let call = match request.kind {
        ActionKind::Start => engine.start_container(&request.id),
        ActionKind::Stop => engine.stop_container(&request.id),
        ActionKind::Restart => engine.restart_container(&request.id),
    };
    tokio::time::timeout(ACTION_TIMEOUT, call)
        .await
        .map_err(|_| ActionError::Engine(EngineError::Timeout))?
        .map(|()| ActionDone {
            kind: request.kind,
            id: request.id.clone(),
            at_ms: now_ms,
        })
        .map_err(ActionError::Engine)
}
