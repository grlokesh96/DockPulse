//! Phase 08 Podman adapter verification: compat/libpod fixture
//! mapping through the shared DTO layer, discovery ordering, error
//! remediation, and identical CPU/memory math. No daemon is contacted
//! (connect-failure cases use nonexistent socket paths only).

use std::sync::Arc;

use dockpulse::{
    app::state::{ContainerId, ContainerState, Health},
    engine::{
        Engine, EngineError,
        discovery::{
            EngineKind, EngineSource, candidates, connect_source, no_engine_error, remediate,
            socket_exists,
        },
        dto,
        endpoint::Endpoint,
        mock::MockEngine,
        podman::container_from_podman_value,
        stats,
    },
};

fn fixture(name: &str) -> serde_json::Value {
    let path = format!("tests/fixtures/podman/{name}");
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path}: {e}"));
    serde_json::from_str(&text).expect("fixture is valid JSON")
}

#[tokio::test]
async fn lists_rootless_containers_via_compat_mapping() {
    let list = fixture("list_compat.json");
    let containers: Vec<_> = list
        .as_array()
        .expect("compat list is an array")
        .iter()
        .filter_map(container_from_podman_value)
        .collect();
    assert_eq!(containers.len(), 2);
    let db = &containers[0];
    assert_eq!(db.name.as_ref(), "db-cache");
    assert_eq!(db.image.as_ref(), "postgres:15");
    assert_eq!(db.state, ContainerState::Running);
    assert_eq!(db.health, Health::Healthy, "compat (healthy) suffix maps");
    assert_eq!(db.compose_project.as_deref(), Some("data"));

    // The mock engine serves the same mapped records (parity surface
    // the collector tests use); Podman rows flow through unchanged.
    let mock = MockEngine::new();
    mock.set_containers(containers.clone());
    let listed = mock.list_containers().await.expect("mock lists");
    assert_eq!(listed.len(), 2);
}

#[test]
fn maps_compat_health_status() {
    let inspect = fixture("inspect_compat.json");
    let info = dto::container_from_inspect(&inspect).expect("inspect maps");
    assert_eq!(info.state, ContainerState::Running);
    assert_eq!(info.health, Health::Healthy);
    assert_eq!(info.restart_count, 2);
    assert_eq!(info.mem_limit, Some(268_435_456));
    // StartedAt parsed; FinishedAt is the Go zero time -> None.
    assert!(info.started_at_ms.is_some());
    assert!(info.finished_at_ms.is_none());

    // Unhealthy suffix in list Status is evidence of failure, and
    // absent health evidence stays Unavailable (never Unhealthy).
    let unhealthy = serde_json::json!({
        "Id": "a1b2c3d4e5f6a1b2c3d4e5f6",
        "Names": ["/sick"], "Image": "x:1", "State": "running",
        "Status": "Up 5 minutes (unhealthy)"
    });
    let info = container_from_podman_value(&unhealthy).expect("maps");
    assert_eq!(info.health, Health::Unhealthy);
    let silent = serde_json::json!({
        "Id": "a1b2c3d4e5f6a1b2c3d4e5f6",
        "Names": ["/quiet"], "Image": "x:1", "State": "running",
        "Status": "Up 5 minutes"
    });
    let info = container_from_podman_value(&silent).expect("maps");
    assert_eq!(info.health, Health::Unavailable);
}

#[test]
fn podman_missing_block_io_is_none_not_zero() {
    let raw = dto::stats_from_response(
        &fixture("stats_rootless_cgroupv2.json"),
        &ContainerId::new("a1b2c3d4e5f6a1b2c3d4e5f6"),
    );
    // Rootless cgroup v2 Podman reports no blkio series: unavailable,
    // never a fabricated zero.
    assert_eq!(raw.blk_read_bytes, None);
    assert_eq!(raw.blk_write_bytes, None);
    assert_eq!(raw.blk_read_ops, None);
    assert_eq!(raw.blk_write_ops, None);
    // cgroup v2 inactive_file is honoured as the cache figure.
    assert_eq!(raw.mem_cache, Some(10_485_760));
    assert!(!raw.mem_partial);
}

