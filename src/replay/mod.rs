//! Replay player over an in-memory script. Phase 06 replaces the script source
//! with recorded JSONL; the player and the update path stay the same.

pub mod player;

use crate::app::state::{ContainerRow, Finding, LogLine};
use crate::metrics::HostSample;

pub use player::{PlayState, Player, Speed, Step};

/// Everything the UI needs at one instant. Values are absolute, so applying the
/// latest snapshot is enough to show the correct state.
#[derive(Debug, Clone, PartialEq)]
pub struct Snapshot {
    pub host: HostSample,
    pub containers: Vec<ContainerRow>,
    /// Log lines emitted since the previous snapshot.
    pub logs: Vec<LogLine>,
    /// Open findings at this instant.
    pub findings: Vec<Finding>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ScriptEvent {
    pub t_ms: u64,
    pub snapshot: Snapshot,
}
