//! Fixture-driven DTO + derivation tests. Payloads in
//! `tests/fixtures/docker/` mirror real Docker API responses (subset of
//! fields, exact shapes); these tests pin the mapping the live adapter runs
//! after serializing Bollard stubs, so a daemon-format surprise fails here
//! instead of in the field.

use dockpulse::{
    app::state::{ContainerId, ContainerState, Health},
    engine::{
        LifecycleAction, dto,
        stats::{derive, next_prev},
    },
};
use serde_json::{Value, json};

const ID_A: &str = "5b1e0c3a9d21abababababababababababababababababababababababababab";
const ID_B: &str = "c3a9d21aabbccdd0cdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcd";

fn parse(raw: &str) -> Value {
    serde_json::from_str(raw).expect("fixture is valid JSON")
}

#[test]
fn list_fixture_maps_both_containers() {
    let v = parse(include_str!("fixtures/docker/list.json"));
    let items = v.as_array().expect("list payload is an array");
    let mapped: Vec<_> = items.iter().filter_map(dto::container_from_list).collect();
    assert_eq!(mapped.len(), 2);

    let web = &mapped[0];
    assert_eq!(web.id.0.as_ref(), ID_A);
    assert_eq!(web.name.as_ref(), "webapp", "leading slash stripped");
    assert_eq!(web.image.as_ref(), "nginx:1.27");
    assert_eq!(web.state, ContainerState::Running);
    assert_eq!(
        web.health,
        Health::Healthy,
        "from the (healthy) status hint"
    );
    assert_eq!(web.created_at_ms, Some(1_767_225_600_000));
    assert_eq!(web.ports, vec!["8080->80/tcp", "443/tcp"]);
    assert_eq!(web.compose_project.as_deref(), Some("dockpulse-dev"));
    assert_eq!(web.status.as_ref(), "Up 2 hours (healthy)");

    let worker = &mapped[1];
    assert_eq!(worker.id.0.as_ref(), ID_B);
    assert_eq!(worker.state, ContainerState::Exited);
    assert_eq!(worker.health, Health::Unavailable);
}

#[test]
fn malformed_list_ids_are_skipped_not_rendered() {
    let mut v = parse(include_str!("fixtures/docker/list.json"));
    v[0]["Id"] = json!("not-a-container-id!");
    v[1]["Id"] = json!(42);
    let mapped: Vec<_> = v
        .as_array()
        .expect("array")
        .iter()
        .filter_map(dto::container_from_list)
        .collect();
    assert!(mapped.is_empty(), "bad identities never reach the table");
}

#[test]
fn inspect_running_fixture_maps_lifecycle() {
    let v = parse(include_str!("fixtures/docker/inspect-running.json"));
    let info = dto::container_from_inspect(&v).expect("valid inspect");
    assert_eq!(info.id.0.as_ref(), ID_A);
    assert_eq!(info.name.as_ref(), "webapp");
    assert_eq!(info.state, ContainerState::Running);
    assert_eq!(info.health, Health::Healthy);
    assert_eq!(info.started_at_ms, Some(1_767_225_605_000));
    assert_eq!(
        info.finished_at_ms, None,
        "zero time is unreported, not year 1"
    );
    assert_eq!(info.created_at_ms, Some(1_767_225_600_000));
    assert_eq!(info.restart_count, 1);
    assert_eq!(
        info.exit_code, None,
        "running containers report ExitCode 0/none"
    );
    assert_eq!(info.mem_limit, None, "Memory 0 means unlimited");
    assert!(!info.oom_killed);
}

#[test]
fn inspect_exited_fixture_maps_exit_oom_and_limit() {
    let v = parse(include_str!("fixtures/docker/inspect-exited.json"));
    let info = dto::container_from_inspect(&v).expect("valid inspect");
    assert_eq!(info.state, ContainerState::Exited);
    assert_eq!(info.exit_code, Some(137));
    assert!(info.oom_killed);
    assert_eq!(info.restart_count, 4);
    assert_eq!(
        info.health,
        Health::Unavailable,
        "no Health object reported"
    );
    assert_eq!(info.finished_at_ms, Some(1_767_232_800_000));
    assert_eq!(info.mem_limit, Some(536_870_912));
}

