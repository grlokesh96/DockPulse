//! Live-engine smoke test. Ignored by default: it needs a real
//! Docker-compatible engine reachable at the resolved endpoint
//! (`DOCKER_HOST` or the platform socket). Run explicitly with:
//! `cargo test --test live_engine -- --ignored`
//! The engine is only ever read (ping/version/list); nothing is mutated.

#[tokio::test]
#[ignore = "requires a running Docker-compatible engine"]
async fn live_engine_ping_and_list() {
    let endpoint = dockpulse::engine::endpoint::resolve(None).expect("endpoint resolves");
    let engine =
        dockpulse::engine::docker::connect(&endpoint)
            .await
            .expect("connects to the engine");
    let info = engine.ping().await.expect("ping/version succeeds");
    assert!(
        info.api_version.is_some() || info.server_version.is_some(),
        "engine reports some identity: {info:?}"
    );
    let containers = engine
        .list_containers()
        .await
        .expect("list_containers succeeds");
    // Contents are environment-dependent; success of the call is the test.
    eprintln!("live engine: {} container(s) visible", containers.len());
}
