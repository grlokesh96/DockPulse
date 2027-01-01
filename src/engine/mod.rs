//! Engine abstraction and domain types.
//!
//! One trait, plain DockPulse types across the boundary. The Docker adapter
//! (`engine::docker`) is the only module that names Bollard types; everything
//! here is engine-agnostic so the collector, reducer, and UI never see them.
//! All daemon-derived values are untrusted input: ids are validated, strings
//! are length-bounded here and sanitized again by the reducer, and numeric
//! counters are treated as hostile until derivation proves otherwise.

pub mod discovery;
pub mod docker;
pub mod dto;
pub mod endpoint;
pub mod health;
pub mod mock;
pub mod podman;
pub mod stats;

use std::{
    fmt,
    future::Future,
    pin::Pin,
    sync::Arc,
};

use crate::{
    app::state::{ContainerId, ContainerState, Health},
    clock::{TickMs, UnixMs},
};

/// A boxed, object-safe engine future. The trait stays dyn-compatible so the
/// collector can hold `Arc<dyn Engine>` and tests can swap engines freely.
pub type EngineFuture<'a, T> =
    Pin<Box<dyn Future<Output = Result<T, EngineError>> + Send + 'a>>;

/// Container engine. Monitoring is read-only by default: the three
/// lifecycle methods at the bottom exist only behind the guarded
/// action flow (`crate::actions`), default to `Unsupported`, and are
/// unreachable without `--allow-actions` plus confirmation. No
/// create/delete/prune/kill/exec/cp/build/pull operations exist on
/// this trait, by design (ADR-0012).
pub trait Engine: Send + Sync {
    /// Liveness probe plus version negotiation (`/_ping` then `/version`).
    fn ping(&self) -> EngineFuture<'_, EngineInfo>;

    /// Every container the engine knows, including stopped ones. Callers cap
    /// and reconcile the result; implementations must not stream unboundedly.
    fn list_containers(&self) -> EngineFuture<'_, Vec<ContainerInfo>>;

    /// One container by id. `NotFound` when the container disappeared.
    fn inspect_container<'a>(
        &'a self,
        id: &'a ContainerId,
    ) -> EngineFuture<'a, ContainerInfo>;

    /// One-shot raw counters for a container (no streaming socket held open).
    fn stats_once<'a>(
        &'a self,
        id: &'a ContainerId,
    ) -> EngineFuture<'a, ContainerStatsRaw>;

    /// Container lifecycle events in `(since_unix_ms, until_unix_ms]`.
    /// Poll-based by design: the collector asks with a short window each
    /// cycle instead of holding a permanent `/events` stream open.
    fn events_since(
        &self,
        since_unix_ms: Option<UnixMs>,
        until_unix_ms: UnixMs,
    ) -> EngineFuture<'_, Vec<LifecycleEvent>>;

    /// Follow a container's logs: the last `tail` lines first, then live.
    /// Chunks are raw payload bytes (multiplexing already removed by the
    /// adapter); line reassembly, decoding, and sanitization belong to the
    /// log stream task (`logs::stream`). The default impl is an empty
    /// stream so test doubles stay valid without log support.
    fn logs_stream<'a>(&'a self, id: &'a ContainerId, tail: usize) -> LogStream<'a> {
        let _ = (id, tail);
        Box::pin(futures_util::stream::empty())
    }

    /// Starts a stopped container (`POST /containers/{id}/start`).
    /// Default: unsupported. Only the guarded action flow may call
    /// the real implementations (see `crate::actions`); this default
    /// means no engine can ever mutate state by oversight.
    fn start_container<'a>(&'a self, _id: &'a ContainerId) -> EngineFuture<'a, ()> {
        Box::pin(std::future::ready(Err(EngineError::Unsupported(
            "start is not available on this engine".into(),
        ))))
    }

    /// Stops a container (`POST /containers/{id}/stop`).
    fn stop_container<'a>(&'a self, _id: &'a ContainerId) -> EngineFuture<'a, ()> {
        Box::pin(std::future::ready(Err(EngineError::Unsupported(
            "stop is not available on this engine".into(),
        ))))
    }

    /// Restarts a container (`POST /containers/{id}/restart`).
    fn restart_container<'a>(&'a self, _id: &'a ContainerId) -> EngineFuture<'a, ()> {
        Box::pin(std::future::ready(Err(EngineError::Unsupported(
            "restart is not available on this engine".into(),
        ))))
    }
}

