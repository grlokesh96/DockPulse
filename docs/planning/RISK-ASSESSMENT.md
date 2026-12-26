# DockPulse — Risk Assessment

Scoring: likelihood (L) and impact (I) are Low/Med/High; score = L×I. Owners are
roles, not names, so the document survives staffing changes. "Phase" is where the
risk must be retired.

## 1. Top five technical risks (the ones that decide whether this ships)

| # | Risk | L | I | Why it is top-five | Mitigation | Phase |
|---|------|---|---|--------------------|-----------|-------|
| R1 | **Container stats cost at 100+ containers** exceeds the CPU/latency budget | Med | High | One stats HTTP round trip per container per tick is the architectural weak point; Docker has no bulk stats endpoint. If it fails, the "100+ at 1 s" promise fails. | Bounded sweep (Semaphore 8) + sweep deadline + visible achieved cadence + `stats_every` for recording + fallback to persistent streams as a measured alternative; Phase 09 benchmark first, marketing claim second. | 03 / 09 |
| R2 | **Cross-platform terminal correctness** (Windows console, Ctrl+C, resize, restoration) unverified natively | Med | High | A TUI that leaves a broken terminal on Windows 11 is a release blocker, and Phase 00 only ran on Linux. | Static `TerminalOps` seam (already tested), Windows CI build + manual checklist, `--no-alt-screen` escape hatch, second-signal escalation, documented per-platform status. | 10 |
| R3 | **Version/dependency churn** — Ratatui 0.30 restructure, sysinfo breaking minors, Bollard API changes, MSRV 1.85 vs new crate MSRVs | High | Med | Each is routine individually; together they can stall a phase. Planning sandbox could not reach crates.io, so exact resolutions are unverified. | Pin exact versions + committed `Cargo.lock` + `--locked` CI; version spike as Task 1 of Phase 01; `sysinfo` isolated in `metrics/`; upgrade PRs are separate and snapshot-diffed. | 01 / 03 |
| R4 | **Recording size/overhead** makes incident files too big or slows the loop at scale | Med | Med | The flagship feature loses value if a 10-minute recording is 300 MB or if recording costs 10 % CPU. | `stats_every`, inventory-on-change, no logs by default, `--max-bytes`, bounded queue with counters, A/B benchmark (W11) before freezing defaults. | 06 / 09 |
| R5 | **Scope creep into a container-management tool** (images, volumes, exec, multi-host) | Med | High | Every such feature multiplies surface area, risk, and code size, and destroys the read-only security story. | Explicit "Never" list in PRD §8, ADR-0012, and a review rule: a PR adding a mutating API call must cite an approved requirement ID. | continuous |

## 2. Full register

### 2.1 Performance and resources

| ID | Risk | L | I | Mitigation | Phase |
|----|------|---|---|-----------|-------|
| P1 | Idle RSS exceeds 15 MiB because of allocator arenas / thread stacks | Low | Med | Measured soak; internal 12 MiB gate; no custom allocator unless proven; `--history-samples` knob. | 09 |
| P2 | Binary grows past 10 MiB after Bollard + sysinfo | Low | Med | Feature discipline, `cargo bloat` per phase release, `opt-level="s"` + thin LTO if needed. | 03 / 09 |
| P3 | `sysinfo` refresh spikes block the runtime thread on Windows (WMI) | Med | Med | Always in `spawn_blocking`; measure refresh p95; dedicated thread fallback. | 02 / 09 |
| P4 | Frame cost > 33 ms at 160×50 with 100 rows (text formatting) | Low | Med | Precompute row strings on state change, not per frame; bench `render_frame`. | 01 / 09 |
| P5 | Log flood drops lines the user needed | Med | Low | Dual caps + visible `dropped` counter + pause; documented behaviour. | 04 |
| P6 | Startup > 200 ms on Windows (DLL init + first refresh) | Med | Low | Re-budget to 250 ms on Windows; `--print-startup-timing`; lazy engine probe after first frame. | 09 |

### 2.2 Correctness

| ID | Risk | L | I | Mitigation | Phase |
|----|------|---|---|-----------|-------|
| C1 | CPU % math wrong for unusual cgroup setups (v1 `cpuacct`, `online_cpus` mismatch, cgroup v2 hybrid) | Med | High | Table tests with real payload fixtures, documented formula, parity check against `docker stats` in a manual test. | 03 |
| C2 | Memory % wrong (cache subtraction differs v1/v2; Docker CLI historically used `total_inactive_file`) | Med | Med | Explicit per-version rules + fixtures + "partial" flag when fields are missing. | 03 |
| C3 | Counter-reset handling produces absurd spikes after restarts | Med | Med | `reset` detection, epoch invalidation, rate suppression on long Δt, tests. | 03 |
| C4 | Diagnostics produce false positives (noisy OOM/leak claims) | Med | High | Windows/min-samples, hysteresis, cooldowns, observed-vs-suspected labelling, per-rule fixtures, demo scenario golden test. | 05 |
| C5 | Replay diverges from live rendering | Low | High | One reducer, one render path; determinism test (same file twice → identical frames). | 06 |
| C6 | Recording schema frozen too early, forcing breaking changes | Med | Med | `/1` freeze only at Phase 06 DoD; additive-only policy; `/2` path documented. | 06 |
| C7 | Log interleaving/mixing between containers | Low | High | `StreamKey{id, epoch, gen}` tagging + generation check + test. | 04 |
| C8 | Terminal corruption on panic/exit | Low | High | Phase 00 guard + tests `[verified]`; regression test per phase; `panic="unwind"` mandatory. | continuous |

