//! Bollard adapter: the one module that knows Bollard exists. It connects,
//! negotiates the API version once, translates each read-only request into
//! domain calls, and maps every transport/daemon failure onto
//! [`EngineError`] without leaking socket paths, credentials, or response
//! payloads (status codes only).

use std::{io::ErrorKind, sync::Arc, time::Duration};

use bollard::{
    container::LogOutput,
    errors::Error as BollardError,
    query_parameters::{EventsOptions, ListContainersOptions, LogsOptions, StatsOptions},
    ClientVersion, Docker,
};
use futures_util::StreamExt;

use crate::app::state::ContainerId;

use super::{
    dto, endpoint::Endpoint, ContainerInfo, ContainerStatsRaw, Engine, EngineError,
    EngineFuture, EngineInfo, LifecycleEvent, LogFeedChunk, LogStream, LogStreamKind,
};

/// Seconds handed to Bollard for both connect and per-request timeouts. The
/// collector additionally abandons calls at its own sweep deadline.
const REQUEST_TIMEOUT_SECS: u64 = 5;

/// Oldest API we pin at connect time; `negotiate_version` then upgrades the
/// client to the daemon's own version. Pinning at the daemon-safe floor
/// avoids the "client version too new" rejection a default-pinned client
/// gets from older daemons.
const MIN_CLIENT_VERSION: ClientVersion = ClientVersion {
    major_version: 1,
    minor_version: 24,
};

/// Maximum events collected in one poll window (collector keeps the tail).
const MAX_EVENTS_PER_POLL: usize = 512;

pub struct DockerEngine {
    docker: Docker,
}

/// Builds the underlying client without a connection check (Podman's
/// compat API needs the same negotiate-but-no-ping connect variant).
pub(crate) fn connect_client(endpoint: &Endpoint) -> Result<Docker, EngineError> {
    connect_raw(endpoint)
}

/// Negotiates the API version and wraps the client in a `DockerEngine`.
pub(crate) async fn docker_from_client(docker: Docker) -> Result<DockerEngine, EngineError> {
    let docker = docker.negotiate_version().await.map_err(map_error)?;
    Ok(DockerEngine { docker })
}

/// Connects to `endpoint`, negotiates the API version, and returns the
/// engine. Connection failures are returned, not retried — retry cadence is
/// the collector/health machine's job.
pub async fn connect(endpoint: &Endpoint) -> Result<Arc<dyn Engine>, EngineError> {
    let docker = connect_raw(endpoint)?;
    let docker = docker.negotiate_version().await.map_err(map_error)?;
    Ok(Arc::new(DockerEngine { docker }))
}

fn connect_raw(endpoint: &Endpoint) -> Result<Docker, EngineError> {
    match endpoint {
        Endpoint::Unix(path) => {
            #[cfg(unix)]
            {
                Docker::connect_with_unix(path, REQUEST_TIMEOUT_SECS, &MIN_CLIENT_VERSION)
                    .map_err(map_error)
            }
            #[cfg(not(unix))]
            {
                let _ = path;
                Err(EngineError::Incompatible(
                    "unix sockets are not available on this platform".into(),
                ))
            }
        }
        Endpoint::NamedPipe(addr) => {
            #[cfg(windows)]
            {
                Docker::connect_with_named_pipe(
                    addr,
                    REQUEST_TIMEOUT_SECS,
                    &MIN_CLIENT_VERSION,
                )
                .map_err(map_error)
            }
            #[cfg(not(windows))]
            {
                let _ = addr;
                Err(EngineError::Incompatible(
                    "named pipes are only available on Windows".into(),
                ))
            }
        }
        Endpoint::Http(base) => {
            Docker::connect_with_http(base, REQUEST_TIMEOUT_SECS, &MIN_CLIENT_VERSION)
                .map_err(map_error)
        }
    }
}

impl DockerEngine {
    /// One-shot stats for one container, as a JSON value. Shared with
    /// the Podman adapter, whose compat `stats` payload is passed
    /// through the same `dto::stats_from_response` mapping — CPU/memory
    /// math is therefore byte-for-byte identical across engines.
    ///
    /// The caller owns the timeout; this helper does exactly one
    /// request and never retries.
    pub(crate) async fn stats_json(
        docker: &Docker,
        id: &str,
    ) -> Result<serde_json::Value, EngineError> {
        let options = StatsOptions {
            stream: false,
            one_shot: true,
        };
        let mut stream = docker.stats(id, Some(options));
        match stream.next().await {
            Some(Ok(response)) => serde_json::to_value(&response).map_err(|_| {
                EngineError::InvalidResponse("stats response could not be read".into())
            }),
            Some(Err(error)) => Err(map_error(error)),
            None => Err(EngineError::InvalidResponse(
                "stats stream ended without data".into(),
            )),
        }
    }

}

