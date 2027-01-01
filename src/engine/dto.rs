//! Daemon JSON -> domain types. Pure `serde_json::Value` mapping with no
//! Bollard types: the Docker adapter serializes Bollard stubs to `Value`
//! and calls these functions, so fixture tests exercise exactly the code
//! that runs against a live daemon. Every field is optional evidence:
//! missing or wrongly-typed data becomes `None`, never a guessed default,
//! and malformed identities drop the whole record.

use std::sync::Arc;

use serde_json::Value;

use crate::app::state::Health;

use super::{
    clean_image, clean_name, parse_container_state, parse_health, parse_rfc3339_ms,
    validate_container_id, ContainerInfo, ContainerStatsRaw, EngineInfo, LifecycleAction,
    LifecycleEvent, NetworkCounters,
};

fn str_at<'a>(v: &'a Value, key: &str) -> Option<&'a str> {
    v.get(key).and_then(Value::as_str)
}

fn u64_at(v: &Value, key: &str) -> Option<u64> {
    v.get(key).and_then(Value::as_u64)
}

fn bool_at(v: &Value, key: &str) -> Option<bool> {
    v.get(key).and_then(Value::as_bool)
}

fn bounded(value: &str, cap: usize) -> String {
    value.chars().take(cap).collect()
}

/// Health hint from a list `Status` string (`Up 3 hours (healthy)`,
/// `Up 2 hours (health: starting)`). The engine's own summary text; inspect
/// data, when present, is authoritative over this hint.
fn health_hint(status: &str) -> Health {
    let lower = status.to_ascii_lowercase();
    if lower.contains("(unhealthy)") {
        Health::Unhealthy
    } else if lower.contains("(healthy)") {
        Health::Healthy
    } else if lower.contains("health: starting") {
        Health::Starting
    } else {
        Health::Unavailable
    }
}

fn port_summaries(v: &Value) -> Vec<String> {
    let Some(ports) = v.get("Ports").and_then(Value::as_array) else {
        return Vec::new();
    };
    ports
        .iter()
        .take(8)
        .filter_map(|p| {
            let private = u64_at(p, "PrivatePort")?;
            let ty = str_at(p, "Type").unwrap_or("tcp");
            Some(match u64_at(p, "PublicPort") {
                Some(public) => format!("{public}->{private}/{ty}"),
                None => format!("{private}/{ty}"),
            })
        })
        .collect()
}

fn compose_project(labels: Option<&Value>) -> Option<String> {
    let labels = labels?;
    let project = labels
        .get("com.docker.compose.project")
        .and_then(Value::as_str)?;
    let project = bounded(project.trim(), 128);
    (!project.is_empty()).then_some(project)
}

/// Maps one `GET /containers/json` entry. Returns `None` when the id is
/// missing or not a plausible container id (the record is skipped, never
/// rendered under a fabricated identity).
pub fn container_from_list(v: &Value) -> Option<ContainerInfo> {
    let id = validate_container_id(str_at(v, "Id")?)?;
    let name = v
        .get("Names")
        .and_then(Value::as_array)
        .and_then(|names| names.first())
        .and_then(Value::as_str)
        .map_or_else(String::new, clean_name);
    let status_text = str_at(v, "Status").unwrap_or_default();
    let state_raw = str_at(v, "State").unwrap_or_default();
    Some(ContainerInfo {
        id,
        name: name.into(),
        image: clean_image(str_at(v, "Image").unwrap_or_default()).into(),
        state: parse_container_state(state_raw),
        health: health_hint(status_text),
        status: bounded(status_text.trim(), 256).into(),
        created_at_ms: u64_at(v, "Created").and_then(|secs| secs.checked_mul(1_000)),
        started_at_ms: None,
        finished_at_ms: None,
        restart_count: 0,
        exit_code: None,
        oom_killed: false,
        mem_limit: None,
        ports: port_summaries(v),
        compose_project: compose_project(v.get("Labels")),
    })
}

