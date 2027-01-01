//! Engine endpoint resolution: `DOCKER_HOST`-style strings in, a typed
//! endpoint out. Pure parsing (no I/O); the Docker adapter consumes the
//! result. Anything that would need credentials, SSH, or TLS is rejected
//! with an operator-facing [`EngineError::Incompatible`] instead of being
//! silently mishandled.

use super::EngineError;

/// Where the engine lives. `Http` holds a full `http://host:port` base with
/// no trailing slash; `NamedPipe` keeps Bollard's `npipe://...` spelling.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Endpoint {
    Unix(String),
    NamedPipe(String),
    Http(String),
}

impl Endpoint {
    /// Parses one `DOCKER_HOST`-style value. Supported schemes: `unix://`,
    /// `npipe://`, `tcp://`, `http://`. `https://` and `ssh://` are rejected
    /// explicitly (this build has no TLS/SSH transport). A bare absolute
    /// path is treated as a Unix socket; a bare `host:port` as TCP.
    pub fn parse(raw: &str) -> Result<Self, EngineError> {
        let raw = raw.trim();
        if raw.is_empty() {
            return Err(incompatible("empty endpoint"));
        }
        if let Some(rest) = raw.strip_prefix("unix://") {
            let path = rest.trim();
            if path.is_empty() {
                return Err(incompatible("unix endpoint has no path"));
            }
            return Ok(Self::Unix(path.to_owned()));
        }
        if let Some(rest) = raw.strip_prefix("npipe://") {
            if rest.trim().is_empty() {
                return Err(incompatible("named-pipe endpoint has no path"));
            }
            return Ok(Self::NamedPipe(raw.to_owned()));
        }
        if let Some(rest) = raw.strip_prefix("tcp://") {
            return Self::http_from(rest);
        }
        if let Some(rest) = raw.strip_prefix("http://") {
            return Self::http_from(rest);
        }
        if raw.starts_with("https://") {
            return Err(incompatible(
                "https endpoints are not supported by this build; use a local socket or plain http://",
            ));
        }
        if raw.starts_with("ssh://") {
            return Err(incompatible(
                "ssh endpoints are not supported; use a local socket or tcp://",
            ));
        }
        if raw.starts_with('/') {
            return Ok(Self::Unix(raw.to_owned()));
        }
        if raw.contains(':') && !raw.contains(char::is_whitespace) {
            return Self::http_from(raw);
        }
        Err(incompatible("unrecognised endpoint format"))
    }

    fn http_from(authority_and_path: &str) -> Result<Self, EngineError> {
        let authority = authority_and_path
            .trim_end_matches('/')
            .split('/')
            .next()
            .unwrap_or_default()
            .trim();
        if authority.is_empty() {
            return Err(incompatible("http endpoint has no host"));
        }
        Ok(Self::Http(format!("http://{authority}")))
    }

    /// Human-facing description for status surfaces. Never contains
    /// credentials: any `user:pass@` userinfo is stripped.
    pub fn describe(&self) -> String {
        match self {
            Self::Unix(path) => format!("unix://{path}"),
            Self::NamedPipe(addr) => addr.clone(),
            Self::Http(base) => redact_authority(base),
        }
    }

    /// The platform's default local endpoint.
    pub fn platform_default() -> Self {
        #[cfg(windows)]
        {
            Self::NamedPipe("npipe:////./pipe/docker_engine".to_owned())
        }
        #[cfg(not(windows))]
        {
            Self::Unix("/var/run/docker.sock".to_owned())
        }
    }
}

/// Resolves the endpoint to use: an explicit value wins, then
/// `DOCKER_HOST`, then the platform default. Whitespace-only values count
/// as unset. (Reading the environment happens here and nowhere else.)
pub fn resolve(explicit: Option<&str>) -> Result<Endpoint, EngineError> {
    if let Some(value) = explicit.map(str::trim).filter(|v| !v.is_empty()) {
        return Endpoint::parse(value);
    }
    if let Ok(value) = std::env::var("DOCKER_HOST") {
        let value = value.trim();
        if !value.is_empty() {
            return Endpoint::parse(value);
        }
    }
    Ok(Endpoint::platform_default())
}

fn incompatible(message: &str) -> EngineError {
    EngineError::Incompatible(message.to_owned())
}

/// `http://user:pass@127.0.0.1:2375` -> `http://127.0.0.1:2375`.
fn redact_authority(base: &str) -> String {
    let Some(scheme_end) = base.find("://") else {
        return base.to_owned();
    };
    let (scheme, rest) = base.split_at(scheme_end + 3);
    let Some(at) = rest.find('@') else {
        return base.to_owned();
    };
    // Only redact when the `@` is inside the authority (before any `/`).
    let slash = rest.find('/').unwrap_or(usize::MAX);
    if at > slash {
        return base.to_owned();
    }
    format!("{scheme}{}", &rest[at + 1..])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_unix_socket() {
        assert_eq!(
            Endpoint::parse("unix:///var/run/docker.sock").unwrap(),
            Endpoint::Unix("/var/run/docker.sock".into())
        );
        assert_eq!(
            Endpoint::parse("unix://run/user/1000/docker.sock").unwrap(),
            Endpoint::Unix("run/user/1000/docker.sock".into())
        );
    }

    #[test]
    fn parses_tcp_as_http() {
        assert_eq!(
            Endpoint::parse("tcp://127.0.0.1:2375").unwrap(),
            Endpoint::Http("http://127.0.0.1:2375".into())
        );
        assert_eq!(
            Endpoint::parse("http://localhost:2375/").unwrap(),
            Endpoint::Http("http://localhost:2375".into())
        );
        assert_eq!(
            Endpoint::parse("192.168.1.50:2375").unwrap(),
            Endpoint::Http("http://192.168.1.50:2375".into())
        );
    }

    #[test]
    fn parses_named_pipe_and_bare_path() {
        assert_eq!(
            Endpoint::parse("npipe:////./pipe/docker_engine").unwrap(),
            Endpoint::NamedPipe("npipe:////./pipe/docker_engine".into())
        );
        assert_eq!(
            Endpoint::parse("/run/user/1000/podman/podman.sock").unwrap(),
            Endpoint::Unix("/run/user/1000/podman/podman.sock".into())
        );
    }

    #[test]
    fn rejects_tls_ssh_and_empty() {
        for raw in [
            "https://127.0.0.1:2376",
            "ssh://user@host",
            "",
            "  ",
            "npipe://",
        ] {
            let err = Endpoint::parse(raw).expect_err("must reject");
            assert!(
                matches!(err, EngineError::Incompatible(_)),
                "{raw:?} -> {err:?}"
            );
        }
    }

    #[test]
    fn describe_redacts_credentials() {
        let ep = Endpoint::Http("http://user:s3cret@127.0.0.1:2375".into());
        let shown = ep.describe();
        assert_eq!(shown, "http://127.0.0.1:2375");
        assert!(!shown.contains("s3cret"));
    }

    #[test]
    fn resolve_prefers_explicit_then_default() {
        assert_eq!(
            resolve(Some("unix:///tmp/x.sock")).unwrap(),
            Endpoint::Unix("/tmp/x.sock".into())
        );
        // Whitespace-only explicit behaves as unset.
        let d = resolve(Some("   ")).unwrap();
        let env_set = std::env::var_os("DOCKER_HOST").is_some_and(|v| !v.is_empty());
        if env_set {
            // Nothing to compare against safely; just require success.
        } else {
            assert_eq!(d, Endpoint::platform_default());
        }
    }
}
