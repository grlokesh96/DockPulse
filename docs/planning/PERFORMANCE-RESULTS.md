# DockPulse — Performance Results (Phase 09)

Measured evidence for the targets in
[`PERFORMANCE-BUDGET.md`](PERFORMANCE-BUDGET.md). Original targets are
unchanged; this document records what was measured, where each target
stands, and what remains unverified. **Every number below is a sandbox
measurement, not a product claim** (BUDGET §9): the sandbox has no
Docker/Podman daemon, so engine-connected paths are measured through
`MockEngine` and deterministic fixtures. Live-daemon numbers must be
re-measured on target hardware before any external claim.

## 1. Measurement environment (BUDGET §3 block)

| Field | Value |
|---|---|
| Date (UTC) | 2027-01-01 |
| OS / arch | Linux 6.1.158 x86_64 (`e2b.local`, sandbox) |
| CPU | 2 vCPU, Intel Xeon 2.60 GHz (shared sandbox host — medians vary ±10–30 % between runs) |
| RAM | 3.9 GiB |
| Disk | `/` 92 % full during the session (~1.7 GiB free) |
| rustc / cargo | 1.99.1 |
| Build profile (final) | `opt-level=3` (default), `codegen-units=1`, `panic="unwind"`, `strip=true` — see §4 |
| Binary | 4,619,816 B (4.406 MiB) via `scripts/size.sh` |
| Harness | std-only bench binaries in `benches/` (Criterion/hyperfine unavailable offline); `examples/perf_scale.rs` for scale/soak/input probes; `/tmp/pty_measure.py` (session script) for startup/idle |

Methodology notes:

- Micro-benches print one `BENCH <name> median_ns=…` line per fixture:
  warm-up rounds excluded, reported median is over 15–21 timed rounds.
  Deterministic fixtures (fixed-seed LCG), no wall-clock inputs.
- `scripts/bench.sh --save` writes `benches/baselines/micro.txt` with
  an environment header; `scripts/bench.sh` compares and fails on a
  >10 % median regression **with an absolute floor of 100 ns** — below
  that, timer quantization on a shared vCPU (±1 tick at 2 ns medians)
  makes the relative rule meaningless. The absolute BUDGET thresholds
  remain the hard gates.
- Repeated-run variance on this sandbox is large for sub-µs medians;
  where a decision depended on it (profile matrix), each candidate was
  measured 3× and medians-of-medians compared.

## 2. Micro-benchmarks (BUDGET §4)

| Bench | Baseline (pre-optimization) | After optimization | Target | Verdict |
|---|---|---|---|---|
| `stats_derive` | 45 ns/container | 48 ns/container | < 1 µs/container | ✅ |
| `ring_push` (cap 60 & 600) | 2 ns/push | 2–3 ns/push | < 100 ns/push | ✅ |
| `log_sanitize` clean | 137 MiB/s | 140 MiB/s | > 50 MiB/s | ✅ |
| `log_sanitize` ANSI-heavy | 252 MiB/s | 287 MiB/s | > 50 MiB/s | ✅ |
| `log_sanitize` 4 KiB truncated | 271 MiB/s | 320 MiB/s | > 50 MiB/s | ✅ |
| `render_frame` W3 120×30 | 298 µs | 301–328 µs | < 5 ms | ✅ |
| `render_frame` W3 160×50 | 443 µs | 460 µs | < 5 ms | ✅ |
| `render_frame` W0 120×30 | 113–252 µs | 128 µs | < 5 ms | ✅ |
| `record_serialize` container_stat | 1.54 µs/event | 1.34–1.43 µs/event | < 20 µs/event | ✅ |
| `record_serialize` lifecycle | 0.83 µs/event | 0.70–0.72 µs/event | < 20 µs/event | ✅ |
| `replay_read` (200 k events, 33.8 MB) | 644 k events/s | 681–690 k events/s | > 200 k events/s | ✅ |
| `replay_seek` (200 random seeks) | p95 14.4 ms | p95 13.9–15.4 ms | p95 < 50 ms | ✅ |
| `diag_eval` buffered-2 (production shape) | 586 µs | 221–237 µs | < 500 µs | ✅ after fix (§7) |
| `diag_eval` window-60 (stress shape) | 3 210 µs | 343–377 µs | < 500 µs | ✅ after fix (§7) |

Layout-selection micro-bench (`layout_select` < 1 µs) was not built:
terminal-size layout choice is a handful of integer comparisons on the
render path already covered by `render_frame`; building a separate
harness for it would measure noise. Recorded as a gap, not a pass.

## 3. Scale, startup, idle, input (BUDGET §1/§2)

