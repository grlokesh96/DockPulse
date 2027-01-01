# DockPulse — Performance Budget and Benchmark Plan

Rule observed throughout: **no number is reported as a result unless it came from
a run on named hardware.** Everything else is a target, a budget, or an estimate.
Today exactly one measurement exists: the Phase 00 stripped binary size
**1 202 760 bytes ≈ 1.15 MiB** `[measured]`.

---

## 1. Targets, realism, and acceptance

| Metric | Target | Realistic? | Acceptance criteria | Confidence |
|--------|--------|-----------|---------------------|-----------|
| Release binary | < 10 MiB | **Yes, easily.** Phase 00 is 1.15 MiB; adding Tokio + Bollard + sysinfo + serde + toml is estimated 4–6 MiB stripped `[estimate]`. | `stat -c %s` on the stripped Linux binary ≤ 10 485 760 B | high |
| Idle RSS (no containers) | < 15 MiB | **Yes.** Arithmetic in [Memory §3](../architecture/MEMORY-MANAGEMENT.md#3-per-component-budget) gives ≈ 3.3 MiB of live data; the rest is allocator/thread slack. Internal goal: ≤ 12 MiB. | `VmRSS` p95 over a 60 s idle window | medium |
| Idle CPU | < 1 % of one core | **Yes, if no busy loops.** One timer wake/s plus one 50 ms input poll; expect ≪ 1 %. Risk: sysinfo refresh cost on Windows WMI. | `pidstat -p <pid> 1 60` mean ≤ 1.0 % | medium |
| Startup to first frame | < 200 ms | **Yes on Linux, risky on Windows.** DLL loading + sysinfo first refresh + engine `_ping`. Budget: 20 ms process, 60 ms libs, 60 ms first sysinfo refresh, 40 ms engine probe, 20 ms first draw `[estimate]`. | `--print-startup-timing` (Phase 09 debug flag) p95 ≤ 200 ms over 20 runs | medium |
| Input latency p95 | < 100 ms | **Yes.** Path contains no I/O; bounded by frame throttle (33 ms) + draw. | Synthetic key injection at 10 Hz for 60 s; p95 ≤ 100 ms | high |
| Container scale | 100+ | **Yes for monitoring with visible cadence degradation.** Not at a guaranteed 1 s/container. | 100 containers, achieved sample interval ≤ 3 s, `tick_lag` p99 ≤ 200 ms | medium |
| History | 60 samples | Yes — fixed capacity. | Config default 60, cap 600 | high |
| Log retention | 500 lines / 512 KiB | Yes — dual cap. | Cap tests | high |
| Dependencies | none mandatory | Yes by construction. | grep CI for network/db crates | high |
| Recording overhead | < 2 % of a core at 100 containers | Plausible `[estimate]`; unmeasured. | Phase 09 A/B with and without `record` | low |

### Proposed re-budgeting (recommendation)

| Metric | Published target | Internal gate | Reason |
|--------|------------------|---------------|--------|
| Idle RSS | 15 MiB | 12 MiB | keeps allocator slack as evidence of real headroom |
| RSS @ 100 containers | 15 MiB | 20 MiB | honest about per-row trends |
| Startup | 200 ms | 250 ms on Windows 11, 200 ms elsewhere | console/DLL init is not ours to optimise |
| Container cadence | "100+" | "100 containers at ≤ 3 s sample interval, shown in the header" | promise what is measurable |

## 2. Workload definitions

| ID | Workload | Definition |
|----|----------|-----------|
| W0 | Idle host, no containers | engine reachable, 0 containers, 120×30 terminal, no logs open |
| W1 | 10 containers | 10 running, no log panel |
| W2 | 50 containers | 50 running, no log panel |
| W3 | 100 containers | 100 running, one log stream open, 60-sample history |
| W4 | 500 simulated | `MockEngine` only (no daemon), 100 open logs pinned to 1 |
| W5 | Log flood | 1 container emitting 1 MiB/s of 200-byte lines for 60 s |
| W6 | Rapid switching | change selected container 5×/s for 60 s (log restarts) |
| W7 | Replay large | 100 MiB / ~1 M-event recording, 8× speed, 200 seeks |
| W8 | Soak | W3 for 2 h |
| W9 | Daemon loss | kill the daemon every 60 s for 10 min (MockEngine fault injection) |
| W10 | Resize storm | resize 20×/s between 80×24 and 200×60 for 30 s |
| W11 | Recording A/B | W3 with and without `record --duration 5m` |

## 3. Measurement environment (must be recorded with every result)

```text
OS:            <exact distribution/version or Windows build or macOS version>
Kernel:        uname -r
CPU:           model, logical cores, governor (performance)
RAM:           total, type
Disk:          SSD/NVMe, filesystem
Terminal:      emulator + version, size, TERM value
Rust:          rustc/cargo version, build profile flags
Engine:        Docker version / Podman version, rootless or rootful
Load:          no other workloads; run 3×, report median + p95
Method (mem):  /proc/<pid>/smaps_rollup (Linux), vmmap/taskinfo (macOS), Private
               Working Set (Windows)
Method (cpu):  pidstat 1 60 mean, plus `perf stat -e task-clock,cache-misses`
Method (start): hyperfine 20 runs, warm page cache, plus internal
               `--print-startup-timing` breakdown
```

Until this table is filled in with a real machine, **no performance claim ships in
the README**.

## 4. Benchmark plan (Criterion unless noted)

| Bench | Fixture | Metric | Success |
|-------|---------|--------|---------|
| `stats_derive` | 1000 raw stats pairs incl. resets/unlimited | ns/op | < 1 µs per container per tick |
| `ring_push` | capacity 60 / 600 | ns/op | < 100 ns |
| `log_sanitize` | clean / ANSI-heavy / 4 KiB truncated | ns/KiB | > 50 MiB/s |
| `render_frame` | W3 state, 120×30 and 160×50 via `TestBackend` | µs/frame | < 5 ms (30 fps headroom) |
| `record_serialize` | 400 B event | ns/event | < 20 µs |
| `replay_read` | 100 MiB fixture | events/s | > 200 k/s |
| `replay_seek` | random 200 seeks | ms/seek | p95 < 50 ms |
| `layout_select` | 4 sizes | ns/op | < 1 µs |
| `diag_eval` | 100 containers × 10 rules | µs/eval | < 500 µs |
| `startup` (hyperfine) | release binary, `--version` and first frame | ms | targets in §1 |
| `soak` (script) | W8 | RSS slope | ≤ +1 MiB over 2 h |

Repetition policy: Criterion defaults (100 samples, 3 s warm-up, 5 s measurement)
for micro-benches; process-level benches use hyperfine with 20 runs and report
median/p95. Regression gate: **> 10 % median regression** on `stats_derive`,
`ring_push`, `render_frame`, or `replay_read` fails the PR (baselines committed as
JSON under `benches/baselines/`).

## 5. Optimisation experiment matrix (Phase 09)

| Variable | Values | Measure |
|----------|--------|---------|
| `opt-level` | `3`, `s`, `z` | size, `stats_derive`, `render_frame`, `log_sanitize` |
| `lto` | off, `thin`, `fat` | size, wall-clock release build time |
| `codegen-units` | 1, 16 | size, runtime benches, build time |
| `panic` | `unwind` only | (abort is rejected: breaks terminal restoration) |
| `strip` | `true` | size only |
| dependency features | before/after each reduction | size via `cargo bloat --crates` |

Expected trade-offs (to be confirmed, not assumed):

| Setting | Size | Runtime | Build time | Notes |
|---------|------|---------|-----------|-------|
| `opt-level = 3`, thin LTO, cgu 16 | larger | best | fast | current profile is `panic=unwind, strip=true` only `[verified]` |
| `opt-level = "s"`, thin LTO, cgu 1 | smaller | ~5 % slower `[estimate]` | slowest | likely final choice |
| `opt-level = "z"` | smallest | ~10–20 % slower `[estimate]` | slow | only if `"s"` misses 10 MiB (it will not) |
| fat LTO | smallest-ish | equal/better | very slow | only if thin LTO is insufficient |

Non-negotiable invariants that optimisation must not break: `panic = "unwind"`,
terminal cleanup ordering, `--locked` builds, MSRV 1.85, and no
`unsafe`/`build-std`.

## 6. Build and compile time

| Stage | Budget | Notes |
|-------|--------|-------|
| `cargo check --all-targets` | < 15 s incremental `[estimate]` | the inner loop |
| `cargo test` | < 60 s | unit + integration; snapshots are string compares |
| `cargo build --release` (cgu 1 + thin LTO) | < 4 min `[estimate]` | CI only |
| Full matrix (3 targets) | < 15 min | GitHub Actions, cached `target/` via `Swatinem/rust-cache` |

If release builds exceed 10 minutes, drop `codegen-units = 1` before dropping
LTO (size impact of cgu is smaller than LTO's on typical Rust code `[assumption]`).

## 7. Profiling plan

| Question | Tool | Phase |
|----------|------|-------|
| Where does CPU go at 100 containers? | `cargo flamegraph` (perf) once, W3 | 09 |
| Which crate costs bytes? | `cargo bloat --crates` | 03, 09 |
| Which functions grew the binary? | `cargo bloat -n 30` | 09 |
| Is memory flat? | `/proc/self/smaps_rollup` sampling script | 09 |
| Are there allocation hot spots? | `valgrind --tool=massif` (Linux) on a 60 s W3 run | 09 |
| Coverage of new code | `cargo llvm-cov --summary-only` (advisory, not a gate) | 10 |

## 8. Architectural decisions that could hurt these budgets

Every one of these is deliberate; each has a counterweight and a phase that
re-checks it.

| Decision | Threatens | Why we accept it | Counterweight |
|----------|-----------|------------------|---------------|
| Tokio + hyper + Bollard dependency stack | binary size, startup | no realistic alternative for an async Docker client | feature discipline, `cargo bloat` per phase, size gate |
| `sysinfo` full-refresh model | CPU, startup, latency | cross-platform host metrics without writing three platform backends | `spawn_blocking`, reduced features, 1 s cadence, measurement |
| Ratatui double buffer | memory (O(width×height)) | diffing gives free idle frames | frame throttle, no per-frame allocations |
| Immediate-mode redraw of the whole `UiState` | CPU per frame | simplicity and testability | change-driven redraw, 30 fps cap, precomputed visible indices |
| Log ring in memory (512 KiB) | memory | users need scrollback without disk I/O | dual cap, no logs in recordings by default |
| JSON Lines recording | recording size, I/O | inspectable, crash-tolerant, no DB | `stats_every`, inventory-on-change, `--max-bytes` |
| Single-owner state with `try_send` drops | data completeness | protects latency and memory absolutely | drop counters surfaced in the UI and recorded |
| Bounded stats sweep (8 concurrent) | metric freshness at 500 containers | prevents socket storms and CPU spikes | achieved cadence shown in header; streaming mode documented as an alternative |
| `current_thread` runtime | CPU-bound throughput at 500 containers | memory and determinism win at 100 containers | measured switch to `rt-multi-thread(2)` if `tick_lag` p99 > 200 ms |
| `strip = true` + `panic = "unwind"` | (nothing; only binary size) | terminal restoration on panic is non-negotiable | never switch to `abort` |
| Thin LTO + `codegen-units = 1` | compile time | smaller binary | CI-only release builds; drop cgu before LTO if builds exceed 10 min |
| No custom allocator | fragmentation risk | avoids size and a dependency | soak test; revisit only with evidence |

## 9. Phase 09 published results (2027-01-01)

Measured sandbox results, the profile-matrix decision
(`codegen-units = 1` adopted; `opt-level="s"` and thin LTO rejected
with evidence), the one bottleneck found and fixed (diagnostics
tracker-cap eviction churn), soak status, and limitations are
recorded in [`PERFORMANCE-RESULTS.md`](PERFORMANCE-RESULTS.md).
Targets in §1/§4 are unchanged by publication. Two items are carried
forward explicitly rather than closed: the full 2 h soak trace
(§6 of the results doc) and the `trackers_max` default-vs-W3 sizing
question (results §7). Baselines live in `benches/baselines/micro.txt`;
harnesses in `benches/`, `examples/perf_scale.rs`, and `scripts/`.

## 10. What will *not* be claimed

- No comparison against htop/btop/ctop/lazydocker/Glances startup, RSS, or CPU.
  We did not measure them; secondary blog comparisons exist but are not our data.
- No "scales to 1000 containers" claim (500 is a simulated mock benchmark only).
- No Windows performance numbers until measured on Windows 11 hardware.
- No benchmark from a sandbox with a debug build, a cold cache, or a contended
  VM. Any result must be reproducible by a reader with the method in §3.