impl Engine for DockerEngine {
    fn ping(&self) -> EngineFuture<'_, EngineInfo> {
        Box::pin(async move {
            self.docker.ping().await.map_err(map_error)?;
            let version = self.docker.version().await.map_err(map_error)?;
            let value = serde_json::to_value(&version).map_err(|_| {
                EngineError::InvalidResponse("version response could not be read".into())
            })?;
            Ok(dto::version_from_response(&value))
        })
    }

    fn list_containers(&self) -> EngineFuture<'_, Vec<ContainerInfo>> {
        Box::pin(async move {
            let options = ListContainersOptions {
                all: true,
                ..ListContainersOptions::default()
            };
            let summaries = self
                .docker
                .list_containers(Some(options))
                .await
                .map_err(map_error)?;
            let mut out = Vec::with_capacity(summaries.len());
            for summary in &summaries {
                // Unserializable/malformed entries are skipped individually;
                // one bad container must not blank the whole inventory.
                if let Ok(value) = serde_json::to_value(summary) {
                    if let Some(info) = dto::container_from_list(&value) {
                        out.push(info);
                    }
                }
            }
            Ok(out)
        })
    }

    fn inspect_container<'a>(
        &'a self,
        id: &'a ContainerId,
    ) -> EngineFuture<'a, ContainerInfo> {
        Box::pin(async move {
            let inspected = self
                .docker
                .inspect_container(&id.0, None)
                .await
                .map_err(map_error)?;
            let value = serde_json::to_value(&inspected).map_err(|_| {
                EngineError::InvalidResponse("inspect response could not be read".into())
            })?;
            dto::container_from_inspect(&value).ok_or_else(|| {
                EngineError::InvalidResponse("inspect response missing container id".into())
            })
        })
    }

    fn stats_once<'a>(
        &'a self,
        id: &'a ContainerId,
    ) -> EngineFuture<'a, ContainerStatsRaw> {
        Box::pin(async move {
            let value = Self::stats_json(&self.docker, &id.0).await?;
            Ok(dto::stats_from_response(&value, id))
        })
    }

    fn events_since(
        &self,
        since_unix_ms: Option<crate::clock::UnixMs>,
        until_unix_ms: crate::clock::UnixMs,
    ) -> EngineFuture<'_, Vec<LifecycleEvent>> {
        Box::pin(async move {
            let mut filters = std::collections::HashMap::new();
            filters.insert("type".to_owned(), vec!["container".to_owned()]);
            let options = EventsOptions {
                since: since_unix_ms.map(|ms| (ms / 1_000).to_string()),
                until: Some((until_unix_ms / 1_000).to_string()),
                filters: Some(filters),
            };
            let mut stream = self.docker.events(Some(options));
            let mut out = Vec::new();
            while let Some(item) = stream.next().await {
                match item {
                    Ok(message) => {
                        if let Ok(value) = serde_json::to_value(&message) {
                            if let Some(event) = dto::event_from_message(&value) {
                                out.push(event);
                                if out.len() >= MAX_EVENTS_PER_POLL {
                                    break;
                                }
                            }
                        }
                    }
                    Err(error) => return Err(map_error(error)),
                }
            }
            Ok(out)
        })
    }

    fn logs_stream<'a>(&'a self, id: &'a ContainerId, tail: usize) -> LogStream<'a> {
        let options = LogsOptions {
            follow: true,
            stdout: true,
            stderr: true,
            timestamps: true,
            tail: tail.to_string(),
            ..LogsOptions::default()
        };
        let stream = self.docker.logs(&id.0, Some(options));
        Box::pin(stream.filter_map(|item| async move {
            match item {
                Ok(LogOutput::StdOut { message }) => Some(Ok(LogFeedChunk {
                    kind: LogStreamKind::Stdout,
                    bytes: message.to_vec(),
                })),
                Ok(LogOutput::StdErr { message }) => Some(Ok(LogFeedChunk {
                    kind: LogStreamKind::Stderr,
                    bytes: message.to_vec(),
                })),
                // TTY containers arrive undemultiplexed; treat as stdout.
                Ok(LogOutput::Console { message }) => Some(Ok(LogFeedChunk {
                    kind: LogStreamKind::Stdout,
                    bytes: message.to_vec(),
                })),
                Ok(LogOutput::StdIn { .. }) => None,
                Err(error) => Some(Err(map_error(error))),
            }
        }))
    }

    // Lifecycle actions. Reachable ONLY through the guarded action flow
    // (`crate::actions`): an `--allow-actions` flag, a planned
    // `ActionRequest`, and an in-date confirmation are all required
    // before the guard issues exactly one of these calls, with no
    // retries. The 10s deadline is the guard's (`ACTION_TIMEOUT`).
    fn start_container<'a>(&'a self, id: &'a ContainerId) -> EngineFuture<'a, ()> {
        Box::pin(async move {
            self.docker
                .start_container(&id.0, None::<bollard::query_parameters::StartContainerOptions>)
                .await
                .map_err(map_error)?;
            Ok(())
        })
    }

    fn stop_container<'a>(&'a self, id: &'a ContainerId) -> EngineFuture<'a, ()> {
        Box::pin(async move {
            self.docker
                .stop_container(&id.0, None::<bollard::query_parameters::StopContainerOptions>)
                .await
                .map_err(map_error)?;
            Ok(())
        })
    }

    fn restart_container<'a>(&'a self, id: &'a ContainerId) -> EngineFuture<'a, ()> {
        Box::pin(async move {
            self.docker
                .restart_container(&id.0, None::<bollard::query_parameters::RestartContainerOptions>)
                .await
                .map_err(map_error)?;
            Ok(())
        })
    }
}

