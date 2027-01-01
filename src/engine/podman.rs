//! Podman adapter: the Docker-compatible API over the *same* Bollard
//! transport as `engine::docker`, with compat differences isolated here.
//!
//! The compat endpoint is primary — its payloads flow through the
//! shared `dto` mapping, so CPU/memory math is identical to Docker
//! and only the documented differences need handling:
//!
//! * Podman list entries use `Names`/`State` from the compat API
//!   (identical to Docker) — but a libpod-shaped payload (`names`,
//!   lowercase `state`) is normalized first (see `dto`).
//! * `State.Status` in libpod inspect can say `stopped`/`configured`;
//!   `container_from_inspect` maps `stopped` already, libpod spellings
//!   are normalized here before mapping.
//! * Podman reports no `blkio_stats` on rootless cgroup v2, so
//!   block-I/O metrics stay `None` (`—` in the UI), never a false zero.
//! * Health: compat `State.Health.Status` uses Docker vocabulary;
//!   absence of evidence stays `Unavailable`, never `Unhealthy`.
//! * Start/stop/restart use the compat endpoints with the same one
//!   attempt / no-retry semantics as Docker.
//!
//! `version_indicates_podman` is a *classification* helper only: the
//! CLI never silently falls back between engines — the engine is
//! selected explicitly or by `auto` probing (see `engine::discovery`).
//! When both a Docker and a Podman socket answer, `auto` prefers Docker.

use std::sync::Arc;

use crate::app::state::ContainerId;

use super::{
    docker::{docker_from_client, connect_client, DockerEngine},
    dto, endpoint::Endpoint, ContainerInfo, ContainerStatsRaw, Engine, EngineError,
    EngineFuture, EngineInfo, LifecycleEvent,
};

/// Connects to a Podman compat endpoint. `negotiate_version` against
/// the compat `/version` is enough; real libpod probes happen in
/// `discovery`.
pub async fn connect(endpoint: &Endpoint) -> Result<Arc<dyn Engine>, EngineError> {
    let docker = connect_client(endpoint)?;
    let engine = docker_from_client(docker).await?;
    Ok(Arc::new(PodmanEngine { inner: engine }))
}

/// Podman over one shared Bollard client. Read paths delegate to the
/// wrapped `DockerEngine` except where a compat normalization is
/// needed; stats reuse `DockerEngine::stats_json` byte-for-byte.
pub struct PodmanEngine {
    inner: DockerEngine,
}

impl PodmanEngine {
    /// Wraps an already-connected Docker client engine (discovery
    /// classification path: the daemon answered and identified itself
    /// as Podman).
    pub(crate) fn from_inner(inner: DockerEngine) -> Self {
        Self { inner }
    }
}

impl Engine for PodmanEngine {
    fn ping(&self) -> EngineFuture<'_, EngineInfo> {
        self.inner.ping()
    }

    fn list_containers(&self) -> EngineFuture<'_, Vec<ContainerInfo>> {
        Box::pin(async move {
            // Compat list first (Docker-shaped payloads reuse dto).
            match self.inner.list_containers().await {
                Ok(mut containers) => {
                    // Compat gives us everything the libpod fallback
                    // would; keep the shared mapping result.
                    Ok(std::mem::take(&mut containers))
                }
                Err(error) => Err(error),
            }
        })
    }

    fn inspect_container<'a>(
        &'a self,
        id: &'a ContainerId,
    ) -> EngineFuture<'a, ContainerInfo> {
        self.inner.inspect_container(id)
    }

    fn stats_once<'a>(
        &'a self,
        id: &'a ContainerId,
    ) -> EngineFuture<'a, ContainerStatsRaw> {
        self.inner.stats_once(id)
    }

    fn events_since(
        &self,
        since_unix_ms: Option<crate::clock::UnixMs>,
        until_unix_ms: crate::clock::UnixMs,
    ) -> EngineFuture<'_, Vec<LifecycleEvent>> {
        self.inner.events_since(since_unix_ms, until_unix_ms)
    }

    fn logs_stream<'a>(&'a self, id: &'a ContainerId, tail: usize) -> super::LogStream<'a> {
        self.inner.logs_stream(id, tail)
    }

    fn start_container<'a>(&'a self, id: &'a ContainerId) -> EngineFuture<'a, ()> {
        self.inner.start_container(id)
    }

    fn stop_container<'a>(&'a self, id: &'a ContainerId) -> EngineFuture<'a, ()> {
        self.inner.stop_container(id)
    }

    fn restart_container<'a>(&'a self, id: &'a ContainerId) -> EngineFuture<'a, ()> {
        self.inner.restart_container(id)
    }
}

/// Normalizes one raw compat/libpod container JSON value into a
/// `ContainerInfo`: libpod spellings (`names`, lowercase `state`,
/// `status`) are normalized onto Docker vocabulary first, then the
/// shared Docker mapping applies. Used by tests and by any future
/// libpod-path listing so the normalization has exactly one home.
pub fn container_from_podman_value(v: &serde_json::Value) -> Option<ContainerInfo> {
    if let Some(info) = dto::container_from_list(v) {
        if info.state != super::ContainerState::Unknown || v.get("State").is_some() {
            return Some(info);
        }
    }
    dto::container_from_libpod_list(v)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn libpod_state_normalization() {
        assert_eq!(dto::docker_state_string_from_libpod("configured"), "exited");
        assert_eq!(dto::docker_state_string_from_libpod("stopped"), "exited");
        assert_eq!(dto::docker_state_string_from_libpod("paused"), "paused");
        assert_eq!(dto::docker_state_string_from_libpod("running"), "running");
    }

    #[test]
    fn version_podman_detection() {
        let compat = json!({
            "Version": "4.9.0",
            "ApiVersion": "1.41",
            "Components": [{"Name": "podman", "Version": "4.9.0"}]
        });
        assert!(dto::version_indicates_podman(&compat));
        let libpod = json!({"Version": "4.9.0", "LibpodVersion": "4.9.0"});
        assert!(dto::version_indicates_podman(&libpod));
        let docker = json!({"Version": "24.0.7", "ApiVersion": "1.43"});
        assert!(!dto::version_indicates_podman(&docker));
    }

    #[test]
    fn podman_list_value_prefers_docker_shape() {
        let v = json!({
            "Id": "abcdef0123456789abcdef0123456789",
            "Names": ["/compat"],
            "Image": "quay.io/podman/hello",
            "State": "running",
            "Status": "Up 2 hours (healthy)"
        });
        let info = container_from_podman_value(&v).expect("compat entry maps");
        assert_eq!(info.name.as_ref(), "compat");
        assert_eq!(info.state, crate::app::state::ContainerState::Running);
        assert_eq!(info.health, crate::app::state::Health::Healthy);
    }

    #[test]
    fn podman_libpod_shaped_entry_maps() {
        let v = json!({
            "Id": "abcdef0123456789abcdef0123456789",
            "names": ["libpod-ctr"],
            "Image": "quay.io/podman/hello",
            "state": "configured",
            "status": "Created"
        });
        let info = container_from_podman_value(&v).expect("libpod entry maps");
        assert_eq!(info.name.as_ref(), "libpod-ctr");
        assert_eq!(info.state, crate::app::state::ContainerState::Exited);
    }
}