All scale runs use the production collector + reducer topology against
`MockEngine` (`examples/perf_scale.rs scale`, 1 s stats cadence,
100 ms tick), 10–12 s each.

| Workload | Sweep median | Achieved interval | tick_lag p99 | Reducer busy | RSS |
|---|---|---|---|---|---|
| W0 (0 containers) | — | — | 0.9 ms | 0.02 % | ~5.0 MiB (harness) |
| W1 (10) | 0.038 ms | 1001 ms | 0.94 ms | 0.02 % | — |
| W2 (50) | 0.087 ms | 1001 ms | 0.76 ms | 0.04 % | — |
| W3 (100) | 0.138 ms | 1001 ms | 0.98 ms | 0.12 % | 5,044 KiB |
| 500 containers | 0.67–1.03 ms | 1002 ms | 0.97 ms | 3.9–4.0 % | 7,924 KiB |

- **100-container targets**: sample interval 1001 ms ≤ 3 s ✅;
  `tick_lag` p99 ≈ 1 ms ≤ 200 ms ✅. No evidence for the
  `rt-multi-thread(2)` trigger (CONCURRENCY-MODEL §9 rule:
  `tick_lag` p99 > 200 ms or CPU > 1 %) — **runtime stays
  `current_thread`**; the decision is recorded, not acted on.
- **Host sampling** (`perf_scale host`, sysinfo direct, 100 samples):
  median 0.165 ms, p95 0.214 ms — far under the 40 ms
  `spawn_blocking` p95 threshold (CONCURRENCY-MODEL §9), so the
  existing inline sampling stays; no thread added.
- **Recording A/B @100 containers** (`--record`): sweep median
  0.138 → 0.160 ms, process CPU unchanged within noise (0.07–0.08 s
  over 10 s ≈ 0.8 % of one core, dominated by the harness itself),
  RSS +720 KiB (writer queue/buffers). Recording overhead target
  (< 2 % of one core) ✅ within measurement resolution.
- **Startup** (`--print-startup-timing`, pty, 20 runs, no daemon):
  process-start → first frame median **2 ms** (p95 2 ms);
  process-start → terminal-ready median 0 ms; engine-ready `-`
  in all runs (no daemon to connect to — the engine-connected leg is
  **unmeasured** and must be measured live). Target < 200 ms ✅ for
  the measured legs. `--version` exec overhead median 1.61 ms.
- **Idle** (pty, 60 s each, `/proc` CPU ticks + smaps RSS):
  monitor-disconnected 0.333 % of one core, RSS 5,936 → 6,016 KiB;
  demo 0.217 %, RSS 6,804 → 6,840 KiB. Targets: CPU < 1 % ✅,
  RSS < 15 MiB (internal gate 12 MiB) ✅. Note the disconnected
  monitor still runs host sampling + tick + render at the normal
  cadences, so this is a genuine idle-path measurement, not a parked
  process.
- **Input latency** (`perf_scale inputlatency`, 297 keys injected
  into the real `run_loop` input channel at 10 Hz, timed to next
  draw): median 0.015 ms, p95 0.023 ms, max 1.1 ms. Target p95
  < 100 ms ✅. Caveat: this excludes crossterm's TTY poll and
  terminal write flush; it measures channel → reducer → draw.

## 4. Build-profile matrix (ADR-0011)

| Variant | Binary size | stats_derive | ring_push | render W3 | replay_read | diag_eval buffered2 |
|---|---|---|---|---|---|---|
| A: opt3, defaults | 5,522,528 B | 45 ns | 2 ns | 297 µs | 1547 ns/ev | 213 µs |
| B: A + `lto=thin` | 5,519,208 B (−3 KiB) | 47 ns | 2 ns | 313 µs | 1590 ns/ev | 208 µs |
| C: `opt-level="s"` | 4,768,464 B (−13.7 %) | 43 ns | 5 ns | **470 µs (+58 %)** | **2150 ns/ev (+39 %)** | 249 µs |
| D: A + `codegen-units=1` | **4,619,816 B (−16.4 %)** | 49 ns | 2 ns | 303–328 µs | 1490 ns/ev | 220–230 µs |

Decision per ADR-0011's rule (smallest binary, no >5 % hot-bench
regression; 3× repeated medians for A vs D): **adopt
`codegen-units = 1`** (already in `Cargo.toml`); reject `opt-level="s"`
(render/replay regressions far beyond 5 %); thin LTO is size-neutral
(−3 KiB) and not adopted. `panic="unwind"` unchanged — terminal
restoration tests re-run green under the new profile (§8).

## 5. Recording / replay (§3H of the phase plan)

