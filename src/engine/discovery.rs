//! Engine endpoint discovery for `auto` selection and `--engine podman`.
//!
//! Order (documented in the README): an explicit `--host`/`DOCKER_HOST`
//! endpoint wins outright — discovery never second-guesses it. Without
//! one, `auto` probes Docker's platform default first, then the two
//! Podman candidates: `$XDG_RUNTIME_DIR/podman/podman.sock` (rootless),
//! then `/run/podman/podman.sock` (rootful). `--engine podman` skips the
//! Docker candidate. `podman system connection list` is *documented*
//! as a manual fallback step; its output is never parsed here.
//!
//! There is no silent cross-engine fallback beyond this explicit
//! order: an explicit endpoint is used exactly as given, and an
//! unreachable candidate surfaces an actionable error listing every
//! candidate tried.

use std::path::PathBuf;

use crate::error::PERMISSION_REMEDIATION;

use super::{endpoint::Endpoint, Engine, EngineError};

/// Which engine the user asked for (`--engine`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum EngineKind {
    /// Probe Docker first, then Podman candidates.
    #[default]
    Auto,
    Docker,
    Podman,
}

impl EngineKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Docker => "docker",
            Self::Podman => "podman",
        }
    }

    /// Parses the CLI value. `None` for anything else (caller exits 2).
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "auto" => Some(Self::Auto),
            "docker" => Some(Self::Docker),
            "podman" => Some(Self::Podman),
            _ => None,
        }
    }
}

/// Rootless Podman socket candidate for an `XDG_RUNTIME_DIR` value.
pub fn rootless_podman_candidate(xdg_runtime_dir: Option<&str>) -> Option<Endpoint> {
    let dir = xdg_runtime_dir.map(str::trim).filter(|v| !v.is_empty())?;
    Some(Endpoint::Unix(format!("{dir}/podman/podman.sock")))
}

/// Rootful Podman socket candidate.
pub fn rootful_podman_candidate() -> Endpoint {
    Endpoint::Unix("/run/podman/podman.sock".to_owned())
}

/// Ordered endpoint candidates for a selection. Pure: environment
/// values are passed in so tests never touch the process environment.
pub fn candidates(
    kind: EngineKind,
    explicit: Option<&str>,
    xdg_runtime_dir: Option<&str>,
) -> Vec<Endpoint> {
    if let Some(value) = explicit.map(str::trim).filter(|v| !v.is_empty()) {
        // Explicit wins outright; a parse failure is reported by the
        // caller through `endpoint::resolve` semantics.
        return vec![Endpoint::Unix(value.to_owned())];
    }
    let mut out = Vec::new();
    if kind != EngineKind::Podman {
        out.push(Endpoint::platform_default());
    }
    if kind != EngineKind::Docker {
        if let Some(rootless) = rootless_podman_candidate(xdg_runtime_dir) {
            out.push(rootless);
        }
        out.push(rootful_podman_candidate());
    }
    out
}

/// Joins candidate descriptions for error messages.
fn describe_candidates(candidates: &[Endpoint]) -> String {
    candidates
        .iter()
        .map(Endpoint::describe)
        .collect::<Vec<_>>()
        .join(", ")
}

/// Actionable error when no candidate answered: lists every candidate,
/// names the manual `podman system connection list` step, and never
/// suggests privilege escalation.
pub fn no_engine_error(kind: EngineKind, candidates: &[Endpoint]) -> EngineError {
    let tried = describe_candidates(candidates);
    EngineError::Unavailable(format!(
        "no {} engine answered at any candidate endpoint (tried: {tried}); \
         check the daemon is running, or run `podman system connection list` \
         to locate a Podman socket and pass it with --host",
        kind.as_str()
    ))
}

/// Adds rootless/socket remediation to a permission failure. Other
/// errors pass through unchanged.
pub fn remediate(error: EngineError) -> EngineError {
    let permission = match &error {
        EngineError::Forbidden(_) => true,
        EngineError::Unavailable(msg) => msg.contains("permission"),
        _ => false,
    };
    if permission {
        EngineError::Forbidden(PERMISSION_REMEDIATION.to_owned())
    } else {
        error
    }
}

