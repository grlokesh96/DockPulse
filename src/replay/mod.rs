//! Deterministic offline replay: a bounded reader/index over
//! `dockpulse.record/1` files plus the playback state machine
//! (ADR-0010). The embedded demo is the same machinery fed from an
//! in-memory `Vec<RecordEnvelope>`.

pub mod player;
pub mod reader;

pub use player::{Advance, PlayState, Player, Speed};
pub use reader::{IncidentRef, IndexEntry, Reader, ReplayError, SeqGap};
