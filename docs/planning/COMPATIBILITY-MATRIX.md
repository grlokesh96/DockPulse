# DockPulse — Platform Compatibility Matrix

Status vocabulary, used strictly:

- **verified** — built and exercised on that platform in this repository.
- **planned** — designed for it; not yet built or not yet exercised.
- **unverified** — expected to work but nobody has run it.
- **unsupported** — will not work; documented with the reason.

Today (v1.0.0 release candidate): **Linux x86_64 is the only platform with
local interactive verification** (Phases 00–09; PTY verification ran in an
Alpine/musl container on x86_64) `[verified: PROGRESS.md]`. Windows and
macOS are build-and-test verified in CI once the release PR's CI run is
green; their manual interactive-terminal checklist remains unverified.
No Windows/macOS performance claim exists.

---

## 1. Operating systems

| OS | Tier | Status | Notes |
|----|------|--------|-------|
| Ubuntu 22.04/24.04, Debian 12 | 1 | planned (build verified on Linux for Phase 00 `[verified]`) | primary CI target |
| Fedora 40+, RHEL/Rocky 9 | 1 | planned | cgroup v2 default; good stats coverage |
| Arch | 2 | planned | rolling; MSRV may force pinning |
| Windows 11 (x64) | 1 | planned, **unverified** | named pipes, VT console, WMI metrics |
| Windows Server 2022 | 2 | unverified | same code path as 11 |
| macOS 13+ (arm64, x64) | 1 | planned, **unverified** | Docker Desktop / Podman machine |
| WSL2 (Ubuntu guest) | 2 | planned | two engine options: Docker Desktop integration or in-distro daemon |
| Alpine (musl) | 3 | **unsupported for MVP** | static musl build deferred (ADR-0013) |
| FreeBSD/OpenBSD | 3 | unsupported | `sysinfo`/Bollard not targeted |
| 32-bit x86, armv7 | 3 | unsupported | no test capacity |

## 2. Engines

| Engine / connection | Status | Path | Notes |
|--------------------|--------|------|-------|
| Docker Engine, root (Linux) | planned | `unix:///var/run/docker.sock` | default |
| Docker Engine, rootless (Linux) | planned | `$XDG_RUNTIME_DIR/docker.sock` via `DOCKER_HOST` | same API |
| Docker Desktop (macOS) | planned | `~/.docker/run/docker.sock` / `unix:///var/run/docker.sock` | path varies by version; `DOCKER_HOST` first |
| Docker Desktop (Windows, WSL2 backend) | planned | `npipe:////./pipe/docker_engine` | `pipe` feature required in Bollard |
| Docker Engine on WSL2 (in-distro) | planned | unix socket inside WSL | run DockPulse inside WSL for best fidelity |
| Colima / Rancher Desktop / OrbStack (macOS) | unverified | Docker-compatible socket | expected to work |
| Podman, rootful (Linux) | unverified (implemented Phase 08) | `unix:///run/podman/podman.sock` | compat API over shared Bollard transport; fixture-mapped + unit-tested, no live daemon exercised yet |
| Podman, rootless (Linux) | unverified (implemented Phase 08) | `unix://$XDG_RUNTIME_DIR/podman/podman.sock` | first Podman probe candidate in `auto`; block-I/O reported absent (renders `-`) |
| Podman machine (macOS/Windows) | unverified | `podman system connection` socket | manual step documented (`--host` with the printed socket); needs manual verification |
| Docker over TCP (`tcp://`) | planned | explicit `--host` only | warning: unencrypted; trust boundary widened |
| Docker over TLS / SSH | **unsupported** | — | no TLS/SSH features compiled in (ADR-0006) |
| containerd/CRI, Kubernetes | unsupported | — | out of scope |
| Kubernetes | out of scope | — | explicit product non-goal |

## 3. Shell and environment

| Environment | Status | Notes |
|-------------|--------|-------|
| bash / zsh / fish | planned | no shell integration required |
| PowerShell 7, Windows Terminal | planned | VT sequences assumed; legacy `conhost` untested |
| tmux / screen | planned | `tmux` needs `set -g default-terminal "screen-256color"` for colour; alternate screen restored by tmux on quit |
| SSH sessions | planned | key latency dominates; mouse optional |
| `TERM=dumb` | planned | refuses interactive mode with a clear message, exit 2 |
| No UTF-8 locale | planned | `--ascii` fallback (borders/glyphs) |
| `NO_COLOR=1` | planned | forces `no-color` theme |
| CI / no TTY | verified (guard) | TUI commands exit 2 with guidance `[verified: tests/cli.rs]` |

## 4. Metric availability

`—` in the UI means "unsupported here", never zero.

