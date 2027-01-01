//! Live-engine smoke test. Ignored by default: it needs a real
//! Docker-compatible engine (Docker or Podman) reachable through the
//! standard discovery order. Run explicitly with:
//! `cargo test --test live_engine -- --ignored --nocapture`
//! (or simply run `scripts/verify-live.sh`).
//!
//! The engine is only ever read (ping/version/list/inspect/stats);
//! nothing is mutated. When no engine answers, the test prints why
//! and passes (a loud skip). Set `DOCKPULSE_LIVE_EXPECT=1` to make
//! an unreachable engine a hard failure instead —
//! `scripts/verify-live.sh` does this automatically when it detects
//! a daemon.

use std::time::Duration;

use dockpulse::{
    app::state::ContainerState,
    engine::{
        Engine,
        discovery::{EngineKind, EngineSource, connect_source},
    },
};

fn live_expected() -> bool {
    std::env::var("DOCKPULSE_LIVE_EXPECT").is_ok_and(|v| v == "1")
}

#[tokio::test]
#[ignore = "requires a running Docker-compatible engine"]
async fn live_engine_discovery_ping_list_stats() {
    let source = EngineSource::Discover {
        kind: EngineKind::Auto,
        explicit: None,
    };
    let connected =
        tokio::time::timeout(Duration::from_secs(10), connect_source(&source)).await;
    let (engine, endpoint) = match connected {
        Ok(Ok(pair)) => pair,
        Ok(Err(error)) => {
            if live_expected() {
                panic!("DOCKPULSE_LIVE_EXPECT=1 but no engine answered: {error:?}");
            }
            eprintln!("SKIP live_engine: no engine answered discovery ({error:?})");
            eprintln!("hint: start Docker/Podman, or see scripts/verify-live.sh");
            return;
        }
        Err(_) => {
            if live_expected() {
                panic!("DOCKPULSE_LIVE_EXPECT=1 but discovery timed out");
            }
            eprintln!("SKIP live_engine: discovery timed out after 10s");
            return;
        }
    };
    eprintln!("live engine: {}", endpoint.describe());
    let info = engine.ping().await.expect("ping/version succeeds");
    eprintln!(
        "ping: api={:?} server={:?} os={:?} podman={}",
        info.api_version, info.server_version, info.os_type, info.is_podman
    );
    assert!(
        info.api_version.is_some() || info.server_version.is_some(),
        "engine reports some identity: {info:?}"
    );
    let containers = engine
        .list_containers()
        .await
        .expect("list_containers succeeds");
    eprintln!("list: {} container(s)", containers.len());
    if let Some(first) = containers.first() {
        let inspected = engine
            .inspect_container(&first.id)
            .await
            .expect("inspect_container succeeds");
        eprintln!(
            "inspect[0]: name={} state={:?}",
            inspected.name, inspected.state
        );
        if matches!(inspected.state, ContainerState::Running) {
            let stats = engine
                .stats_once(&first.id)
                .await
                .expect("stats_once succeeds");
            eprintln!(
                "stats[0]: cpu_total_ns={:?} mem_usage={:?}",
                stats.cpu_total_ns, stats.mem_usage
            );
        }
    }
}
