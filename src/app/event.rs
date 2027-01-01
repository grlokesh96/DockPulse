//! Events the reducer accepts, and the result it reports.

use std::sync::Arc;

use crossterm::event::KeyEvent;

use crate::{
    clock::{TickMs, UnixMs},
    engine::{ContainerInfo, ContainerStatUpdate, EngineHealth, LifecycleEvent},
    logs::{LogBatch, LogEndReason, StreamKey},
    metrics::{HostSample, source::HostError},
};

#[derive(Debug, Clone, PartialEq)]
pub enum AppEvent {
    /// Periodic clock tick. Drives replay playback and notice expiry.
    Tick(TickMs),
    Input(KeyEvent),
    /// Mouse event (only produced when `--mouse` capture is enabled).
    Mouse(crossterm::event::MouseEvent),
    Resize(u16, u16),
    /// Ctrl+C from the signal handler, or an orderly stop request.
    Shutdown,
    /// One derived host sample from the background collector.
    HostSample(Arc<HostSample>),
    /// A collector refresh failed; previous values stay and go stale.
    HostError(HostError),
    /// Engine connection-health snapshot changed (connect/reconnect/backoff).
    EngineHealth(EngineHealth),
    /// Full container inventory for one connection epoch. `now_unix_ms` lets
    /// the reducer compute uptimes against `started_at` stamps.
    EngineInventory {
        epoch: u32,
        containers: Vec<ContainerInfo>,
        now_unix_ms: UnixMs,
    },
    /// Derived stats updates for one epoch, sampled at app tick `at_ms`.
    EngineStats {
        epoch: u32,
        at_ms: TickMs,
        updates: Vec<ContainerStatUpdate>,
    },
    /// Lifecycle transitions observed in one poll window.
    EngineEvents {
        epoch: u32,
        events: Vec<LifecycleEvent>,
    },
    /// Sanitized log lines from the stream task (generation-tagged).
    LogBatch(LogBatch),
    /// A log stream ended (exactly one per key; see `logs::stream`).
    LogStreamEnded {
        key: StreamKey,
        reason: LogEndReason,
    },
    /// A finding carried by a recording, ingested during offline replay
    /// (INCIDENT-REPLAY §4). Live mode never produces this event; the
    /// recorder instead observes derived findings through the state.
    Finding(crate::diag::Finding),
    /// Terminal outcome of one guarded lifecycle action, produced by
    /// the runtime executor (never by replay/demo paths). The reducer
    /// turns it into a notice and an audit effect.
    ActionResult(crate::actions::ActionOutcome),
}

/// Side effects the reducer requests; executed by the runtime after
/// `update` returns, never inside it (the reducer stays I/O-free).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Effect {
    StartLogs(StreamKey),
    StopLogs(StreamKey),
    /// Run one confirmed guarded action (re-inspect + exactly one
    /// mutation call) on a background task; the runtime answers with
    /// `AppEvent::ActionResult`. Only ever emitted by the reducer
    /// after `--allow-actions`, a live (non-replay) context, and an
    /// unexpired confirmation.
    ExecuteAction(crate::actions::ActionRequest),
    /// Append one audit record for a terminal action decision
    /// (done / rejected / failed) to the active recording, if any.
    ActionAudit(crate::actions::ActionOutcome),
}

/// Whether the reducer changed anything the user can see, plus effects for
/// the runtime to execute after the update (log stream start/stop).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Changed {
    pub redraw: bool,
    pub effects: Vec<Effect>,
}

impl Changed {
    pub const NONE: Self = Self {
        redraw: false,
        effects: Vec::new(),
    };
    pub const REDRAW: Self = Self {
        redraw: true,
        effects: Vec::new(),
    };

    pub fn with_effects(redraw: bool, effects: Vec<Effect>) -> Self {
        Self { redraw, effects }
    }
}