/// Maps a Bollard failure to a domain error with an operator-safe message.
/// Daemon message text is deliberately discarded (it can embed paths and
/// payloads); only the HTTP status survives.
fn map_error(error: BollardError) -> EngineError {
    use BollardError as E;
    match error {
        E::SocketNotFoundError(_) => EngineError::Unavailable("socket not found".into()),
        E::IOError { err: io } => match io.kind() {
            ErrorKind::PermissionDenied => {
                EngineError::Forbidden("permission denied".into())
            }
            ErrorKind::TimedOut => EngineError::Timeout,
            ErrorKind::ConnectionRefused
            | ErrorKind::ConnectionReset
            | ErrorKind::ConnectionAborted
            | ErrorKind::BrokenPipe
            | ErrorKind::NotFound => {
                EngineError::Unavailable("connection failed".into())
            }
            _ => EngineError::Unavailable("io error".into()),
        },
        E::RequestTimeoutError => EngineError::Timeout,
        E::DockerResponseServerError { status_code, .. } => match status_code {
            401 | 403 => EngineError::Forbidden(format!("HTTP {status_code}")),
            404 => EngineError::NotFound("HTTP 404".into()),
            _ => EngineError::Api {
                status: status_code,
                message: reason_phrase(status_code).to_owned(),
            },
        },
        E::APIVersionParseError {} => EngineError::Incompatible(
            "could not determine the daemon API version".into(),
        ),
        E::UnsupportedURISchemeError { .. } => {
            EngineError::Incompatible("unsupported endpoint scheme".into())
        }
        E::JsonDataError { .. } | E::JsonSerdeError { .. } | E::StrParseError { .. } => {
            EngineError::InvalidResponse("malformed response".into())
        }
        E::DockerStreamError { .. }
        | E::HyperResponseError { .. }
        | E::HyperLegacyError { .. }
        | E::HttpClientError { .. } => {
            EngineError::Unavailable("transport interrupted".into())
        }
        _ => EngineError::Unavailable("engine request failed".into()),
    }
}

fn reason_phrase(status: u16) -> &'static str {
    match status {
        400 => "bad request",
        409 => "conflict",
        500 => "internal server error",
        502 => "bad gateway",
        503 => "service unavailable",
        504 => "gateway timeout",
        _ => "request failed",
    }
}

/// Per-request timeout the collector applies around trait calls (kept here
/// so adapter and collector cannot drift apart).
pub const REQUEST_TIMEOUT: Duration = Duration::from_secs(5);