/// Which output a log chunk came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogStreamKind {
    Stdout,
    Stderr,
}

/// One raw chunk of log payload. Bytes may split lines (and UTF-8
/// sequences) arbitrarily; reassembly is the consumer's job.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogFeedChunk {
    pub kind: LogStreamKind,
    pub bytes: Vec<u8>,
}

/// A boxed, object-safe log stream.
pub type LogStream<'a> =
    std::pin::Pin<Box<dyn futures_util::stream::Stream<Item = Result<LogFeedChunk, EngineError>> + Send + 'a>>;

/// Why an engine call failed. Messages are operator-safe by construction:
/// they never contain socket paths, credentials, environment values, or raw
/// daemon payloads (status codes only).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EngineError {
    /// The engine could not be reached (socket missing, connection refused,
    /// transport interrupted). Safe to retry with backoff.
    Unavailable(String),
    /// Access denied (socket permissions / HTTP 401/403). Retried slowly;
    /// the message carries remediation that never suggests privilege escalation.
    Forbidden(String),
    /// The named container no longer exists. Per-container: global health is
    /// unaffected.
    NotFound(String),
    /// The request exceeded its deadline.
    Timeout,
    /// The daemon answered with an HTTP error status.
    Api { status: u16, message: String },
    /// The daemon/endpoint is present but not usable by this client
    /// (unsupported API version, unsupported endpoint scheme/platform).
    Incompatible(String),
    /// The daemon response could not be interpreted (malformed payload).
    InvalidResponse(String),
    /// The operation is not available on this engine (e.g. a lifecycle
    /// action on an engine without action support).
    Unsupported(String),
}

impl EngineError {
    /// True for failures that say something about the connection itself.
    /// `NotFound` and per-container `InvalidResponse` never degrade health.
    pub fn is_connection_failure(&self) -> bool {
        match self {
            Self::Unavailable(_) | Self::Forbidden(_) | Self::Timeout | Self::Incompatible(_) => {
                true
            }
            Self::Api { status, .. } => *status == 0 || *status >= 500 || *status == 401 || *status == 403,
            Self::NotFound(_) | Self::InvalidResponse(_) | Self::Unsupported(_) => false,
        }
    }

    /// One-line, sanitized summary safe to show in the UI.
    pub fn user_message(&self) -> String {
        match self {
            Self::Unavailable(msg) => format!("engine unavailable: {msg}"),
            Self::Forbidden(msg) => format!(
                "engine access forbidden: {msg} (check the socket group or a rootless socket path)"
            ),
            Self::NotFound(msg) => format!("container not found: {msg}"),
            Self::Timeout => "engine request timed out".to_owned(),
            Self::Api { status, message } => {
                format!("engine API error (HTTP {status}): {message}")
            }
            Self::Incompatible(msg) => format!("engine incompatible: {msg}"),
            Self::InvalidResponse(msg) => format!("malformed engine response: {msg}"),
            Self::Unsupported(msg) => format!("not supported by this engine: {msg}"),
        }
    }
}

impl fmt::Display for EngineError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.user_message())
    }
}

impl std::error::Error for EngineError {}

/// Negotiated engine identity from `ping`/`version`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EngineInfo {
    pub server_version: Option<String>,
    pub api_version: Option<String>,
    pub os_type: Option<String>,
    /// True when the daemon identified itself as Podman (compat
    /// `Components` entry or a libpod version field).
    pub is_podman: bool,
}

/// Explicit connection state shown in the dashboard. `Degraded` means the
/// connection exists but recent requests failed; data stays visible, stale.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ConnectionState {
    /// No engine will be contacted (demo mode / engine disabled).
    #[default]
    Disabled,
    Connecting,
    Connected,
    Degraded,
    Reconnecting,
    Disconnected,
    Error,
    Incompatible,
}

impl ConnectionState {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Disabled => "disabled",
            Self::Connecting => "connecting",
            Self::Connected => "connected",
            Self::Degraded => "degraded",
            Self::Reconnecting => "reconnecting",
            Self::Disconnected => "disconnected",
            Self::Error => "error",
            Self::Incompatible => "incompatible",
        }
    }

    pub const fn is_connected(self) -> bool {
        matches!(self, Self::Connected | Self::Degraded)
    }
}

