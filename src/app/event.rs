//! Events the reducer accepts, and the result it reports.

use std::sync::Arc;

use crossterm::event::KeyEvent;

use crate::{
    clock::{TickMs, UnixMs},
    engine::{ContainerInfo, ContainerStatUpdate, EngineHealth, LifecycleEvent},
    metrics::{HostSample, source::HostError},
};

#[derive(Debug, Clone, PartialEq)]
pub enum AppEvent {
    /// Periodic clock tick. Drives replay playback and notice expiry.
    Tick(TickMs),
    Input(KeyEvent),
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
}

/// Whether the reducer changed anything the user can see.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Changed {
    pub redraw: bool,
}

impl Changed {
    pub const NONE: Self = Self { redraw: false };
    pub const REDRAW: Self = Self { redraw: true };
}