#[test]
fn stats_v1_fixture_derives_cpu_memory_and_io_rates() {
    let id = ContainerId::new(ID_A);
    let v1 = parse(include_str!("fixtures/docker/stats-v1.json"));
    let raw1 = dto::stats_from_response(&v1, &id);
    assert_eq!(raw1.cpu_total_ns, Some(2_500_000_000));
    assert_eq!(raw1.online_cpus, Some(8));
    assert_eq!(raw1.mem_cache, Some(500_000_000), "cgroup v1 cache");
    assert!(!raw1.mem_partial);
    assert_eq!(raw1.blk_read_bytes, Some(2_000_000));
    assert_eq!(raw1.blk_write_bytes, Some(1_000_000));
    assert_eq!(raw1.blk_read_ops, Some(100));

    let prev = next_prev(&raw1, 0);
    let first = derive(&raw1, None, 0, 1_000, None);
    assert_eq!(first.cpu_pct, None, "no baseline yet");
    assert_eq!(first.mem_used, Some(1_000_000_000), "usage - cache");
    assert_eq!(first.mem_pct, Some(46.6));

    // Second sample 1s later: +250ms CPU over 1s system delta on 8 cores.
    let mut v2 = v1.clone();
    v2["cpu_stats"]["cpu_usage"]["total_usage"] = json!(2_750_000_000_u64);
    v2["cpu_stats"]["system_cpu_usage"] = json!(41_000_000_000_u64);
    v2["networks"]["eth0"]["rx_bytes"] = json!(1_002_000_u64);
    v2["blkio_stats"]["io_service_bytes_recursive"][0]["value"] = json!(2_002_000_u64);
    let raw2 = dto::stats_from_response(&v2, &id);
    let second = derive(&raw2, Some(&prev), 1_000, 1_000, None);
    assert_eq!(second.cpu_pct, Some(200.0));
    assert_eq!(second.net_rx_bps, Some(2_000.0));
    assert_eq!(second.blk_read_bps, Some(2_000.0));
    assert_eq!(second.net_rx_bytes, Some(1_002_000));
    assert!(!second.reset);
}

#[test]
fn stats_v2_fixture_uses_inactive_file_and_unlimited_sentinel() {
    let id = ContainerId::new(ID_A);
    let v = parse(include_str!("fixtures/docker/stats-v2.json"));
    let raw = dto::stats_from_response(&v, &id);
    assert_eq!(raw.mem_cache, Some(300_000_000), "cgroup v2 inactive_file");
    assert_eq!(raw.mem_limit_raw, Some(9_223_372_036_854_771_712));
    assert_eq!(
        raw.blk_read_bytes, None,
        "null blkio arrays stay unavailable"
    );

    let metrics = derive(&raw, None, 0, 1_000, None);
    assert_eq!(metrics.mem_used, Some(500_000_000));
    assert_eq!(metrics.mem_limit, None, "sentinel limit is unlimited");
    assert_eq!(metrics.mem_pct, None);
}

#[test]
fn events_fixture_maps_actions_and_drops_non_containers() {
    let v = parse(include_str!("fixtures/docker/events.json"));
    let mapped: Vec<_> = v
        .as_array()
        .expect("array")
        .iter()
        .filter_map(dto::event_from_message)
        .collect();
    assert_eq!(mapped.len(), 4, "the volume event is dropped");

    assert_eq!(mapped[0].action, LifecycleAction::Started);
    assert_eq!(mapped[0].id.0.as_ref(), ID_A);
    assert_eq!(mapped[1].action, LifecycleAction::HealthUnhealthy);
    assert_eq!(mapped[2].action, LifecycleAction::OomKilled);
    assert!(mapped[2].oom_killed);
    assert_eq!(mapped[3].action, LifecycleAction::Died);
    assert_eq!(mapped[3].exit_code, Some(137));
    assert!(
        !mapped[3].oom_killed,
        "exit 137 alone never proves an OOM kill"
    );
    assert_eq!(mapped[3].at_unix_ms, Some(1_767_232_800_123));
    assert_eq!(mapped[3].epoch, 0, "collector stamps the epoch");
}

#[test]
fn version_fixture_maps_identity() {
    let v = parse(include_str!("fixtures/docker/version.json"));
    let info = dto::version_from_response(&v);
    assert_eq!(info.server_version.as_deref(), Some("27.3.1"));
    assert_eq!(info.api_version.as_deref(), Some("1.47"));
    assert_eq!(info.os_type.as_deref(), Some("linux"));
}