#[test]
fn cpu_math_is_identical_to_docker() {
    let id = ContainerId::new("a1b2c3d4e5f6a1b2c3d4e5f6");
    let podman_raw = dto::stats_from_response(&fixture("stats_rootless_cgroupv2.json"), &id);
    let docker_raw = dto::stats_from_response(&fixture("stats_docker_cgroupv1.json"), &id);
    let prev = stats::PrevSample {
        cpu_total_ns: 1_000_000_000,
        system_ns: 99_000_000_000,
        online_cpus: 2,
        net_rx_bytes: Some(0),
        net_tx_bytes: Some(0),
        blk_read_bytes: None,
        blk_write_bytes: None,
        blk_read_ops: None,
        blk_write_ops: None,
        at_ms: 0,
    };
    let podman = stats::derive(&podman_raw, Some(&prev), 1_000, 1_000, None);
    let docker = stats::derive(&docker_raw, Some(&prev), 1_000, 1_000, None);
    // Same counters in, same derived CPU/memory/network out — the
    // shared mapping makes engine differences invisible to the math.
    assert_eq!(podman.cpu_pct, docker.cpu_pct);
    assert!(podman.cpu_pct.is_some());
    assert_eq!(podman.mem_used, docker.mem_used);
    assert_eq!(podman.mem_used, Some(104_857_600 - 10_485_760));
    assert_eq!(podman.mem_pct, docker.mem_pct);
    assert_eq!(podman.net_rx_bytes, docker.net_rx_bytes);
    // The one documented difference: block I/O exists on the Docker
    // cgroup-v1 payload and is honestly absent on rootless Podman.
    assert_eq!(podman.blk_read_bytes, None);
    assert_eq!(docker.blk_read_bytes, Some(4096));
}

#[test]
fn podman_restart_policy_differs_but_no_spike() {
    // Podman's compat State still reports `running` while its restart
    // policy acts; DockPulse maps the vocabulary only, so no phantom
    // spike appears in derived rates.
    let entry = serde_json::json!({
        "Id": "a1b2c3d4e5f6a1b2c3d4e5f6",
        "Names": ["/flappy"], "Image": "x:1",
        "State": "restarting", "Status": "Restarting (1) 2 seconds ago"
    });
    let info = container_from_podman_value(&entry).expect("maps");
    assert_eq!(info.state, ContainerState::Restarting);
    let raw = dto::stats_from_response(&fixture("stats_rootless_cgroupv2.json"), &info.id);
    let metrics = stats::derive(&raw, None, 1_000, 1_000, None);
    // First sample: gauges only, no rate spike from missing prev.
    assert_eq!(metrics.cpu_pct, None);
    assert!(metrics.mem_used.is_some());
}

#[test]
fn libpod_shaped_entries_map() {
    let list = fixture("list_libpod.json");
    let containers: Vec<_> = list
        .as_array()
        .expect("libpod list is an array")
        .iter()
        .filter_map(container_from_podman_value)
        .collect();
    assert_eq!(containers.len(), 2);
    assert_eq!(containers[0].name.as_ref(), "metrics-sidecar");
    // libpod `configured` normalizes onto Docker's exited-like state.
    assert_eq!(containers[0].state, ContainerState::Exited);
    assert_eq!(containers[1].state, ContainerState::Paused);
}

#[test]
fn version_detection_covers_compat_and_libpod() {
    assert!(dto::version_indicates_podman(&fixture(
        "version_compat.json"
    )));
    assert!(dto::version_indicates_podman(&fixture(
        "version_libpod.json"
    )));
    let info = dto::version_from_response(&fixture("version_compat.json"));
    assert!(info.is_podman);
    assert_eq!(info.server_version.as_deref(), Some("4.9.3"));
    let docker = serde_json::json!({"Version": "24.0.7", "ApiVersion": "1.43"});
    assert!(!dto::version_indicates_podman(&docker));
}

#[test]
fn rootless_permission_maps_to_remediation() {
    for err in [
        EngineError::Forbidden("HTTP 403".into()),
        EngineError::Unavailable("socket permission denied".into()),
    ] {
        match remediate(err) {
            EngineError::Forbidden(msg) => {
                assert!(msg.contains("rootless"), "{msg}");
                assert!(msg.contains("podman.sock"), "{msg}");
                assert!(!msg.to_lowercase().contains("sudo"), "{msg}");
            }
            other => panic!("expected Forbidden remediation, got {other:?}"),
        }
    }
    // Non-permission errors pass through untouched.
    let timeout = remediate(EngineError::Timeout);
    assert_eq!(timeout, EngineError::Timeout);
}

#[test]
fn discovery_prefers_explicit_host() {
    for kind in [EngineKind::Auto, EngineKind::Docker, EngineKind::Podman] {
        let got = candidates(
            kind,
            Some("unix:///tmp/explicit.sock"),
            Some("/run/user/1000"),
        );
        assert_eq!(got.len(), 1, "{kind:?} must not probe past explicit");
    }
}

#[test]
fn discovery_finds_rootless_socket_from_xdg() {
    let got = candidates(EngineKind::Podman, None, Some("/run/user/1000"));
    assert_eq!(
        got[0],
        Endpoint::Unix("/run/user/1000/podman/podman.sock".into())
    );
    let got = candidates(EngineKind::Auto, None, Some("/run/user/1000"));
    assert_eq!(
        got[0],
        Endpoint::platform_default(),
        "auto tries Docker first"
    );
    assert_eq!(
        got[1],
        Endpoint::Unix("/run/user/1000/podman/podman.sock".into())
    );
}