/// Maps one `GET /containers/{id}/json` inspect payload.
pub fn container_from_inspect(v: &Value) -> Option<ContainerInfo> {
    let id = validate_container_id(str_at(v, "Id")?)?;
    let state_obj = v.get("State");
    let state = state_obj.map_or(state_raw_fallback(), |s| {
        match str_at(s, "Status") {
            Some(status) if !status.is_empty() => parse_container_state(status),
            _ => state_raw_fallback_from(s),
        }
    });
    let health = state_obj
        .and_then(|s| s.get("Health"))
        .and_then(|h| str_at(h, "Status"))
        .map_or(Health::Unavailable, |h| parse_health(Some(h)));
    // While running, Docker reports ExitCode 0; only stopped containers
    // carry a meaningful code, so anything else becomes None.
    let exit_code = match state_obj.and_then(|s| s.get("ExitCode")).and_then(Value::as_i64) {
        Some(code) if state.is_stopped() => i32::try_from(code).ok(),
        _ => None,
    };
    let config = v.get("Config");
    let mem_limit = v
        .get("HostConfig")
        .and_then(|h| u64_at(h, "Memory"))
        .filter(|m| *m > 0);
    Some(ContainerInfo {
        id,
        name: clean_name(str_at(v, "Name").unwrap_or_default()).into(),
        image: clean_image(
            config
                .and_then(|c| str_at(c, "Image"))
                .unwrap_or_default(),
        )
        .into(),
        state,
        health,
        status: Arc::from(""),
        created_at_ms: str_at(v, "Created").and_then(parse_rfc3339_ms),
        started_at_ms: state_obj
            .and_then(|s| str_at(s, "StartedAt"))
            .and_then(parse_rfc3339_ms),
        finished_at_ms: state_obj
            .and_then(|s| str_at(s, "FinishedAt"))
            .and_then(parse_rfc3339_ms),
        restart_count: u64_at(v, "RestartCount").map_or(0, |n| u32::try_from(n).unwrap_or(u32::MAX)),
        exit_code,
        oom_killed: state_obj.and_then(|s| bool_at(s, "OOMKilled")).unwrap_or(false),
        mem_limit,
        ports: Vec::new(),
        compose_project: compose_project(config.and_then(|c| c.get("Labels"))),
    })
}

fn state_raw_fallback() -> crate::app::state::ContainerState {
    crate::app::state::ContainerState::Unknown
}

fn state_raw_fallback_from(s: &Value) -> crate::app::state::ContainerState {
    use crate::app::state::ContainerState;
    if bool_at(s, "Running") == Some(true) {
        ContainerState::Running
    } else if bool_at(s, "Paused") == Some(true) {
        ContainerState::Paused
    } else if bool_at(s, "Restarting") == Some(true) {
        ContainerState::Restarting
    } else if bool_at(s, "Dead") == Some(true) {
        ContainerState::Dead
    } else {
        ContainerState::Unknown
    }
}

fn sum_op(entries: Option<&Vec<Value>>, wanted: &str) -> Option<u64> {
    let entries = entries?;
    let mut total: u64 = 0;
    let mut seen = false;
    for entry in entries {
        if str_at(entry, "op") == Some(wanted) {
            if let Some(value) = u64_at(entry, "value") {
                total = total.saturating_add(value);
                seen = true;
            }
        }
    }
    seen.then_some(total)
}

