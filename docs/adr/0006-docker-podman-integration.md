# ADR-0006: Docker and Podman integration through one adapter trait

Requested identifier: ADR-005 · Status: **provisional** (Phases 03 and 08)

## Context

Docker Engine exposes an HTTP API over a unix socket (Linux/macOS) or a named
pipe (Windows). Podman exposes a Docker-compatible API *and* a libpod API; its
socket lives at `$XDG_RUNTIME_DIR/podman/podman.sock` (rootless) or
`/run/podman/podman.sock` (rootful). Bollard is a Docker API client in Rust whose
default features are `http` + `pipe` `[verified: upstream Cargo.toml]`, and whose
`ssl`, `ssh`, `websocket`, and `buildkit*` features we do not want.

## Problem

How do we support both engines without duplicating collection, log, and stats
logic — and without shipping a Docker SDK's worth of unused surface?

## Decision

1. Define one object-safe trait `Engine` in `engine/mod.rs` with the *smallest*
   surface DockPulse needs: `ping`, `version`, `list_containers`, `inspect`,
   `stats_once`, `logs`, `events`, and (feature-gated) `start`/`stop`/`restart`.
   All types crossing it are DockPulse domain types — **Bollard types never
   escape** `engine/docker.rs`.
2. Implement `DockerEngine` with `bollard` (`default-features = false, features =
   ["http", "pipe"]`), over unix socket or named pipe.
3. Docker first (Phase 03). Podman (Phase 08) reuses the same transport via a
   different endpoint and isolates libpod/compat differences inside
   `engine/podman.rs`; no new crate.
4. A `MockEngine` implements the same trait for tests and for the 500-container
   benchmarks.

## Alternatives

| Alternative | Why not |
|-------------|---------|
| Shell out to `docker`/`podman` CLI and parse text/JSON | Spawns processes per poll (huge CPU/startup cost), parsing is brittle, log streaming needs `-f` subprocess management, and Windows quoting is a hazard. |
| `docker-api`/`shiplift` crates | Either unmaintained or not windows-pipe/async-native; Bollard is the most complete async client. |
| Talk HTTP ourselves over hyper | Re-implements request building, version negotiation, error mapping, and log demultiplexing — the parts most likely to be subtly wrong. |
| Separate binaries/adapters per engine | Duplicates collection logic; the trait already isolates the difference. |
| Generated client (OpenAPI) | Enormous surface and binary cost for ~8 endpoints. |

## Advantages

- One collection/scheduling/log path for both engines → one test suite.
- Feature discipline: no TLS/SSH/buildkit code compiled in.
- Domain types keep Docker API quirks (unit fields, `Prestart`/`Precpu` stats,
  multiplexed log headers) in exactly one module.

## Disadvantages

- Podman's compat API is not 100 % Docker-identical (memory/cgroup fields,
  restart semantics, health checks); each difference needs a documented mapping
  and a fixture test.
- The trait must stay small or it becomes an abstraction tax; additions require a
  second consumer.

## Consequences

- `engine/` is the only module allowed to open a socket (invariant #5 in
  [Module Design](../architecture/MODULE-DESIGN.md)).
- Engine errors are mapped to `EngineError` variants so the UI can render
  actionable remediation without knowing which engine is in use.
- Podman-first environments get the same read-only guarantees.

## Validation

- Phase 03: recorded-JSON fixture tests for `list`, `inspect`, `stats`,
  multiplexed logs; one `#[ignore]`d live-daemon test; `MockEngine` parity tests.
- Phase 08: manual matrix (rootful Podman, rootless Podman, Podman machine on
  macOS/Windows) recorded in
  [Compatibility Matrix](../planning/COMPATIBILITY-MATRIX.md).