/// Immutable connection snapshot the reducer stores. Produced only by
/// `engine::health` (machine) or the collector's initial state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EngineHealth {
    pub state: ConnectionState,
    pub epoch: u32,
    pub last_success_ms: Option<TickMs>,
    pub consecutive_failures: u32,
    /// Delay before the next probe, when backing off.
    pub retry_after_ms: Option<u64>,
    /// Operator-safe summary of the last failure (already generic text).
    pub message: Option<String>,
}

impl EngineHealth {
    pub fn disabled() -> Self {
        Self::new(ConnectionState::Disabled, 0)
    }

    pub fn connecting() -> Self {
        Self::new(ConnectionState::Connecting, 0)
    }

    pub fn new(state: ConnectionState, epoch: u32) -> Self {
        Self {
            state,
            epoch,
            last_success_ms: None,
            consecutive_failures: 0,
            retry_after_ms: None,
            message: None,
        }
    }
}

impl Default for EngineHealth {
    fn default() -> Self {
        Self::disabled()
    }
}

/// Validates a daemon-supplied container id: 4..=64 hex chars, normalized to
/// lowercase. Anything else is treated as malformed and skipped, never used
/// as a map key or request path segment.
pub fn validate_container_id(raw: &str) -> Option<ContainerId> {
    let raw = raw.trim();
    if !(4..=64).contains(&raw.len()) {
        return None;
    }
    if !raw.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    Some(ContainerId::new(&raw.to_ascii_lowercase()))
}

/// First 12 characters of an id (Docker's conventional short id).
pub fn short_id(id: &ContainerId) -> String {
    id.0.chars().take(12).collect()
}

fn bounded_text(value: &str, cap: usize) -> String {
    value.chars().take(cap).collect()
}

/// Strips Docker's leading `/` from container names and bounds the length.
/// Control/bidi characters are neutralised later by the reducer sanitizer.
pub fn clean_name(raw: &str) -> String {
    bounded_text(raw.trim().trim_start_matches('/'), 128)
}

pub fn clean_image(raw: &str) -> String {
    bounded_text(raw.trim(), 256)
}

/// Parses a Docker lifecycle state string. Unknown values become
/// `ContainerState::Unknown` instead of failing the whole inventory.
pub fn parse_container_state(raw: &str) -> ContainerState {
    match raw.trim().to_ascii_lowercase().as_str() {
        "created" => ContainerState::Created,
        "starting" => ContainerState::Starting,
        "running" => ContainerState::Running,
        "paused" => ContainerState::Paused,
        "restarting" => ContainerState::Restarting,
        "stopping" => ContainerState::Stopping,
        "exited" | "stopped" => ContainerState::Exited,
        "dead" => ContainerState::Dead,
        "removing" => ContainerState::Removing,
        _ => ContainerState::Unknown,
    }
}

/// Maps a Docker-API `State.Status` string (also used by the Podman
/// compat API, which mirrors the same vocabulary). Podman's libpod
/// `State` strings (`"configured"`, `"paused"`, …) are mapped by
/// `engine::podman` before deferring here.
pub fn parse_docker_state(raw: &str) -> ContainerState {
    parse_container_state(raw)
}

/// Parses a Docker health string. Missing/empty/unrecognised means the
/// engine gave us no usable evidence: `Unavailable`, never `Unhealthy`.
pub fn parse_health(raw: Option<&str>) -> Health {
    match raw.map(str::trim) {
        Some("none") => Health::None,
        Some("starting") => Health::Starting,
        Some("healthy") => Health::Healthy,
        Some("unhealthy") => Health::Unhealthy,
        _ => Health::Unavailable,
    }
}

