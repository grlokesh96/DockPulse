# Changelog

All notable changes to DockPulse are documented here.
Format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [1.0.0] — Unreleased (release candidate)

First stable release. This entry describes the release candidate prepared
in Phase 10; the production GitHub Release is published only after the
release pull request is reviewed and approved (see
`docs/planning/RELEASE-CHECKLIST.md`).

### Added

- Interactive terminal dashboard: adaptive layout, container table with
  sorting/filtering/Compose grouping, host CPU/memory/swap/disk/network
  sparklines, themes (dark/light/no-color) and `--ascii`.
- Deterministic offline `demo` mode on the same reducer/renderer path as
  live monitoring.
- Read-only Docker monitoring over the Engine API (unix socket, Windows
  named pipe, or explicit TCP): inventory, stats derivation with
  cgroup v1/v2 memory accounting, lifecycle events, health/backoff state
  machine.
- Podman support (rootless/rootful) through the same engine trait and
  documented socket discovery (`--engine auto|docker|podman`).
- Secure bounded container logs: terminal-escape sanitization at
  ingestion and render, 500-line/512 KiB caps, stdout/stderr glyphs,
  search (`n`/`N`), freeze/pause/scroll/wrap.
- Layered configuration: flags > `DOCKPULSE_*` env > `./dockpulse.toml` >
  user config > defaults; unknown keys are startup errors (exit 2).
- Evidence-based diagnostics D001–D010 (CPU saturation, memory pressure,
  suspected leaks, OOM evidence, restart storms, unhealthy containers,
  unexpected exits, disk pressure, opt-in underutilisation) with
  observed-vs-suspected labelling and bounded evidence. Exit 137 alone
  is never reported as a confirmed OOM kill.
- Incident recording (`dockpulse.record/1` JSON Lines, owner-only `0600`
  on Unix) and fully offline replay on a manual clock; truncation/gap
  detection, seek identical to linear playback.
- Headless automation: `check` (policy evaluation, exit codes 0/1/2) and
  `report` (text/JSON `dockpulse.report/1`/CSV with spreadsheet
  formula-injection guard), from a live window or a recording.
- Guarded lifecycle actions, off by default: `--allow-actions` enables
  exactly start/stop/restart behind a Cancel-default confirmation with
  identity/state revalidation and a single attempt. No
  delete/prune/kill/exec/cp/build/pull exists.
- Release engineering (Phase 10): CI gates on Linux/Windows/macOS plus
  MSRV, `cargo audit` + `cargo deny` policy, CycloneDX SBOM, SHA-256
  checksums, per-target release archives, approval-gated publish
  workflow.

### Supported platforms (documented targets)

Linux `x86_64-unknown-linux-gnu` and `aarch64-unknown-linux-gnu`,
Windows `x86_64-pc-windows-msvc`,
macOS `aarch64-apple-darwin` and `x86_64-apple-darwin`.
See `docs/planning/COMPATIBILITY-MATRIX.md` for what was actually
exercised per platform; musl/static builds, 32-bit, and BSDs are
unsupported.

### Security

- Read-only by default; guarded actions require a per-invocation flag,
  confirmation, and revalidation, and are impossible in demo/replay/
  `check`/`report`.
- Recordings exclude environment, commands, log text (unless opted in),
  hostnames, and image digests by default.
- Dependencies are locked (`--locked` everywhere); `cargo audit` and
  `cargo deny` (advisories/bans/licences/sources) gate CI.

### Compatibility notes

- Effective MSRV is Rust 1.95 (the pinned `sysinfo 0.40.5` declares
  `rust-version = 1.95`), superseding the originally planned 1.85.
- Recording schema `dockpulse.record/1` is frozen and additive-only.

### Known limitations

- Live-daemon Docker/Podman behaviour (including the manual Podman
  rootless/rootful matrix) was not exercised against a real daemon in
  the release sandbox; it is covered by fixture/MockEngine tests and an
  opt-in ignored live test. Podman rootless block-I/O may be absent and
  renders `-`.
- Windows/macOS interactive-terminal behaviour is gated by CI
  build/test runs; the manual terminal checklist per platform remains
  unverified until executed on real hardware.
- The 2-hour soak from Phase 09 was not completed in the release
  sandbox (see `docs/planning/PERFORMANCE-RESULTS.md` §6).
- Release archives are not code-signed by a long-lived certificate;
  integrity is via SHA-256 checksums, and the publish workflow attempts
  optional keyless cosign signing of `SHA256SUMS`.
- No installer, package-manager manifest, or auto-update mechanism.