### 2.3 Security

| ID | Risk | L | I | Mitigation | Phase |
|----|------|---|---|-----------|-------|
| S1 | Escape-sequence injection from container output | Med | High | Sanitizer at ingest + render, corpus tests, ASCII mode, no raw logs option. | 04 |
| S2 | Sensitive data leaked into shared recordings | Med | High | Logs/env/cmd/hostname excluded by default; opt-in warning; best-effort scrubber documented as best-effort. | 06 |
| S3 | Malicious/corrupt recording exploits the reader | Low | High | Schema validation, line/index/window caps, no recursion, corrupt-file corpus, optional fuzz target. | 06 / 10 |
| S4 | Accidental destructive action | Low | High | Read-only default, `--allow-actions` + confirm + re-inspect, no delete/prune/exec ever. | 08 |
| S5 | Vulnerable transitive dependency | Med | Med | `cargo audit` + `cargo deny`, minimal features, `--locked`. | 03+ |
| S6 | Socket permission error handled badly (user "fixes" it with chmod) | Med | Med | Message names group membership or rootless socket, never `sudo`/`chmod`. | 03 |
| S7 | Release artefact tampering | Low | Med | `SHA256SUMS`, SBOM, optional cosign, provenance attestation. | 10 |

### 2.4 Schedule and maintainability

| ID | Risk | L | I | Mitigation | Phase |
|----|------|---|---|-----------|-------|
| M1 | Estimating effort in engineer-days without a team baseline | High | Low | Estimates labelled with assumptions; re-estimate at each phase exit; phases are independently shippable. | continuous |
| M2 | One maintainer → bus factor | Med | Med | Docs-first (this tree), ADRs, AGENTS.md conventions, small module contracts, standard gates. | continuous |
| M3 | Reducer becomes a god-function | Med | Med | Split by domain behind one entry point; review rule on file length (> 500 lines triggers a split). | 03+ |
| M4 | UI widget code grows without tests | Med | Med | Snapshot tests per breakpoint required in the phase DoD. | 01+ |
| M5 | Compile time discourages contribution | Med | Low | Keep dependency features minimal; release-only for LTO/cgu=1. | 09 |
| M6 | Podman quirks consume a whole phase | Med | Med | Phase 08 is post-MVP and explicitly optional for v1.0; Docker path must not depend on it. | 08 |

### 2.5 Product

| ID | Risk | L | I | Mitigation | Phase |
|----|------|---|---|-----------|-------|
| D1 | "Yet another ctop" perception | High | Med | Lead with replay + diagnostics + automation in README/demo; ship `demo` in Phase 01 so the differentiator is visible before the engine works. | 01 |
| D2 | Users expect actions (stop/restart) by default | Med | Low | `--allow-actions` documented prominently; deliberate posture (ADR-0012). | 08 |
| D3 | No adoption because install is manual | Med | Med | Single binary + `cargo install` first; Homebrew/Scoop in Phase 10 stretch. | 10 |
| D4 | Replay files too large to share in a chat | Med | Med | Size cap, `stats_every`, report summary as the shareable artefact (small JSON). | 07 |

## 3. Assumption ledger (each one, if wrong, changes the plan)

| # | Assumption | If wrong | How to falsify |
|---|-----------|----------|----------------|
| A1 | Docker/Podman expose enough per-container stats for our formulas | Redesign stats layer around cgroup reads (unprivileged, less portable) | Phase 03 fixtures + one live run |
| A2 | 100 stats requests/s are servable by a local daemon | Lower cadence or persistent streams | Phase 09 W3 |
| A3 | `sysinfo` refresh < 40 ms on 16 cores | Move to a dedicated thread and coarser cadence | Phase 02/09 |
| A4 | Ratatui 0.30 resolves on MSRV 1.85 | Stay on 0.29.0 | Phase 01 spike |
| A5 | Tokio current_thread suffices | `rt-multi-thread` (2 workers) | Phase 09 |
| A6 | Users accept read-only defaults | Re-evaluate `--allow-actions` prominence (not the default!) | user feedback |
| A7 | JSONL is small enough at default cadence | Enable `stats_every=2` default + document | Phase 06 A/B |
| A8 | Windows named pipe works with Bollard `pipe` feature | Document Windows as "engine via TCP/explicit host" (degrades promise) | Phase 03/10 |
| A9 | No one needs TLS engines (remote daemon) | Would pull rustls (~+1–2 MiB) and a CVE surface; new ADR | user feedback |

## 4. Kill criteria (when to stop or re-plan rather than push on)

| Signal | Response |
|--------|----------|
| Phase 09 shows input p95 > 200 ms at 100 containers after the bounded-sweep fix | Re-scope: publish "50 containers at 1 s, 100+ best-effort", update README and PRD before release |
| Recording overhead > 10 % CPU at 100 containers and `stats_every=4` still fails | Ship replay with lower-fidelity recordings and say so in the docs; do not pretend |
| Windows terminal restoration cannot be made reliable | Ship Linux/macOS first (Phase 10 partial), mark Windows "beta" in the compatibility matrix |
| Replay determinism cannot be achieved across platforms | Root-cause (float formatting/locale) before freezing `/1`; if unfixable, drop the byte-identical claim and keep semantic equality |
| Scope pressure to add management features | Escalate against PRD §8 "Never" list; the answer is a new product, not a bigger binary |

## 5. Review cadence

Re-score this register at every phase exit. A risk is only "retired" when a test,
a measurement, or a merged mitigation exists — not when it is discussed.
