# DockPulse — Roadmap

Short-form view of the plan. Details, tasks, and acceptance criteria live in the
[phase documents](docs/phases/) and the
[implementation roadmap](docs/planning/IMPLEMENTATION-ROADMAP.md).

Effort is engineer-days for one experienced Rust engineer, including tests and docs.

---

## Timeline

| Milestone | Phases | Effort | Cumulative | Deliverable |
|-----------|--------|--------|-----------|-------------|
| M0 — Shell | 00 ✅ | 2 | 2 | Runnable binary, verified terminal lifecycle |
| M1 — Product shape | 01 | 4 | 6 | Adaptive dashboard; deterministic `demo` |
| M2 — Live host | 02 | 4 | 10 | Real CPU/mem/disk/net + history |
| M3 — Live containers | 03, 04 | 13 | 23 | Read-only Docker monitoring, sanitised logs, config |
| M4 — **MVP v0.1.0** | 05, 06 | 13 | 36 | Diagnostics + record/replay offline |
| M5 — Automation | 07 | 4 | 40 | `check`/`report`, CI exit codes |
| M6 — Breadth | 08 | 5 | 45 | Podman + guarded actions |
| M7 — **v1.0.0** | 09, 10 | 9 | 54 | Measured budgets, released artefacts |

Contingency: +30 % for review latency and platform surprises.

## Version plan

| Version | Contents | Gate |
|---------|----------|------|
| `0.1.0` (MVP) | Phases 01–06: dashboard, host metrics, Docker monitoring, logs, diagnostics, record/replay/report-reader, deterministic demo | Phases 01–06 exit criteria |
| `0.9.0` | Phases 07–08: `check`/`report`, Podman, guarded actions | Automation + action guard tests |
| `1.0.0` | Phase 09 measured budgets + Phase 10 release engineering | Five gates in CI on three OSes, artefact verification; production publish approval-gated after the release PR |

## Capability status board

| Capability | Status | Phase |
|-----------|--------|-------|
| CLI (`monitor`, `demo`, help/version, exit 2 for non-TTY) | **done** | 00 |
| Terminal lifecycle + panic-safe restoration | **done** | 00 |
| Adaptive layout, keymap, themes, sparklines | **done** | 01 |
| Deterministic demo (replay engine) | **done** | 01 |
| Host CPU/mem/swap/disk/net/uptime/load | **done** | 02 |
| Docker read-only monitoring (100+) | **done** (live-daemon run unverified) | 03 |
| Sanitised log streaming + search | **done** (live-daemon path unverified) | 04 |
| TOML + env configuration | **done** | 04 |
| 10 diagnostic rules with evidence | **done** | 05 |
| `record` / `replay` / offline guarantee | **done** | 06 |
| `check` / `report` (JSON, CSV, exit codes) | **done** | 07 |
| Podman (rootless/rootful) | **done** (live matrix unverified) | 08 |
| Guarded actions (`--allow-actions`) | **done** | 08 |
| Measured performance budgets | **done** in sandbox (2 h soak incomplete) | 09 |
| CI/CD, SBOM, checksummed artefacts | **done** in release candidate (publish approval-gated) | 10 |
| Windows 11 / macOS native verification | CI build+test; manual terminal checklist unverified | 10 |
| Multi-host, Kubernetes, web UI | **never** | — |

## Explicitly deferred (post-1.0)

Compressed recordings (`.jsonl.zst`) · incident diffing/merge · `--from/--to` export ·
pinned multi-container logs beyond 4 · mouse polish · `.deb`/`.rpm`/Homebrew/Scoop
manifests · musl static builds (unsupported in 1.0) · Prometheus export (rejected for 1.0: it adds a
server) · record-from-UI (PRD PQ-1) · `check --from` extension (PQ-3) is in scope for
Phase 07 if cheap.

## Non-goals (permanent)

Multi-host fleets · Kubernetes objects · browser UI · image/volume/network management ·
`exec` into containers · delete/prune/kill · automatic remediation by diagnostics ·
plugins/scripting · telemetry · accounts/auth · background daemon.

## Decision checkpoints

| Checkpoint | When | Question |
|-----------|------|----------|
| Ratatui/Crossterm version | Phase 01 Task 1 | upgrade to 0.30 or stay pinned |
| Demo default speed | Phase 01 Task 8 | 4× or real time |
| Log stream scope | Phase 04 | focused only, or focused + ≤ 4 pinned |
| Recording cadence | Phase 06 Task 8 | default `stats_every` after overhead measurement |
| Runtime flavour | Phase 09 | `current_thread` or `multi_thread(2)` |
| Release profile | Phase 09 | `opt-level` / LTO / codegen-units combination |
| Platform claims | Phase 10 | which rows become `verified` |

## How progress is reported

`PROGRESS.md` is the single source of truth for what was actually built and verified.
A capability is only "done" here when its phase document's exit criteria are met, the
five gates pass, and `PROGRESS.md` records the evidence — including anything still
unverified.
