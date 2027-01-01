//! The frozen `dockpulse.record/1` event schema (INCIDENT-REPLAY §2).
//!
//! One JSON object per line, UTF-8, LF-terminated, no BOM. Every line is
//! an envelope `{v, seq, t_ms, kind, ...kind fields}`: kind fields are
//! flattened into the envelope (no wrapper object), `seq` starts at 1 and
//! increases by exactly 1 per line, and `t_ms` is relative to the header's
//! `recorded_at_ms` and non-decreasing along the file.
//!
//! Serialization goes through `serde_json::Value` maps (BTreeMap-backed,
//! so key order is alphabetical and byte-stable across runs/platforms).
//! Parsing is manual field extraction: unknown `kind`s are skipped and
//! counted, unknown extra fields are ignored, and a missing required
//! field in a known kind is a corrupt line. No `#[serde(flatten)]` is
//! used on the envelope path.

use serde_json::{Map, Number, Value};

use super::limits::{MAX_EVENT_BYTES, SCHEMA_VERSION};

/// Why a line could not be turned into a typed event.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ParseError {
    /// `kind` is not one of the schema kinds; the reader skips + counts.
    /// `seq`/`t_ms` are still delivered so sequence-gap accounting stays
    /// exact across skipped lines.
    UnknownKind {
        kind: String,
        seq: u64,
        t_ms: u64,
    },
    /// A known kind (or the envelope) is malformed; messages never echo
    /// line content (recordings are treated as untrusted input).
    Corrupt(String),
    /// `v` is present but not 1.
    UnsupportedVersion(u64),
}

/// One parsed/serializable recording line.
#[derive(Debug, Clone, PartialEq)]
pub struct RecordEnvelope {
    pub seq: u64,
    pub t_ms: u64,
    pub event: RecordEvent,
}

#[derive(Debug, Clone, PartialEq)]
pub enum RecordEvent {
    Header(HeaderBody),
    HostMetric(HostMetricBody),
    Inventory(InventoryBody),
    ContainerStat(ContainerStatBody),
    Lifecycle(LifecycleBody),
    Finding(FindingBody),
    Dropped(DroppedBody),
    /// Log lines; recorded only with `--include-logs`.
    Log(LogBody),
    /// Guarded lifecycle-action audit (Phase 08, additive to /1).
    /// Old readers skip it as an unknown kind.
    Action(ActionBody),
    End(EndBody),
}