/// Maps one one-shot stats response. `id` is the container we asked about
/// (newer daemons also echo it, but we never trust the echo over the ask).
pub fn stats_from_response(v: &Value, id: &crate::app::state::ContainerId) -> ContainerStatsRaw {
    let cpu = v.get("cpu_stats");
    let cpu_usage = cpu.and_then(|c| c.get("cpu_usage"));
    let memory = v.get("memory_stats");
    let mem_stats = memory.and_then(|m| m.get("stats"));
    // cgroup v1 reports `cache`; v2 reports `inactive_file` (total_* is the
    // tree-wide variant). First present wins; none present = partial data.
    let mem_cache = mem_stats.and_then(|s| {
        u64_at(s, "cache")
            .or_else(|| u64_at(s, "inactive_file"))
            .or_else(|| u64_at(s, "total_inactive_file"))
    });
    let mem_usage = memory.and_then(|m| u64_at(m, "usage"));
    let blkio = v.get("blkio_stats");
    let service_bytes = blkio
        .and_then(|b| b.get("io_service_bytes_recursive"))
        .and_then(Value::as_array);
    let serviced = blkio
        .and_then(|b| b.get("io_serviced_recursive"))
        .and_then(Value::as_array);

    let mut networks = Vec::new();
    if let Some(map) = v.get("networks").and_then(Value::as_object) {
        for (name, counters) in map.iter().take(32) {
            networks.push(NetworkCounters {
                name: bounded(name, 64).into(),
                rx_bytes: u64_at(counters, "rx_bytes"),
                tx_bytes: u64_at(counters, "tx_bytes"),
                rx_packets: u64_at(counters, "rx_packets"),
                tx_packets: u64_at(counters, "tx_packets"),
            });
        }
    }

    ContainerStatsRaw {
        id: id.clone(),
        read_at_unix_ms: str_at(v, "read").and_then(parse_rfc3339_ms).unwrap_or(0),
        cpu_total_ns: cpu_usage.and_then(|c| u64_at(c, "total_usage")),
        system_ns: cpu.and_then(|c| u64_at(c, "system_cpu_usage")),
        online_cpus: cpu
            .and_then(|c| u64_at(c, "online_cpus"))
            .and_then(|n| u32::try_from(n).ok()),
        mem_usage,
        mem_cache,
        mem_limit_raw: memory.and_then(|m| u64_at(m, "limit")),
        mem_partial: mem_cache.is_none() && mem_usage.is_some(),
        networks,
        blk_read_bytes: sum_op(service_bytes, "Read"),
        blk_write_bytes: sum_op(service_bytes, "Write"),
        blk_read_ops: sum_op(serviced, "Read"),
        blk_write_ops: sum_op(serviced, "Write"),
    }
}

/// Maps one `/events` message. Non-container events and events without a
/// plausible container id are dropped. The epoch is stamped by the
/// collector (0 here is a placeholder that must be overwritten).
pub fn event_from_message(v: &Value) -> Option<LifecycleEvent> {
    if str_at(v, "Type") != Some("container") {
        return None;
    }
    let actor = v.get("Actor")?;
    let id = validate_container_id(str_at(actor, "ID")?)?;
    let action = LifecycleAction::parse(str_at(v, "Action").unwrap_or_default());
    let attrs = actor.get("Attributes");
    let exit_code = attrs
        .and_then(|a| str_at(a, "exitCode"))
        .and_then(|s| s.trim().parse::<i32>().ok());
    let at_unix_ms = u64_at(v, "timeNano")
        .map(|nanos| nanos / 1_000_000)
        .or_else(|| u64_at(v, "time").and_then(|secs| secs.checked_mul(1_000)));
    Some(LifecycleEvent {
        epoch: 0,
        id,
        action,
        exit_code,
        oom_killed: action == LifecycleAction::OomKilled,
        at_unix_ms,
    })
}

/// Normalizes one libpod `State` string onto Docker `State.Status`
/// vocabulary before mapping. Unknown strings pass through and become
/// `Unknown` downstream — never guessed.
pub fn docker_state_string_from_libpod(raw: &str) -> &str {
    match raw {
        "configured" | "stopped" => "exited",
        "paused" => "paused",
        _ => raw,
    }
}

/// True when a `/version` payload identifies a Podman server. The
/// compat API carries `Version` like `5.x`; the libpod API carries
/// `Version` like `5.x` plus `LibpodVersion`. The `Components` array's
/// `Name: podman` entry is the most reliable marker across both.
pub fn version_indicates_podman(v: &Value) -> bool {
    if let Some(components) = v.get("Components").and_then(Value::as_array) {
        if components
            .iter()
            .any(|c| str_at(c, "Name") == Some("podman"))
        {
            return true;
        }
    }
    v.get("LibpodVersion").is_some()
}