#[test]
fn discovery_falls_back_to_run_podman() {
    let got = candidates(EngineKind::Podman, None, None);
    assert_eq!(got, vec![Endpoint::Unix("/run/podman/podman.sock".into())]);
    let got = candidates(EngineKind::Podman, None, Some(""));
    assert_eq!(got.len(), 1, "empty XDG skips the rootless candidate");
    assert_eq!(
        candidates(EngineKind::Docker, None, Some("/run/user/1000")),
        vec![Endpoint::platform_default()],
        "docker selection never probes podman sockets"
    );
}

#[test]
fn discovery_reports_all_candidates_when_none_work() {
    let cands = candidates(EngineKind::Podman, None, Some("/run/user/1000"));
    match no_engine_error(EngineKind::Podman, &cands) {
        EngineError::Unavailable(msg) => {
            assert!(msg.contains("/run/user/1000/podman/podman.sock"), "{msg}");
            assert!(msg.contains("/run/podman/podman.sock"), "{msg}");
            assert!(msg.contains("podman system connection list"), "{msg}");
        }
        other => panic!("expected Unavailable, got {other:?}"),
    }
}

#[test]
fn discovery_validates_socket_file_presence() {
    // NOTE: probe file lives under temp_dir(), not a hardcoded "/tmp/…"
    // path — a rooted "/tmp" does not exist on Windows (it resolves to
    // `\tmp` on the current drive), which failed this test in CI there.
    let unique_name = format!(
        "dockpulse-sock-check-{}-{}.sock",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    );
    let unique = std::env::temp_dir().join(unique_name);
    let unique_str = unique.to_str().expect("temp path is UTF-8");
    assert!(
        !socket_exists(unique_str),
        "missing socket is not a candidate"
    );
    std::fs::write(&unique, b"").expect("create probe file");
    assert!(
        socket_exists(unique_str),
        "present path counts as a candidate"
    );
    let _ = std::fs::remove_file(&unique);
}

#[cfg(unix)]
#[tokio::test]
async fn unavailable_podman_socket_is_an_actionable_error() {
    let source = EngineSource::Fixed(Ok(Endpoint::Unix(
        "/nonexistent/dockpulse/podman.sock".into(),
    )));
    let result = connect_source(&source).await;
    match result {
        Err(EngineError::Unavailable(_) | EngineError::Forbidden(_)) => {}
        Err(other) => panic!("expected reachability error, got {other:?}"),
        Ok(_) => panic!("a nonexistent socket must not connect"),
    }
}

/// On non-Unix platforms a Unix endpoint is rejected up front as
/// incompatible ("unix sockets are not available on this platform") —
/// that is the actionable outcome there, and the production mapping
/// is deliberate (see `engine::docker::connect_raw`).
#[cfg(not(unix))]
#[tokio::test]
async fn unavailable_unix_endpoint_is_incompatible_off_unix() {
    let source = EngineSource::Fixed(Ok(Endpoint::Unix(
        "/nonexistent/dockpulse/podman.sock".into(),
    )));
    match connect_source(&source).await {
        Err(EngineError::Incompatible(_)) => {}
        Err(other) => panic!("expected Incompatible, got {other:?}"),
        Ok(_) => panic!("a Unix endpoint must not connect off Unix"),
    }
}

#[tokio::test]
async fn invalid_explicit_endpoint_is_rejected_without_fallback() {
    // https needs TLS this build deliberately lacks; the explicit
    // value must be rejected, never silently replaced by a probe.
    let source = EngineSource::Discover {
        kind: EngineKind::Podman,
        explicit: Some("https://127.0.0.1:2376".into()),
    };
    match connect_source(&source).await {
        Err(EngineError::Incompatible(_)) => {}
        Err(other) => panic!("expected Incompatible, got {other:?}"),
        Ok(_) => panic!("https endpoint must not connect"),
    }
}

#[tokio::test]
async fn mock_engine_satisfies_the_shared_trait_surface() {
    // Compile-level parity: the same Arc<dyn Engine> the collector
    // holds can be a MockEngine in tests, actions included.
    let mock = Arc::new(MockEngine::new());
    mock.set_containers(vec![]);
    let engine: Arc<dyn dockpulse::engine::Engine> = mock.clone();
    let info = engine.ping().await.expect("mock ping");
    assert!(!info.is_podman, "docker-flavoured mock by default");
    assert_eq!(mock.action_calls(), 0);
}