| Metric | Linux | Windows 11 | macOS | Notes |
|--------|-------|-----------|-------|-------|
| Total CPU % | verified | planned | planned | `sysinfo`; first sample `—` until second refresh |
| Per-core CPU | verified | planned | planned | display cap 256 cores (aggregate entry beyond) |
| Memory used/total | verified | planned | planned | Windows "available" semantics need care |
| Swap | verified | planned (page file) | planned | page file ≠ swap semantics; label it |
| Disk usage per mount | verified* | planned | planned | *mount selection/caps via mocked sources; in the Alpine container used for PTY verification the root is `overlay` (filtered) and other mounts are bind-mounted files, so the panel honestly showed `—` |
| Disk I/O rates | verified* | unverified | unverified | `sysinfo` support varies by OS; *totals read on Linux container (0), rates pinned by mocked-source tests |
| Network rates | verified | planned | planned | aggregate + per interface; cumulative + packet counters carried |
| Load average | verified | **unsupported** (`—`) | planned | not a Windows concept |
| Uptime / boot time | verified (uptime) | planned | planned | boot time not displayed |
| CPU temperature | **unsupported** | unsupported | unsupported | needs platform-specific privileges; out of scope |
| GPU utilisation | unsupported | unsupported | unsupported | sysinfo `gpu` feature deliberately disabled (size) |

## 5. Container metric availability

| Metric | Docker | Podman (compat) | Notes |
|--------|--------|-----------------|-------|
| CPU % | planned | planned | cgroup delta formula |
| Memory used / limit | planned | planned | cache subtraction differs by cgroup version |
| Unlimited memory | planned (`∞`) | planned | `limit = 0` or ≥ host memory |
| Net rx/tx | planned | planned | cumulative → rate |
| Block I/O | planned | planned (may be `—` for rootless cgroup v2) | honest gaps |
| Restart count | planned | planned | Podman differs for `--restart` policy |
| Health status | planned | planned | Podman healthchecks supported |
| OOM flag (`oom_killed`) | planned | planned (may be absent → `possible`) | never assume from 137 |
| Port mappings | planned | planned | |
| Compose project | planned | planned (podman-compose labels may differ) | label parsing |

## 6. Manual verification checklist

Run on each Tier-1 platform before a release is called stable. Results go into
`PROGRESS.md`, not into this document.

- [ ] `--help`, `--version` with output redirected (no TTY) — exit 0
- [ ] `monitor` in a real terminal: alternate screen entered, cursor hidden
- [ ] `q`, `Esc`, `Ctrl+C`, and an externally delivered SIGINT/interrupt → clean exit 0
- [ ] Terminal state restored: cursor visible, alt screen left, echo restored
- [ ] Resize 80×24 → 160×50 → 40×12 → back: no panic, layout adapts, `TooSmall` shown
- [ ] `demo` plays the 6-phase scenario; `demo --record demo.jsonl` then `replay demo.jsonl` reproduces it
- [ ] With a reachable engine: containers listed, stats update every ~1 s, logs stream
- [ ] With the engine stopped: host-only mode, actionable notice, no crash, retries with backoff
- [ ] With a permission-denied socket: remediation text, no privilege escalation
- [ ] `record --duration 30s -o x.jsonl` then `replay x.jsonl` offline (engine stopped) works
- [ ] `report x.jsonl --format json` is valid JSON on stdout with no escape codes
- [ ] `check --fail-on unhealthy` exit codes 0/1/2 observed in all three situations
- [ ] `--ascii` and `NO_COLOR=1` render legibly
- [ ] 100 containers: header shows the achieved sample interval; UI stays responsive
- [ ] 2 h soak: RSS stable (record the numbers)
- [ ] Kill -9 during recording: file is readable and reports `truncated`

## 7. Packaging per platform (Phase 10)

| Platform | Artefact | Status |
|----------|----------|--------|
| Linux x64/arm64 | `.tar.gz` + `SHA256SUMS` + SBOM | candidate-built by `release.yml` |
| Windows x64 | `.zip` (no installer) + `SHA256SUMS` + SBOM | candidate-built by `release.yml` |
| macOS arm64/x64 | `.tar.gz` (no `.pkg`, no notarisation) + `SHA256SUMS` + SBOM | candidate-built by `release.yml` |
| Any | `cargo install --locked --path .` | supported (needs Rust 1.95+) |
| Homebrew tap / Scoop / AUR | manifests | stretch |
| Container image (`docker run --rm -it -v /var/run/docker.sock:/var/run/docker.sock:ro`) | documented convenience, not primary | stretch; read-only mount emphasised |

## 8. Known platform gaps to document in the README at release

1. Windows: first-run performance and console behaviour unverified until the
   checklist above is executed on real hardware.
2. macOS: `sysinfo` disk I/O availability varies; some values may render `—`.
3. Load average is Windows-unsupported by design.
4. Rootless Podman may omit block I/O; the UI shows `—`, never `0`.
5. Musl/static Linux builds are not provided for MVP.