/// Maps one Podman libpod `GET /libpod/containers/json` entry. The
/// compat endpoint is preferred (Docker-mapped output above); this
/// covers libpod's `names`/`state`/`status` spellings when only those
/// arrive.
pub fn container_from_libpod_list(v: &Value) -> Option<ContainerInfo> {
    let id = validate_container_id(str_at(v, "Id")?)?;
    let name = v
        .get("names")
        .and_then(Value::as_array)
        .and_then(|names| names.first())
        .and_then(Value::as_str)
        .map_or_else(String::new, clean_name);
    let state_raw = str_at(v, "state").unwrap_or_default();
    let state = parse_container_state(docker_state_string_from_libpod(state_raw));
    let status_text = str_at(v, "status").unwrap_or_default();
    Some(ContainerInfo {
        id,
        name: name.into(),
        image: clean_image(str_at(v, "Image").unwrap_or_default()).into(),
        state,
        health: health_hint(status_text),
        status: bounded(status_text.trim(), 256).into(),
        created_at_ms: u64_at(v, "Created").and_then(|secs| secs.checked_mul(1_000)),
        started_at_ms: None,
        finished_at_ms: None,
        restart_count: 0,
        exit_code: None,
        oom_killed: false,
        mem_limit: None,
        ports: Vec::new(),
        compose_project: compose_project(v.get("Labels")),
    })
}