impl RecordEvent {
    pub const fn kind(&self) -> &'static str {
        match self {
            Self::Header(_) => "header",
            Self::HostMetric(_) => "host_metric",
            Self::Inventory(_) => "inventory",
            Self::ContainerStat(_) => "container_stat",
            Self::Lifecycle(_) => "lifecycle",
            Self::Finding(_) => "finding",
            Self::Dropped(_) => "dropped",
            Self::Log(_) => "log",
            Self::Action(_) => "action",
            Self::End(_) => "end",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct HeaderBody {
    pub schema: String,
    pub tool_version: String,
    pub recorded_at_ms: u64,
    pub tick_ms: u64,
    pub first_seq: u64,
    pub options: HeaderOptions,
    pub host: HeaderHost,
}

#[derive(Debug, Clone, PartialEq)]
pub struct HeaderOptions {
    pub include_logs: bool,
    pub stats_every: u64,
    pub max_bytes: u64,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct HeaderHost {
    pub os: Option<String>,
    pub arch: Option<String>,
    pub logical_cpus: Option<u64>,
    pub mem_total: Option<u64>,
    /// Present only when the user passed `--include-host`.
    pub hostname: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct HostMetricBody {
    pub cpu_pct: Option<f32>,
    pub mem_used: Option<u64>,
    pub mem_total: Option<u64>,
    pub swap_used: Option<u64>,
    pub net_rx_bps: Option<f32>,
    pub net_tx_bps: Option<f32>,
    pub disk_read_bps: Option<f32>,
    pub disk_write_bps: Option<f32>,
    pub load1: Option<f32>,
    pub per_core: Option<Vec<f32>>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct InventoryBody {
    pub containers: Vec<InventoryContainer>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct InventoryContainer {
    /// 12-hex-char short container id.
    pub id12: String,
    pub name: String,
    pub image: String,
    /// `ContainerState` label (`running`, `exited`, ...).
    pub state: String,
    pub health: Option<String>,
    pub compose_project: Option<String>,
    /// Bounded port summaries (at most 8 are written).
    pub ports: Vec<String>,
    /// Relative to `recorded_at_ms`.
    pub started_at_ms: Option<u64>,
    pub mem_limit: Option<u64>,
    pub restart_count: u64,
    /// Additive fields (unknown-field tolerance means older readers
    /// ignore them): terminal exit facts for killed containers.
    pub exit_code: Option<i32>,
    pub oom_killed: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ContainerStatBody {
    pub id12: String,
    pub cpu_pct: Option<f32>,
    pub mem_used: Option<u64>,
    pub mem_limit: Option<u64>,
    pub mem_pct: Option<f32>,
    pub net_rx_bps: Option<f32>,
    pub net_tx_bps: Option<f32>,
    pub blk_read_bps: Option<f32>,
    pub blk_write_bps: Option<f32>,
    pub restart_count: u64,
    pub reset: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct LifecycleBody {
    pub id12: String,
    /// `start|stop|die|restart|health_status|oom`.
    pub event: String,
    pub exit_code: Option<i32>,
    pub oom_killed: Option<bool>,
    /// For `health_status`: `healthy|unhealthy|starting`.
    pub health: Option<String>,
    /// Relative to `recorded_at_ms`.
    pub at_ms: u64,
}

/// Audit record for one guarded lifecycle action (ADR-0012):
/// operation, target, state at plan time, engine endpoint label,
/// result bucket, and a stable reason code. Never carries
/// credentials, environment values, or payloads.
#[derive(Debug, Clone, PartialEq)]
pub struct ActionBody {
    /// `start|stop|restart`.
    pub action: String,
    pub id12: String,
    /// Container state label observed at plan time.
    pub state_before: String,
    /// Redacted endpoint label (`docker unix:///…` etc.).
    pub endpoint: String,
    /// `done|rejected|failed`.
    pub result: String,
    /// Stable reason code (`expired`, `identity_changed`, …); absent
    /// on success.
    pub reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct FindingBody {
    /// Rule code, e.g. `D004`.
    pub rule: String,
    /// `host` or a container id12.
    pub subject: String,
    /// `info|warn|crit`.
    pub severity: String,
    /// `observed|suspected`.
    pub state: String,
    pub title: String,
    /// At most 8 pairs; values at most 64 chars (enforced on write).
    pub evidence: Vec<(String, String)>,
    /// Relative to `recorded_at_ms`.
    pub first_seen_ms: u64,
    pub last_seen_ms: u64,
    pub occurrences: u64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct DroppedBody {
    /// `app_event|log_batch|record_event`.
    pub channel: String,
    pub count: u64,
    pub window_ms: u64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct LogBody {
    /// Container id12 when known.
    pub container: Option<String>,
    /// `stdout|stderr`.
    pub stream: String,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct EndBody {
    /// `duration|signal|size_limit|error`.
    pub reason: String,
    pub last_seq: u64,
    pub events: u64,
    pub dropped_total: u64,
    pub truncated: bool,
}

/// Rough serialized-size estimate, used to bound the player window.
pub fn approx_bytes(event: &RecordEvent) -> usize {
    fn s(v: &Option<String>) -> usize {
        v.as_ref().map_or(0, |x| x.len() + 4)
    }
    match event {
        RecordEvent::Header(h) => {
            160 + h.tool_version.len() + s(&h.host.os) + s(&h.host.hostname)
        }
        RecordEvent::HostMetric(_) => 128,
        RecordEvent::Inventory(b) => {
            32 + b
                .containers
                .iter()
                .map(|c| {
                    48 + c.id12.len()
                        + c.name.len()
                        + c.image.len()
                        + c.state.len()
                        + s(&c.health)
                        + s(&c.compose_project)
                        + c.ports.iter().map(|p| p.len() + 3).sum::<usize>()
                })
                .sum::<usize>()
        }
        RecordEvent::ContainerStat(b) => 96 + b.id12.len(),
        RecordEvent::Lifecycle(b) => 64 + b.id12.len() + b.event.len() + s(&b.health),
        RecordEvent::Finding(b) => {
            96 + b.rule.len()
                + b.subject.len()
                + b.title.len()
                + b
                    .evidence
                    .iter()
                    .map(|(k, v)| k.len() + v.len() + 4)
                    .sum::<usize>()
        }
        RecordEvent::Dropped(b) => 64 + b.channel.len(),
        RecordEvent::Log(b) => 48 + b.text.len() + s(&b.container),
        RecordEvent::Action(b) => {
            96 + b.action.len()
                + b.id12.len()
                + b.state_before.len()
                + b.endpoint.len()
                + b.result.len()
                + s(&b.reason)
        }
        RecordEvent::End(_) => 96,
    }
}

/// `true` when `s` is exactly 12 hex chars (the `id12` shape).
pub fn is_id12(s: &str) -> bool {
    s.len() == 12 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

// ---------------------------------------------------------------------------
// Serialization
// ---------------------------------------------------------------------------

fn num_f32(v: f32) -> Option<Value> {
    // Round to 3 decimals so f32s print short (`1.6`, not
    // `1.600000023841858`); `from_f64` rejects NaN/Infinity, which
    // become omitted fields.
    let rounded = (f64::from(v) * 1000.0).round() / 1000.0;
    Number::from_f64(rounded).map(|n| Value::Number(n))
}

fn put_opt_f32(map: &mut Map<String, Value>, key: &str, v: Option<f32>) {
    if let Some(n) = v.and_then(num_f32) {
        map.insert(key.to_owned(), n);
    }
}

fn put_opt_u64(map: &mut Map<String, Value>, key: &str, v: Option<u64>) {
    if let Some(n) = v {
        map.insert(key.to_owned(), Value::from(n));
    }
}

fn put_opt_str(map: &mut Map<String, Value>, key: &str, v: &Option<String>) {
    if let Some(s) = v {
        map.insert(key.to_owned(), Value::from(s.clone()));
    }
}

/// Serializes one envelope to a single JSON line (no trailing LF).
/// Returns `None` if the result would exceed the per-event size guard;
/// callers count that as an oversized (dropped) event.
pub fn to_line(seq: u64, t_ms: u64, event: &RecordEvent) -> Option<String> {
    let mut map = Map::new();
    map.insert("v".to_owned(), Value::from(SCHEMA_VERSION));
    map.insert("seq".to_owned(), Value::from(seq));
    map.insert("t_ms".to_owned(), Value::from(t_ms));
    map.insert("kind".to_owned(), Value::from(event.kind()));
    match event {
        RecordEvent::Header(h) => {
            map.insert("schema".to_owned(), Value::from(h.schema.clone()));
            map.insert(
                "tool_version".to_owned(),
                Value::from(h.tool_version.clone()),
            );
            map.insert("recorded_at_ms".to_owned(), Value::from(h.recorded_at_ms));
            map.insert("tick_ms".to_owned(), Value::from(h.tick_ms));
            map.insert("first_seq".to_owned(), Value::from(h.first_seq));
            let mut options = Map::new();
            options.insert(
                "include_logs".to_owned(),
                Value::from(h.options.include_logs),
            );
            options.insert("stats_every".to_owned(), Value::from(h.options.stats_every));
            options.insert("max_bytes".to_owned(), Value::from(h.options.max_bytes));
            map.insert("options".to_owned(), Value::Object(options));
            let mut host = Map::new();
            put_opt_str(&mut host, "os", &h.host.os);
            put_opt_str(&mut host, "arch", &h.host.arch);
            put_opt_u64(&mut host, "logical_cpus", h.host.logical_cpus);
            put_opt_u64(&mut host, "mem_total", h.host.mem_total);
            put_opt_str(&mut host, "hostname", &h.host.hostname);
            map.insert("host".to_owned(), Value::Object(host));
        }
        RecordEvent::HostMetric(b) => {
            put_opt_f32(&mut map, "cpu_pct", b.cpu_pct);
            put_opt_u64(&mut map, "mem_used", b.mem_used);
            put_opt_u64(&mut map, "mem_total", b.mem_total);
            put_opt_u64(&mut map, "swap_used", b.swap_used);
            put_opt_f32(&mut map, "net_rx_bps", b.net_rx_bps);
            put_opt_f32(&mut map, "net_tx_bps", b.net_tx_bps);
            put_opt_f32(&mut map, "disk_read_bps", b.disk_read_bps);
            put_opt_f32(&mut map, "disk_write_bps", b.disk_write_bps);
            put_opt_f32(&mut map, "load1", b.load1);
            if let Some(per_core) = &b.per_core {
                let arr: Vec<Value> = per_core.iter().filter_map(|v| num_f32(*v)).collect();
                map.insert("per_core".to_owned(), Value::Array(arr));
            }
        }
        RecordEvent::Inventory(b) => {
            let items: Vec<Value> = b
                .containers
                .iter()
                .take(1024)
                .map(|c| {
                    let mut m = Map::new();
                    m.insert("id12".to_owned(), Value::from(c.id12.clone()));
                    m.insert("name".to_owned(), Value::from(c.name.clone()));
                    m.insert("image".to_owned(), Value::from(c.image.clone()));
                    m.insert("state".to_owned(), Value::from(c.state.clone()));
                    put_opt_str(&mut m, "health", &c.health);
                    put_opt_str(&mut m, "compose_project", &c.compose_project);
                    let ports: Vec<Value> = c
                        .ports
                        .iter()
                        .take(8)
                        .map(|p| Value::from(p.clone()))
                        .collect();
                    m.insert("ports".to_owned(), Value::Array(ports));
                    put_opt_u64(&mut m, "started_at_ms", c.started_at_ms);
                    put_opt_u64(&mut m, "mem_limit", c.mem_limit);
                    m.insert("restart_count".to_owned(), Value::from(c.restart_count));
                    if let Some(code) = c.exit_code {
                        m.insert("exit_code".to_owned(), Value::from(i64::from(code)));
                    }
                    if c.oom_killed {
                        m.insert("oom_killed".to_owned(), Value::from(true));
                    }
                    Value::Object(m)
                })
                .collect();
            map.insert("containers".to_owned(), Value::Array(items));
        }
        RecordEvent::ContainerStat(b) => {
            map.insert("id12".to_owned(), Value::from(b.id12.clone()));
            put_opt_f32(&mut map, "cpu_pct", b.cpu_pct);
            put_opt_u64(&mut map, "mem_used", b.mem_used);
            put_opt_u64(&mut map, "mem_limit", b.mem_limit);
            put_opt_f32(&mut map, "mem_pct", b.mem_pct);
            put_opt_f32(&mut map, "net_rx_bps", b.net_rx_bps);
            put_opt_f32(&mut map, "net_tx_bps", b.net_tx_bps);
            put_opt_f32(&mut map, "blk_read_bps", b.blk_read_bps);
            put_opt_f32(&mut map, "blk_write_bps", b.blk_write_bps);
            map.insert("restart_count".to_owned(), Value::from(b.restart_count));
            if b.reset {
                map.insert("reset".to_owned(), Value::from(true));
            }
        }
        RecordEvent::Lifecycle(b) => {
            map.insert("id12".to_owned(), Value::from(b.id12.clone()));
            map.insert("event".to_owned(), Value::from(b.event.clone()));
            if let Some(code) = b.exit_code {
                map.insert("exit_code".to_owned(), Value::from(i64::from(code)));
            }
            if let Some(oom) = b.oom_killed {
                map.insert("oom_killed".to_owned(), Value::from(oom));
            }
            put_opt_str(&mut map, "health", &b.health);
            map.insert("at_ms".to_owned(), Value::from(b.at_ms));
        }
        RecordEvent::Finding(b) => {
            map.insert("rule".to_owned(), Value::from(b.rule.clone()));
            map.insert("subject".to_owned(), Value::from(b.subject.clone()));
            map.insert("severity".to_owned(), Value::from(b.severity.clone()));
            map.insert("state".to_owned(), Value::from(b.state.clone()));
            map.insert("title".to_owned(), Value::from(b.title.clone()));
            let mut evidence = Map::new();
            for (k, v) in b.evidence.iter().take(8) {
                let clipped: String = v.chars().take(64).collect();
                evidence.insert(k.clone(), Value::from(clipped));
            }
            map.insert("evidence".to_owned(), Value::Object(evidence));
            map.insert("first_seen_ms".to_owned(), Value::from(b.first_seen_ms));
            map.insert("last_seen_ms".to_owned(), Value::from(b.last_seen_ms));
            map.insert("occurrences".to_owned(), Value::from(b.occurrences));
        }
        RecordEvent::Dropped(b) => {
            map.insert("channel".to_owned(), Value::from(b.channel.clone()));
            map.insert("count".to_owned(), Value::from(b.count));
            map.insert("window_ms".to_owned(), Value::from(b.window_ms));
        }
        RecordEvent::Log(b) => {
            put_opt_str(&mut map, "container", &b.container);
            map.insert("stream".to_owned(), Value::from(b.stream.clone()));
            map.insert("text".to_owned(), Value::from(b.text.clone()));
        }
        RecordEvent::Action(b) => {
            map.insert("action".to_owned(), Value::from(b.action.clone()));
            map.insert("id12".to_owned(), Value::from(b.id12.clone()));
            map.insert(
                "state_before".to_owned(),
                Value::from(b.state_before.clone()),
            );
            map.insert("endpoint".to_owned(), Value::from(b.endpoint.clone()));
            map.insert("result".to_owned(), Value::from(b.result.clone()));
            put_opt_str(&mut map, "reason", &b.reason);
        }
        RecordEvent::End(b) => {
            map.insert("reason".to_owned(), Value::from(b.reason.clone()));
            map.insert("last_seq".to_owned(), Value::from(b.last_seq));
            map.insert("events".to_owned(), Value::from(b.events));
            map.insert("dropped_total".to_owned(), Value::from(b.dropped_total));
            map.insert("truncated".to_owned(), Value::from(b.truncated));
        }
    }
    let line = serde_json::Value::Object(map).to_string();
    (line.len() <= MAX_EVENT_BYTES).then_some(line)
}

// ---------------------------------------------------------------------------
// Parsing
// ---------------------------------------------------------------------------

fn corrupt(msg: &str) -> ParseError {
    ParseError::Corrupt(msg.to_owned())
}

fn req_u64(map: &Map<String, Value>, key: &str) -> Result<u64, ParseError> {
    map.get(key)
        .and_then(Value::as_u64)
        .ok_or_else(|| corrupt("missing or non-integer field"))
}

fn opt_u64(map: &Map<String, Value>, key: &str) -> Option<u64> {
    map.get(key).and_then(Value::as_u64)
}

fn opt_f32(map: &Map<String, Value>, key: &str) -> Option<f32> {
    map.get(key).and_then(Value::as_f64).and_then(|v| {
        let f = v as f32;
        f.is_finite().then_some(f)
    })
}

fn req_str<'a>(map: &'a Map<String, Value>, _key: &str) -> Option<&'a str> {
    map.get(_key).and_then(Value::as_str)
}

fn req_string(map: &Map<String, Value>, key: &str) -> Result<String, ParseError> {
    req_str(map, key)
        .map(ToOwned::to_owned)
        .ok_or_else(|| corrupt("missing or non-string field"))
}

fn opt_string(map: &Map<String, Value>, key: &str) -> Option<String> {
    req_str(map, key).map(ToOwned::to_owned)
}

fn req_id12(map: &Map<String, Value>) -> Result<String, ParseError> {
    let id = req_string(map, "id12")?;
    if is_id12(&id) {
        Ok(id)
    } else {
        Err(corrupt("container id is not id12"))
    }
}

/// Parses one JSON line (without its LF) into a typed envelope.
///
/// The caller (reader) owns line numbers/offsets and decides fatality:
/// `UnknownKind` is skipped+counted, `Corrupt` is fatal except as a
/// truncated tail, `UnsupportedVersion` is fatal on the header line.
pub fn parse_line(line: &str) -> Result<RecordEnvelope, ParseError> {
    let value: Value = serde_json::from_str(line)
        .map_err(|_| corrupt("line is not valid JSON"))?;
    let map = value.as_object().ok_or_else(|| corrupt("line is not an object"))?;

    // Version gate: absent `v` is corrupt; a different `v` is unsupported
    // so callers can distinguish "future schema" from garbage.
    let version = map
        .get("v")
        .and_then(Value::as_u64)
        .ok_or_else(|| corrupt("missing envelope version"))?;
    if version != SCHEMA_VERSION {
        return Err(ParseError::UnsupportedVersion(version));
    }
    let seq = req_u64(map, "seq")?;
    if seq == 0 {
        return Err(corrupt("seq must start at 1"));
    }
    let t_ms = req_u64(map, "t_ms")?;
    let kind = req_string(map, "kind")?;

    let event = match kind.as_str() {
        "header" => RecordEvent::Header(parse_header(map)?),
        "host_metric" => RecordEvent::HostMetric(HostMetricBody {
            cpu_pct: opt_f32(map, "cpu_pct"),
            mem_used: opt_u64(map, "mem_used"),
            mem_total: opt_u64(map, "mem_total"),
            swap_used: opt_u64(map, "swap_used"),
            net_rx_bps: opt_f32(map, "net_rx_bps"),
            net_tx_bps: opt_f32(map, "net_tx_bps"),
            disk_read_bps: opt_f32(map, "disk_read_bps"),
            disk_write_bps: opt_f32(map, "disk_write_bps"),
            load1: opt_f32(map, "load1"),
            per_core: parse_per_core(map)?,
        }),
        "inventory" => RecordEvent::Inventory(parse_inventory(map)?),
        "container_stat" => RecordEvent::ContainerStat(parse_container_stat(map)?),
        "lifecycle" => RecordEvent::Lifecycle(parse_lifecycle(map)?),
        "finding" => RecordEvent::Finding(parse_finding(map)?),
        "dropped" => RecordEvent::Dropped(DroppedBody {
            channel: req_string(map, "channel")?,
            count: req_u64(map, "count")?,
            window_ms: opt_u64(map, "window_ms").unwrap_or(0),
        }),
        "log" => RecordEvent::Log(LogBody {
            container: parse_opt_id12(map, "container")?,
            stream: req_string(map, "stream")?,
            text: req_string(map, "text")?,
        }),
        "action" => RecordEvent::Action(parse_action(map)?),
        "end" => RecordEvent::End(EndBody {
            reason: req_string(map, "reason")?,
            last_seq: req_u64(map, "last_seq")?,
            events: opt_u64(map, "events").unwrap_or(0),
            dropped_total: opt_u64(map, "dropped_total").unwrap_or(0),
            truncated: map
                .get("truncated")
                .and_then(Value::as_bool)
                .unwrap_or(false),
        }),
        other => {
            return Err(ParseError::UnknownKind {
                kind: other.to_owned(),
                seq,
                t_ms,
            });
        }
    };
    Ok(RecordEnvelope { seq, t_ms, event })
}

fn parse_action(map: &Map<String, Value>) -> Result<ActionBody, ParseError> {
    // Lenient on prose fields (future reason codes must not make old
    // recordings unreadable), strict on identity.
    Ok(ActionBody {
        action: req_string(map, "action")?,
        id12: req_id12(map)?,
        state_before: opt_string(map, "state_before").unwrap_or_else(|| "unknown".to_owned()),
        endpoint: opt_string(map, "endpoint").unwrap_or_default(),
        result: req_string(map, "result")?,
        reason: opt_string(map, "reason"),
    })
}

fn parse_per_core(map: &Map<String, Value>) -> Result<Option<Vec<f32>>, ParseError> {
    match map.get("per_core") {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Array(items)) => {
            // Bounded: a hostile file gets at most 1024 samples honoured.
            let mut out = Vec::with_capacity(items.len().min(1024));
            for item in items.iter().take(1024) {
                match item.as_f64().map(|v| v as f32) {
                    Some(f) if f.is_finite() => out.push(f),
                    _ => return Err(corrupt("per_core entry is not a number")),
                }
            }
            Ok(Some(out))
        }
        Some(_) => Err(corrupt("per_core is not an array")),
    }
}

fn parse_opt_id12(map: &Map<String, Value>, key: &str) -> Result<Option<String>, ParseError> {
    match map.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) if is_id12(s) => Ok(Some(s.clone())),
        Some(_) => Err(corrupt("container id is not id12")),
    }
}

fn parse_header(map: &Map<String, Value>) -> Result<HeaderBody, ParseError> {
    let options = map
        .get("options")
        .and_then(Value::as_object)
        .ok_or_else(|| corrupt("header options missing"))?;
    let host = map
        .get("host")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    Ok(HeaderBody {
        schema: req_string(map, "schema")?,
        tool_version: opt_string(map, "tool_version").unwrap_or_default(),
        recorded_at_ms: req_u64(map, "recorded_at_ms")?,
        tick_ms: req_u64(map, "tick_ms")?,
        first_seq: opt_u64(map, "first_seq").unwrap_or(1),
        options: HeaderOptions {
            include_logs: options
                .get("include_logs")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            stats_every: opt_u64(options, "stats_every").unwrap_or(0),
            max_bytes: opt_u64(options, "max_bytes").unwrap_or(0),
        },
        host: HeaderHost {
            os: opt_string(&host, "os"),
            arch: opt_string(&host, "arch"),
            logical_cpus: opt_u64(&host, "logical_cpus"),
            mem_total: opt_u64(&host, "mem_total"),
            hostname: opt_string(&host, "hostname"),
        },
    })
}

fn parse_inventory(map: &Map<String, Value>) -> Result<InventoryBody, ParseError> {
    let items = map
        .get("containers")
        .and_then(Value::as_array)
        .ok_or_else(|| corrupt("inventory containers missing"))?;
    // Bounded containers per inventory line (reader-side defence).
    let mut containers = Vec::with_capacity(items.len().min(1024));
    for item in items.iter().take(1024) {
        let c = item.as_object().ok_or_else(|| corrupt("inventory entry not object"))?;
        let id12 = req_id12(c)?;
        let ports = match c.get("ports") {
            None | Some(Value::Null) => Vec::new(),
            Some(Value::Array(arr)) => arr
                .iter()
                .take(8)
                .filter_map(Value::as_str)
                .map(ToOwned::to_owned)
                .collect(),
            Some(_) => return Err(corrupt("ports is not an array")),
        };
        containers.push(InventoryContainer {
            id12,
            name: opt_string(c, "name").unwrap_or_default(),
            image: opt_string(c, "image").unwrap_or_default(),
            state: opt_string(c, "state").unwrap_or_else(|| "unknown".to_owned()),
            health: opt_string(c, "health"),
            compose_project: opt_string(c, "compose_project"),
            ports,
            started_at_ms: opt_u64(c, "started_at_ms"),
            mem_limit: opt_u64(c, "mem_limit"),
            restart_count: opt_u64(c, "restart_count").unwrap_or(0),
            exit_code: c.get("exit_code").and_then(Value::as_i64).and_then(|v| {
                i32::try_from(v).ok()
            }),
            oom_killed: c
                .get("oom_killed")
                .and_then(Value::as_bool)
                .unwrap_or(false),
        });
    }
    Ok(InventoryBody { containers })
}

fn parse_container_stat(map: &Map<String, Value>) -> Result<ContainerStatBody, ParseError> {
    Ok(ContainerStatBody {
        id12: req_id12(map)?,
        cpu_pct: opt_f32(map, "cpu_pct"),
        mem_used: opt_u64(map, "mem_used"),
        mem_limit: opt_u64(map, "mem_limit"),
        mem_pct: opt_f32(map, "mem_pct"),
        net_rx_bps: opt_f32(map, "net_rx_bps"),
        net_tx_bps: opt_f32(map, "net_tx_bps"),
        blk_read_bps: opt_f32(map, "blk_read_bps"),
        blk_write_bps: opt_f32(map, "blk_write_bps"),
        restart_count: opt_u64(map, "restart_count").unwrap_or(0),
        reset: map.get("reset").and_then(Value::as_bool).unwrap_or(false),
    })
}

fn parse_lifecycle(map: &Map<String, Value>) -> Result<LifecycleBody, ParseError> {
    let event = req_string(map, "event")?;
    match event.as_str() {
        "start" | "stop" | "die" | "restart" | "health_status" | "oom" => {}
        _ => return Err(corrupt("unknown lifecycle event")),
    }
    Ok(LifecycleBody {
        id12: req_id12(map)?,
        event,
        exit_code: map.get("exit_code").and_then(Value::as_i64).and_then(|v| {
            i32::try_from(v).ok()
        }),
        oom_killed: map.get("oom_killed").and_then(Value::as_bool),
        health: opt_string(map, "health"),
        at_ms: req_u64(map, "at_ms")?,
    })
}

fn parse_finding(map: &Map<String, Value>) -> Result<FindingBody, ParseError> {
    let subject = req_string(map, "subject")?;
    if subject != "host" && !is_id12(&subject) {
        return Err(corrupt("finding subject is neither host nor id12"));
    }
    let evidence = match map.get("evidence") {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Object(obj)) => obj
            .iter()
            .take(8)
            .map(|(k, v)| {
                let clipped: String = v
                    .as_str()
                    .unwrap_or_default()
                    .chars()
                    .take(64)
                    .collect();
                (k.clone(), clipped)
            })
            .collect(),
        Some(_) => return Err(corrupt("evidence is not an object")),
    };
    Ok(FindingBody {
        rule: req_string(map, "rule")?,
        subject,
        severity: req_string(map, "severity")?,
        state: req_string(map, "state")?,
        title: opt_string(map, "title").unwrap_or_default(),
        evidence,
        first_seen_ms: req_u64(map, "first_seen_ms")?,
        last_seen_ms: req_u64(map, "last_seen_ms")?,
        occurrences: opt_u64(map, "occurrences").unwrap_or(1),
    })
}

/// The schema string of a header line, for version-mismatch messages.
/// Returns `None` for anything that is not a JSON object with a string
/// `schema` field; never echoes other content.
pub fn peek_schema(line: &str) -> Option<String> {
    let value: Value = serde_json::from_str(line).ok()?;
    value
        .as_object()?
        .get("schema")
        .and_then(Value::as_str)
        .map(ToOwned::to_owned)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::record::limits::SCHEMA;

    fn header() -> RecordEvent {
        RecordEvent::Header(HeaderBody {
            schema: SCHEMA.to_owned(),
            tool_version: "0.0.0-test".to_owned(),
            recorded_at_ms: 1_700_000_000_000,
            tick_ms: 1_000,
            first_seq: 1,
            options: HeaderOptions {
                include_logs: false,
                stats_every: 1_000,
                max_bytes: 64 * 1024 * 1024,
            },
            host: HeaderHost {
                os: Some("linux".to_owned()),
                arch: Some("x86_64".to_owned()),
                logical_cpus: Some(8),
                mem_total: Some(16 * 1024 * 1024 * 1024),
                hostname: None,
            },
        })
    }

    #[test]
    fn header_round_trips() {
        let line = to_line(1, 0, &header()).unwrap();
        let parsed = parse_line(&line).unwrap();
        assert_eq!(parsed.seq, 1);
        assert_eq!(parsed.event, header());
        assert!(!line.contains('\n'));
    }

    #[test]
    fn unknown_kind_is_skippable_not_corrupt() {
        let line = r#"{"v":1,"seq":9,"t_ms":5,"kind":"from_the_future","x":1}"#;
        assert_eq!(
            parse_line(line),
            Err(ParseError::UnknownKind {
                kind: "from_the_future".to_owned(),
                seq: 9,
                t_ms: 5,
            })
        );
    }

    #[test]
    fn missing_required_field_is_corrupt() {
        let line = r#"{"v":1,"seq":2,"t_ms":5,"kind":"container_stat","cpu_pct":1.0}"#;
        assert!(matches!(parse_line(line), Err(ParseError::Corrupt(_))));
    }

    #[test]
    fn wrong_version_is_distinguished() {
        let line = r#"{"v":2,"seq":1,"t_ms":0,"kind":"header"}"#;
        assert_eq!(parse_line(line), Err(ParseError::UnsupportedVersion(2)));
    }

    #[test]
    fn extra_fields_are_ignored() {
        let line = r#"{"v":1,"seq":2,"t_ms":5,"kind":"host_metric","cpu_pct":42.5,"future":true}"#;
        let parsed = parse_line(line).unwrap();
        assert_eq!(parsed.event.kind(), "host_metric");
    }

    #[test]
    fn oversized_event_refuses_to_serialize() {
        let ev = RecordEvent::Log(LogBody {
            container: None,
            stream: "stdout".to_owned(),
            text: "x".repeat(MAX_EVENT_BYTES),
        });
        assert!(to_line(2, 0, &ev).is_none());
    }

    #[test]
    fn lifecycle_and_finding_round_trip() {
        let life = RecordEvent::Lifecycle(LifecycleBody {
            id12: "5b1e0c3a9d21".to_owned(),
            event: "die".to_owned(),
            exit_code: Some(137),
            oom_killed: Some(true),
            health: None,
            at_ms: 510_000,
        });
        let line = to_line(7, 510_000, &life).unwrap();
        assert_eq!(parse_line(&line).unwrap().event, life);

        let finding = RecordEvent::Finding(FindingBody {
            rule: "D004".to_owned(),
            subject: "5b1e0c3a9d21".to_owned(),
            severity: "warn".to_owned(),
            state: "suspected".to_owned(),
            title: "Possible memory leak".to_owned(),
            evidence: vec![("mem_pct".to_owned(), "91.0".to_owned())],
            first_seen_ms: 254_000,
            last_seen_ms: 260_000,
            occurrences: 3,
        });
        let line = to_line(8, 260_000, &finding).unwrap();
        assert_eq!(parse_line(&line).unwrap().event, finding);
    }

    #[test]
    fn lines_are_byte_stable() {
        let a = to_line(1, 0, &header()).unwrap();
        let b = to_line(1, 0, &header()).unwrap();
        assert_eq!(a, b);
    }
}