/// True when `path` exists (candidate pre-check; a missing socket is
/// "unavailable", never a hard failure).
pub fn socket_exists(path: &str) -> bool {
    PathBuf::from(path).exists()
}

/// Where engines come from: a fixed endpoint (tests, headless paths)
/// or discovery by selection. The collector, log manager, and the
/// guarded-action executor all connect through the same source so
/// they can never silently talk to different engines.
#[derive(Debug, Clone)]
pub enum EngineSource {
    Fixed(Result<Endpoint, EngineError>),
    Discover {
        kind: EngineKind,
        /// Explicit `--host` value; `None` falls back to `DOCKER_HOST`,
        /// then to candidate probing.
        explicit: Option<String>,
    },
}

/// The explicit endpoint for a selection: `--host` first, then
/// `DOCKER_HOST`. Whitespace-only counts as unset. (Environment reads
/// stay in the engine layer.)
fn explicit_endpoint(explicit: Option<&str>) -> Option<String> {
    if let Some(value) = explicit.map(str::trim).filter(|v| !v.is_empty()) {
        return Some(value.to_owned());
    }
    if let Ok(value) = std::env::var("DOCKER_HOST") {
        let value = value.trim();
        if !value.is_empty() {
            return Some(value.to_owned());
        }
    }
    None
}

/// Human-facing selection label for the action dialog and audit
/// records: `<kind> <endpoint describe>`. Never contains credentials
/// ([`Endpoint::describe`] redacts userinfo).
pub fn selection_label(kind: EngineKind, explicit: Option<&str>) -> String {
    if let Some(raw) = explicit_endpoint(explicit) {
        return match Endpoint::parse(&raw) {
            Ok(endpoint) => format!("{} {}", kind.as_str(), endpoint.describe()),
            Err(_) => format!("{} (invalid endpoint)", kind.as_str()),
        };
    }
    let xdg = std::env::var("XDG_RUNTIME_DIR").ok();
    match candidates(kind, None, xdg.as_deref()).first() {
        Some(endpoint) => format!("{} {}", kind.as_str(), endpoint.describe()),
        None => kind.as_str().to_owned(),
    }
}

/// Connects through `source`, returning the engine and the endpoint
/// that answered. `Discover` with an explicit endpoint connects to
/// exactly that endpoint (classified by `kind`; `auto` classifies by
/// the daemon's own version answer). Without one, candidates are
/// probed in order and the first answering daemon wins; if none
/// answer, the error lists every candidate. Callers wrap with their
/// own timeout; this function makes no retries beyond the candidate
/// walk.
pub async fn connect_source(
    source: &EngineSource,
) -> Result<(std::sync::Arc<dyn super::Engine>, Endpoint), EngineError> {
    match source {
        EngineSource::Fixed(Ok(endpoint)) => {
            let engine = super::docker::connect(endpoint).await?;
            Ok((engine, endpoint.clone()))
        }
        EngineSource::Fixed(Err(error)) => Err(error.clone()),
        EngineSource::Discover { kind, explicit } => {
            connect_discovered(*kind, explicit.as_deref()).await
        }
    }
}

async fn connect_discovered(
    kind: EngineKind,
    explicit: Option<&str>,
) -> Result<(std::sync::Arc<dyn super::Engine>, Endpoint), EngineError> {
    if let Some(raw) = explicit_endpoint(explicit) {
        let endpoint = Endpoint::parse(&raw)?;
        let engine = connect_at(&endpoint, kind).await?;
        return Ok((engine, endpoint));
    }
    let xdg = std::env::var("XDG_RUNTIME_DIR").ok();
    let cands = candidates(kind, None, xdg.as_deref());
    let mut saw_forbidden = false;
    for endpoint in &cands {
        match connect_at(endpoint, kind).await {
            Ok(engine) => return Ok((engine, endpoint.clone())),
            Err(EngineError::Forbidden(_)) => {
                saw_forbidden = true;
            }
            Err(_) => continue,
        }
    }
    if saw_forbidden {
        return Err(remediate(EngineError::Forbidden(String::new())));
    }
    Err(no_engine_error(kind, &cands))
}