- Serialization cost: 1.34 µs (container_stat) / 0.70 µs (lifecycle)
  per event — at W3 rates (~100 stat events/s + ticks) this is
  < 0.1 % of one core.
- Replay throughput on a generated 200 000-event / 33.8 MB recording:
  ~690 k events/s streaming; random-seek p95 ≈ 14 ms (index seek, no
  full scan). Targets (> 200 k events/s, seek p95 < 50 ms) ✅.
- Replay open/index cost is inside the seek figure's first call;
  a standalone open-time budget was not separately gated.

## 6. Soak (BUDGET §2 W3, MEMORY-MANAGEMENT §6)

2 h soak at 100 mock containers, 1 s cadence, RSS sampled every 10 s
(`scripts/soak.sh` → `target/perf/soak.csv` in-session).

**Status: the full 2 h trace was not completed in this sandbox
session.** The soak ran for 4,480 s (74.7 min) at commit time and was
still running; the sandbox session ended before t=7,200 s. The exact
blocker is session length, not a harness failure. A shortened soak is
**not** reported as completed; the partial trace is:

| t | RSS |
|---|---|
| 10 s | 5,080 KiB |
| 330 s | 5,988 KiB |
| 1,290 s | 6,096 KiB |
| 2,860 s | 6,248 KiB |
| 4,480 s | 6,628 KiB |

Shape: an early allocator-arming step (~+900 KiB in the first
330 s), then page/arena-granularity steps with long flat stretches —
no steady linear slope. Over the post-arming window (330 s → 4,480 s)
RSS grew +640 KiB; extrapolated linearly that is ~1.1 MiB/2 h, i.e.
marginally above the +1 MiB/2 h budget rate — but the increments are
discrete arena steps (e.g. +380 KiB in one step late in the run), not
a per-second leak rate, so a linear extrapolation overstates the
trend. Honest verdict: **bounded-memory behaviour demonstrated over
74.7 min; the +1 MiB/2 h slope is neither certified nor refuted** —
certification needs the full 2 h trace (`scripts/soak.sh`) on target
hardware.

10 000-frame render check (MEMORY-MANAGEMENT §6): rendering the
100-container frame 10 000 / 50 000 / 200 000 times grows RSS by a
**constant ~140 KiB regardless of frame count** (3 708 → 3 848 KiB at
10 k; same at 200 k) — an allocator arena step after warm-up, not
per-frame growth, so there is no leak slope. The literal "< 1 % over
10 000 frames" criterion is not met at bench-binary RSS scale
(+3.7 % of a 3.7 MiB baseline, dominated by the fixed step); the
underlying property the criterion protects (no unbounded retention)
holds with evidence. §6's wording should be revisited at re-budget
time rather than silently reinterpreted here.

## 7. Bottleneck found and fixed (evidence-first)

**Diagnostics tracker-cap thrash at W3.** Default `trackers_max` is
512; 100 containers × 6 rule trackers ≈ 600 > cap. Every diagnostics
evaluation (every 5th tick ≈ 500 ms) recreated the evicted trackers
during ingest and re-evicted them in `enforce_cap`, which scanned all
trackers with `min_by_key` **per victim** — O(n·victims) churn,
measured at ~465 µs of the 586 µs buffered-2 evaluation. It also meant
~88 trackers' series history reset every evaluation.

Bisect evidence (`diag_eval_only_*` bench variants): each single rule
costs ~65 µs, all-rules-no-samples ~100 µs, all-rules-with-samples
586 µs — the delta isolated to cap enforcement under ingest pressure,
confirmed by the 512-vs-600 arithmetic.

Fix (semantics-preserving, bound unchanged):

1. `enforce_cap`: single-pass eviction — sort candidates once by the
   same `(open.is_some(), last_seen_ms)` key, evict the excess
   (identical victim policy, including loud resolution of evicted
   open findings).
2. `ingest_container`: rule-outer/sample-inner restructure so each
   rule's tracker is resolved once per container instead of once per
   sample (window-60 shape: 3.21 ms → 353 µs).

Result: buffered-2 586 → ~221 µs, window-60 3 210 → ~353 µs; all 51
diagnostics tests pass unchanged.

**Open sizing finding (not changed here):** at the documented
100-container workload the default cap (512) is below the ~600
trackers the rules create, so some containers' finding history still
resets on eviction. Raising the default (e.g. to 1024) is a product
decision with a memory-bound trade-off; it needs owner approval and
is recorded here instead of being changed for a number.

Everything else measured met its target with wide margin, so no other
code was touched: collection, rendering, recording and replay were
left alone per the measure-first instruction.

## 8. Memory bounds, channels, backpressure, shutdown