/// Maps one `/version` response.
pub fn version_from_response(v: &Value) -> EngineInfo {
    EngineInfo {
        server_version: str_at(v, "Version").map(|s| bounded(s.trim(), 64)),
        api_version: str_at(v, "ApiVersion").map(|s| bounded(s.trim(), 32)),
        os_type: str_at(v, "Os").map(|s| bounded(s.trim(), 32)),
        is_podman: version_indicates_podman(v),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn list_maps_core_fields() {
        let v = json!({
            "Id": "5b1e0c3a9d21abababababababababababababababababababababababababab",
            "Names": ["/webapp"],
            "Image": "nginx:1.27",
            "State": "running",
            "Status": "Up 2 hours (healthy)",
            "Created": 1_700_000_000_i64,
            "Ports": [{"PrivatePort": 80, "PublicPort": 8080, "Type": "tcp"}],
            "Labels": {"com.docker.compose.project": "dockpulse-dev"}
        });
        let info = container_from_list(&v).expect("valid");
        assert_eq!(info.name.as_ref(), "webapp");
        assert_eq!(info.image.as_ref(), "nginx:1.27");
        assert_eq!(info.state, crate::app::state::ContainerState::Running);
        assert_eq!(info.health, Health::Healthy);
        assert_eq!(info.created_at_ms, Some(1_700_000_000_000));
        assert_eq!(info.ports, vec!["8080->80/tcp".to_string()]);
        assert_eq!(info.compose_project.as_deref(), Some("dockpulse-dev"));
    }

    #[test]
    fn list_rejects_bad_ids_and_keeps_unknown_health() {
        assert!(container_from_list(&json!({"Id": "not-hex!"})).is_none());
        assert!(container_from_list(&json!({"Names": []})).is_none());
        let v = json!({
            "Id": "aabbccddaabbccdd",
            "State": "weird-state",
            "Status": "Up 3 hours"
        });
        let info = container_from_list(&v).expect("id ok");
        assert_eq!(info.health, Health::Unavailable);
        assert_eq!(info.state, crate::app::state::ContainerState::Unknown);
    }

    #[test]
    fn inspect_maps_lifecycle_detail() {
        let v = json!({
            "Id": "5b1e0c3a9d21abababababababababababababababababababababababababab",
            "Created": "2026-01-01T00:00:00.000000000Z",
            "Name": "/webapp",
            "State": {
                "Status": "exited",
                "Running": false,
                "OOMKilled": true,
                "ExitCode": 137,
                "StartedAt": "2026-01-01T01:00:00.000000000Z",
                "FinishedAt": "2026-01-01T02:00:00.000000000Z",
                "Health": {"Status": "unhealthy"}
            },
            "RestartCount": 3,
            "Config": {"Image": "nginx:1.27", "Labels": {}},
            "HostConfig": {"Memory": 1_073_741_824_i64}
        });
        let info = container_from_inspect(&v).expect("valid");
        assert_eq!(info.state, crate::app::state::ContainerState::Exited);
        assert_eq!(info.health, Health::Unhealthy);
        assert_eq!(info.exit_code, Some(137));
        assert!(info.oom_killed);
        assert_eq!(info.restart_count, 3);
        assert_eq!(info.mem_limit, Some(1_073_741_824));
        assert_eq!(info.started_at_ms, Some(1_767_229_200_000));
        assert_eq!(info.finished_at_ms, Some(1_767_232_800_000));
    }

    #[test]
    fn inspect_running_has_no_exit_code() {
        let v = json!({
            "Id": "aabbccddaabbccdd",
            "State": {"Status": "running", "ExitCode": 0, "Running": true}
        });
        let info = container_from_inspect(&v).expect("valid");
        assert_eq!(info.exit_code, None);
        assert_eq!(info.health, Health::Unavailable);
    }

    #[test]
    fn stats_map_v1_and_v2_memory() {
        let id = crate::app::state::ContainerId::new("aabbccdd");
        let v1 = json!({
            "read": "2026-01-01T00:00:01.000000000Z",
            "cpu_stats": {
                "cpu_usage": {"total_usage": 500},
                "system_cpu_usage": 9_000,
                "online_cpus": 8
            },
            "memory_stats": {"usage": 1_000, "limit": 2_000, "stats": {"cache": 400}},
            "networks": {"eth0": {"rx_bytes": 10, "tx_bytes": 20}},
            "blkio_stats": {"io_service_bytes_recursive": [
                {"major": 8, "minor": 0, "op": "Read", "value": 100},
                {"major": 8, "minor": 0, "op": "Write", "value": 50}
            ]}
        });
        let raw = stats_from_response(&v1, &id);
        assert_eq!(raw.cpu_total_ns, Some(500));
        assert_eq!(raw.system_ns, Some(9_000));
        assert_eq!(raw.online_cpus, Some(8));
        assert_eq!(raw.mem_usage, Some(1_000));
        assert_eq!(raw.mem_cache, Some(400));
        assert!(!raw.mem_partial);
        assert_eq!(raw.blk_read_bytes, Some(100));
        assert_eq!(raw.networks.len(), 1);
        assert_eq!(raw.networks[0].name.as_ref(), "eth0");

        let v2 = json!({
            "memory_stats": {"usage": 1_200, "limit": 0, "stats": {"inactive_file": 700}}
        });
        let raw2 = stats_from_response(&v2, &id);
        assert_eq!(raw2.mem_cache, Some(700));
        assert_eq!(raw2.mem_limit_raw, Some(0));
        assert_eq!(raw2.cpu_total_ns, None);
    }

    #[test]
    fn event_maps_die_with_exit_code() {
        let v = json!({
            "Type": "container",
            "Action": "die",
            "Actor": {
                "ID": "5b1e0c3a9d21abababababababababababababababababababababababababab",
                "Attributes": {"exitCode": "137", "image": "nginx:1.27"}
            },
            "time": 1_700_000_000_i64,
            "timeNano": 1_700_000_000_123_000_000_i64
        });
        let ev = event_from_message(&v).expect("valid");
        assert_eq!(ev.action, LifecycleAction::Died);
        assert_eq!(ev.exit_code, Some(137));
        assert_eq!(ev.at_unix_ms, Some(1_700_000_000_123));
        assert!(!ev.oom_killed, "137 alone never proves OOM");

        let vol = json!({"Type": "volume", "Action": "destroy", "Actor": {"ID": "x"}});
        assert!(event_from_message(&vol).is_none());
    }

    #[test]
    fn version_maps_fields() {
        let v = json!({"Version": "27.3.1", "ApiVersion": "1.47", "Os": "linux"});
        let info = version_from_response(&v);
        assert_eq!(info.server_version.as_deref(), Some("27.3.1"));
        assert_eq!(info.api_version.as_deref(), Some("1.47"));
        assert_eq!(info.os_type.as_deref(), Some("linux"));
    }
}