/// Connects at one endpoint and wraps for the requested kind: an
/// explicit `podman` selection always wraps as Podman; `auto`
/// classifies by the daemon's version answer; `docker` never wraps.
async fn connect_at(
    endpoint: &Endpoint,
    kind: EngineKind,
) -> Result<std::sync::Arc<dyn super::Engine>, EngineError> {
    let client = super::docker::connect_client(endpoint)?;
    let docker_engine = super::docker::docker_from_client(client).await?;
    if kind == EngineKind::Docker {
        return Ok(std::sync::Arc::new(docker_engine));
    }
    if kind == EngineKind::Podman {
        return Ok(std::sync::Arc::new(super::podman::PodmanEngine::from_inner(
            docker_engine,
        )));
    }
    // auto: ask the daemon who it is.
    let info = docker_engine.ping().await?;
    if info.is_podman {
        Ok(std::sync::Arc::new(super::podman::PodmanEngine::from_inner(
            docker_engine,
        )))
    } else {
        Ok(std::sync::Arc::new(docker_engine))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn podman_candidates_rootless_then_rootful() {
        let got = candidates(EngineKind::Podman, None, Some("/run/user/1000"));
        assert_eq!(
            got,
            vec![
                Endpoint::Unix("/run/user/1000/podman/podman.sock".into()),
                Endpoint::Unix("/run/podman/podman.sock".into()),
            ]
        );
    }

    #[test]
    fn auto_candidates_docker_first_then_podman() {
        let got = candidates(EngineKind::Auto, None, Some("/run/user/1000"));
        assert_eq!(got[0], Endpoint::platform_default());
        assert_eq!(
            got[1],
            Endpoint::Unix("/run/user/1000/podman/podman.sock".into())
        );
        assert_eq!(got[2], Endpoint::Unix("/run/podman/podman.sock".into()));
    }

    #[test]
    fn docker_candidates_exclude_podman() {
        let got = candidates(EngineKind::Docker, None, Some("/run/user/1000"));
        assert_eq!(got, vec![Endpoint::platform_default()]);
    }

    #[test]
    fn explicit_host_wins_for_every_kind() {
        for kind in [EngineKind::Auto, EngineKind::Docker, EngineKind::Podman] {
            let got = candidates(kind, Some("unix:///tmp/eng.sock"), Some("/run/user/1000"));
            assert_eq!(got.len(), 1, "{kind:?}");
        }
    }

    #[test]
    fn missing_xdg_skips_rootless() {
        let got = candidates(EngineKind::Podman, None, None);
        assert_eq!(got, vec![rootful_podman_candidate()]);
        let got = candidates(EngineKind::Podman, None, Some("  "));
        assert_eq!(got, vec![rootful_podman_candidate()]);
    }

    #[test]
    fn no_engine_error_lists_candidates_and_manual_step() {
        let cands = candidates(EngineKind::Podman, None, Some("/run/user/1000"));
        let msg = match no_engine_error(EngineKind::Podman, &cands) {
            EngineError::Unavailable(m) => m,
            other => panic!("{other:?}"),
        };
        assert!(msg.contains("/run/user/1000/podman/podman.sock"), "{msg}");
        assert!(msg.contains("/run/podman/podman.sock"), "{msg}");
        assert!(msg.contains("podman system connection list"), "{msg}");
        assert!(!msg.contains("sudo"), "{msg}");
    }

    #[test]
    fn engine_kind_parse() {
        assert_eq!(EngineKind::parse("auto"), Some(EngineKind::Auto));
        assert_eq!(EngineKind::parse("Podman"), Some(EngineKind::Podman));
        assert_eq!(EngineKind::parse("DOCKER"), Some(EngineKind::Docker));
        assert_eq!(EngineKind::parse("containerd"), None);
    }

    #[test]
    fn permission_errors_get_remediation() {
        let mapped = remediate(EngineError::Forbidden("HTTP 403".into()));
        match mapped {
            EngineError::Forbidden(m) => assert!(m.contains("rootless"), "{m}"),
            other => panic!("{other:?}"),
        }
    }
}