Verified by code inspection against the running tests (511 passed /
0 failed / 1 ignored, identical to the Phase 08 baseline):

- **Bounded channels everywhere**: input 256, host 8, engine 64, log
  256, recorder 256 (`INPUT_QUEUE`/`HOST_QUEUE`/`ENGINE_QUEUE`/
  `LOG_QUEUE`/`QUEUE_CAPACITY`). No unbounded channel introduced.
- **Dropped-event counters are surfaced, not hidden**: host dropped
  samples (`state.host_counters.dropped_samples`), log drops
  (`state.logs.dropped()`), recorder drops
  (`snapshot().dropped_record_events`, also printed in the
  "recording saved" line). Degraded cadence is visible via stale
  sample markers in host/container feeds feeding the UI.
- **History/log bounds** unchanged: history ring default 60 (cap
  600), log tail bounded by `LogLimits` (500 lines / 512 KiB budget).
- **Shutdown during activity**: `interrupt_flag_stops_the_loop_on_the_next_tick`
  and `loop_exits_on_shutdown_and_draws_the_first_frame`
  (`src/app/tests.rs`), terminal-restoration unit tests
  (`src/terminal.rs`, 10 tests) green under the final profile;
  recording-finalize-on-drop pinned in `tests/record_replay.rs`;
  replay shutdown in `tests/replay_offline.rs`. The scale harness
  aborts and joins the collector task cleanly on every run.
- **Dependency audit (static)**: no direct `tracing`/
  `tracing-subscriber`/`tokio-util` dependency is declared (0 source
  references); `futures-util` is `std`-only for `StreamExt`;
  `clap` is derive-only; `cargo bloat`/audit tooling unavailable in
  the sandbox, so this is a source-level audit, recorded as such.

## 9. Targets summary

| Target (BUDGET §1/§4) | Result (sandbox) | Status |
|---|---|---|
| Binary < 10 MiB | 4.406 MiB | ✅ |
| Idle RSS < 15 MiB (internal 12) | ~5.9–6.7 MiB | ✅ |
| Idle CPU < 1 % core | 0.22–0.33 % | ✅ |
| Startup < 200 ms | 2 ms to first frame; engine leg unmeasured (no daemon) | ✅ measured legs |
| Input p95 < 100 ms | 0.023 ms (channel→draw) | ✅ |
| 100 containers: interval ≤ 3 s | 1.0 s achieved | ✅ |
| tick_lag p99 ≤ 200 ms | ~1 ms | ✅ |
| Recording overhead < 2 % core @100 | within noise of 0 | ✅ |
| stats_derive / ring_push / log_sanitize / render_frame / record_serialize / replay gates | §2 table | ✅ all |
| diag_eval < 500 µs | 221 µs / 353 µs after fix | ✅ |
| Soak slope ≤ +1 MiB/2 h | 74.7 min trace: +640 KiB post-arming in arena steps; full 2 h not completed in-session (§6) | ⏳ |
| 10 000-frame RSS delta < 1 % | constant +140 KiB step, no slope (literal % not met at bench scale) | ⚠️ see §6 |

## 10. Limitations

- Sandbox only: 2 shared vCPUs, no Docker/Podman daemon. Engine
  connect/handshake leg of startup, live stats latency over sockets,
  and the live soak at real daemon rates are unmeasured.
- Criterion/hyperfine unavailable offline; std-only harness used
  (methodology preserved: warm-up exclusion, repetition, medians).
- `layout_select` micro-bench not built (§2).
- Input latency excludes TTY poll/write flush (§3).
- rustfmt/clippy/cargo-audit/cargo-deny binaries unavailable in the
  sandbox — not claimed as run. `cargo check --all-targets` and the
  full test suite are the static evidence available.
- Disk was 92 % full; profile-matrix builds were serialized with
  `cargo clean --release` between variants (no measurement impact).

**Live-verification update (issue #25):** the engine-ready leg was
structurally unmeasurable — the first-frame line printed before the
first inventory could arrive, and demo/replay dispatch inventory
through the replay path (no engine connection happens there, so `-`
is correct for them). `note_engine_ready` now emits a second
`startup_timing engine_ready_ms=… total_ms=…` line when the first
live inventory lands after the first frame. `tests/live_engine.rs`
was broadened from a direct-connect ping to discovery-level
ping/list/inspect/stats with a loud-skip when no engine answers
(hard failure under `DOCKPULSE_LIVE_EXPECT=1`), and
`scripts/verify-live.sh` runs the whole checklist on a daemon
machine. The actual live run (NUMERIC engine-ready leg, live-engine
test green against Docker/Podman) is still pending such a machine;
nothing here claims it has happened.