/// Parses an RFC3339 timestamp (`2026-01-01T12:00:00.123456789Z` or with a
/// `±HH:MM` offset) into Unix milliseconds. The Go zero time and any
/// malformed value become `None`. No date library: days-from-civil only.
pub fn parse_rfc3339_ms(raw: &str) -> Option<UnixMs> {
    let raw = raw.trim();
    if raw.is_empty() || raw.starts_with("0001-01-01T00:00:00") {
        return None;
    }
    let bytes = raw.as_bytes();
    if bytes.len() < 19 || bytes[4] != b'-' || bytes[7] != b'-' || bytes[10] != b'T' {
        return None;
    }
    let num = |range: std::ops::Range<usize>| -> Option<i64> {
        raw.get(range)?.parse().ok()
    };
    let year: i64 = num(0..4)?;
    let month: i64 = num(5..7)?;
    let day: i64 = num(8..10)?;
    let hour: i64 = num(11..13)?;
    let minute: i64 = num(14..16)?;
    let second: i64 = num(17..19)?;
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) || hour > 23 || minute > 59 || second > 60 {
        return None;
    }
    // Fractional seconds (any precision; truncated to milliseconds).
    let mut rest = &raw[19..];
    let mut millis: i64 = 0;
    if let Some(stripped) = rest.strip_prefix('.') {
        let digits: String = stripped.chars().take_while(char::is_ascii_digit).collect();
        if digits.is_empty() {
            return None;
        }
        let padded = format!("{digits:0<3}");
        millis = padded[..3].parse().ok()?;
        rest = &stripped[digits.len()..];
    }
    // Zone: Z or ±HH:MM (also tolerates ±HHMM / ±HH).
    let offset_ms: i64 = if rest == "Z" || rest == "z" {
        0
    } else if let Some(tail) = rest.strip_prefix('+').or_else(|| rest.strip_prefix('-')) {
        let sign: i64 = if rest.starts_with('-') { -1 } else { 1 };
        let cleaned = tail.replace(':', "");
        if cleaned.len() < 2 || !cleaned.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let oh: i64 = cleaned[..2].parse().ok()?;
        let om: i64 = if cleaned.len() >= 4 {
            cleaned[2..4].parse().ok()?
        } else {
            0
        };
        sign * (oh * 3_600_000 + om * 60_000)
    } else {
        return None;
    };
    let days = days_from_civil(year, month as u32, day as u32);
    let local_ms = (((days * 24 + hour) * 60 + minute) * 60 + second) * 1_000 + millis;
    let unix = local_ms.checked_sub(offset_ms)?;
    u64::try_from(unix).ok().filter(|v| *v > 0)
}

/// Days since 1970-01-01 for a proleptic Gregorian date (Hinnant's algorithm).
fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = if month > 2 {
        i64::from(month - 3)
    } else {
        i64::from(month + 9)
    };
    let doy = (153 * mp + 2) / 5 + i64::from(day) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// Formats Unix milliseconds as `YYYY-MM-DD HH:MM:SS` (UTC). Returns `-` for
/// zero (unreported). Used for lifecycle timestamps in the details panel.
pub fn format_unix_ms(ms: Option<UnixMs>) -> String {
    let Some(ms) = ms.filter(|v| *v > 0) else {
        return "-".to_owned();
    };
    let secs = (ms / 1_000) as i64;
    let days = secs.div_euclid(86_400);
    let tod = secs.rem_euclid(86_400);
    let (year, month, day) = civil_from_days(days);
    format!(
        "{year:04}-{month:02}-{day:02} {:02}:{:02}:{:02}",
        tod / 3600,
        (tod % 3600) / 60,
        tod % 60
    )
}

/// Inverse of `days_from_civil`.
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if month <= 2 { y + 1 } else { y }, month, day)
}

/// One container as the engine sees it. `list_containers` fills the summary
/// fields; `inspect_container` additionally fills lifecycle detail. Unknown
/// values stay `None`/empty — never invented.
#[derive(Debug, Clone, PartialEq)]
pub struct ContainerInfo {
    pub id: ContainerId,
    pub name: Arc<str>,
    pub image: Arc<str>,
    pub state: ContainerState,
    pub health: Health,
    /// Engine status text, e.g. `Up 2 hours (healthy)`.
    pub status: Arc<str>,
    pub created_at_ms: Option<UnixMs>,
    pub started_at_ms: Option<UnixMs>,
    pub finished_at_ms: Option<UnixMs>,
    pub restart_count: u32,
    pub exit_code: Option<i32>,
    pub oom_killed: bool,
    /// Configured memory limit from inspect (`0`/absent = unlimited/unknown).
    pub mem_limit: Option<u64>,
    /// Bounded port summaries (`2375->2375/tcp`), from list only.
    pub ports: Vec<String>,
    /// Compose project label, when present (never other labels).
    pub compose_project: Option<String>,
}

impl Default for ContainerInfo {
    fn default() -> Self {
        Self {
            id: ContainerId::new(""),
            name: Arc::from(""),
            image: Arc::from(""),
            state: ContainerState::default(),
            health: Health::Unavailable,
            status: Arc::from(""),
            created_at_ms: None,
            started_at_ms: None,
            finished_at_ms: None,
            restart_count: 0,
            exit_code: None,
            oom_killed: false,
            mem_limit: None,
            ports: Vec::new(),
            compose_project: None,
        }
    }
}

impl ContainerInfo {
    /// Age of the current run in milliseconds, when both stamps are known.
    pub fn uptime_ms(&self, now_unix_ms: UnixMs) -> Option<u64> {
        let started = self.started_at_ms?;
        if self.state.wants_stats() || self.state == ContainerState::Paused {
            Some(now_unix_ms.saturating_sub(started))
        } else {
            None
        }
    }
}

/// One lifecycle transition from the engine event stream.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LifecycleEvent {
    pub epoch: u32,
    pub id: ContainerId,
    pub action: LifecycleAction,
    pub exit_code: Option<i32>,
    /// Copied verbatim from an `oom` event / attribute; never inferred from
    /// an exit code (137 alone does not prove an OOM kill).
    pub oom_killed: bool,
    pub at_unix_ms: Option<UnixMs>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LifecycleAction {
    Created,
    Started,
    Died,
    OomKilled,
    Paused,
    Unpaused,
    Restarting,
    Stopped,
    Killed,
    Destroyed,
    HealthHealthy,
    HealthUnhealthy,
    HealthStarting,
    Other,
}

impl LifecycleAction {
    pub fn parse(raw: &str) -> Self {
        match raw.trim() {
            "create" => Self::Created,
            "start" => Self::Started,
            "die" => Self::Died,
            "oom" => Self::OomKilled,
            "pause" => Self::Paused,
            "unpause" => Self::Unpaused,
            "restart" => Self::Restarting,
            "stop" => Self::Stopped,
            "kill" => Self::Killed,
            "destroy" => Self::Destroyed,
            "health_status: healthy" => Self::HealthHealthy,
            "health_status: unhealthy" => Self::HealthUnhealthy,
            "health_status: starting" => Self::HealthStarting,
            _ => Self::Other,
        }
    }

    /// Whether this transition warrants an inspect on the next inventory.
    pub const fn needs_inspect(self) -> bool {
        matches!(
            self,
            Self::Died
                | Self::OomKilled
                | Self::Started
                | Self::Restarting
                | Self::Destroyed
                | Self::HealthHealthy
                | Self::HealthUnhealthy
        )
    }
}

/// One network interface's cumulative counters (raw, unvalidated).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct NetworkCounters {
    pub name: Arc<str>,
    pub rx_bytes: Option<u64>,
    pub tx_bytes: Option<u64>,
    pub rx_packets: Option<u64>,
    pub tx_packets: Option<u64>,
}

/// Raw one-shot stats exactly as reported. All derivation lives in
/// `engine::stats`; `None` means the daemon did not report the counter.
#[derive(Debug, Clone, PartialEq)]
pub struct ContainerStatsRaw {
    pub id: ContainerId,
    /// Daemon `read` timestamp (Unix ms), or 0 when unparseable. Derivation
    /// uses the collector's sample tick, not this wall-clock value.
    pub read_at_unix_ms: UnixMs,
    pub cpu_total_ns: Option<u64>,
    pub system_ns: Option<u64>,
    pub online_cpus: Option<u32>,
    pub mem_usage: Option<u64>,
    /// Cache-like bytes to subtract (cgroup v1 `cache`, v2 `inactive_file`).
    pub mem_cache: Option<u64>,
    pub mem_limit_raw: Option<u64>,
    /// True when no cache figure was reported (usage kept verbatim).
    pub mem_partial: bool,
    pub networks: Vec<NetworkCounters>,
    pub blk_read_bytes: Option<u64>,
    pub blk_write_bytes: Option<u64>,
    pub blk_read_ops: Option<u64>,
    pub blk_write_ops: Option<u64>,
}

/// One derived stats update crossing into the reducer.
#[derive(Debug, Clone, PartialEq)]
pub struct ContainerStatUpdate {
    pub id: ContainerId,
    pub metrics: stats::ContainerMetrics,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn engine_error_forbidden_carries_remediation() {
        let err = EngineError::Forbidden("permission denied".into());
        let text = err.to_string();
        assert!(text.contains("socket group"), "{text}");
        assert!(text.contains("rootless"), "{text}");
        assert!(err.is_connection_failure());
    }

    #[test]
    fn container_id_validation_rejects_non_hex_and_bad_lengths() {
        assert!(validate_container_id("5b1e0c3a9d21").is_some());
        assert!(validate_container_id("ABCDEF12").is_some());
        assert_eq!(
            validate_container_id("ABCDEF12").unwrap().0.as_ref(),
            "abcdef12"
        );
        assert!(validate_container_id("zz-top").is_none());
        assert!(validate_container_id("abc").is_none());
        assert!(validate_container_id("").is_none());
        let too_long = "a".repeat(65);
        assert!(validate_container_id(&too_long).is_none());
        let full = "a".repeat(64);
        assert!(validate_container_id(&full).is_some());
    }

    #[test]
    fn not_found_does_not_count_as_connection_failure() {
        assert!(!EngineError::NotFound("gone".into()).is_connection_failure());
        assert!(!EngineError::InvalidResponse("bad".into()).is_connection_failure());
        assert!(EngineError::Timeout.is_connection_failure());
        assert!(EngineError::Unavailable("down".into()).is_connection_failure());
        assert!(
            EngineError::Api {
                status: 503,
                message: "x".into()
            }
            .is_connection_failure()
        );
        assert!(
            !EngineError::Api {
                status: 409,
                message: "x".into()
            }
            .is_connection_failure()
        );
    }

    #[test]
    fn rfc3339_parses_offsets_and_fractions() {
        // 2026-01-01T00:00:00Z
        assert_eq!(parse_rfc3339_ms("2026-01-01T00:00:00Z"), Some(1_767_225_600_000));
        // Same instant at +01:00.
        assert_eq!(
            parse_rfc3339_ms("2026-01-01T01:00:00.5+01:00"),
            Some(1_767_225_600_500)
        );
        assert_eq!(parse_rfc3339_ms("0001-01-01T00:00:00Z"), None);
        assert_eq!(parse_rfc3339_ms("not a date"), None);
        assert_eq!(parse_rfc3339_ms("2026-13-01T00:00:00Z"), None);
    }

    #[test]
    fn unix_format_round_trips_rfc3339() {
        let ms = parse_rfc3339_ms("2026-06-15T08:30:45Z").expect("parse");
        assert_eq!(format_unix_ms(Some(ms)), "2026-06-15 08:30:45");
        assert_eq!(format_unix_ms(None), "-");
        assert_eq!(format_unix_ms(Some(0)), "-");
    }

    #[test]
    fn state_and_health_parsing_keep_unavailable_distinct() {
        assert_eq!(parse_container_state("running"), ContainerState::Running);
        assert_eq!(parse_container_state("Stopped"), ContainerState::Exited);
        assert_eq!(parse_container_state("frobnicate"), ContainerState::Unknown);
        assert_eq!(parse_health(Some("unhealthy")), Health::Unhealthy);
        assert_eq!(parse_health(None), Health::Unavailable);
        assert_eq!(parse_health(Some("")), Health::Unavailable);
        assert_eq!(parse_health(Some("weird")), Health::Unavailable);
        assert_eq!(parse_health(Some("none")), Health::None);
    }

    #[test]
    fn lifecycle_actions_parse_health_and_oom_verbatim() {
        assert_eq!(LifecycleAction::parse("oom"), LifecycleAction::OomKilled);
        assert_eq!(
            LifecycleAction::parse("health_status: unhealthy"),
            LifecycleAction::HealthUnhealthy
        );
        assert_eq!(LifecycleAction::parse("die"), LifecycleAction::Died);
    }
}
