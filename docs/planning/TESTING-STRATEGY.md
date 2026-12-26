# DockPulse — Testing and Quality Strategy

Bias: **pure functions and injected seams** over integration tests, because the
architecture (single-owner state, pure reducer, trait-based engine, manual clock)
makes most behaviour unit-testable without a daemon, a terminal, or a sleep.

Phase 00 baseline `[verified]`: 11 unit + 4 integration tests pass; terminal
cleanup ordering and unwinding are covered with a fake terminal.

---

## 1. Test pyramid (planned)

| Layer | Count (target) | Speed | What it proves |
|-------|----------------|-------|----------------|
| Unit — pure logic | ~180 | < 5 s total | stats math, rings, sanitizer, rules, layout, CLI parsing, schema |
| Component — module + fake | ~60 | < 20 s | reducer transitions, scheduler concurrency limits, recorder caps, replay seeks |
| Integration — binary/process | ~25 | < 60 s | exit codes, stdout purity, record→replay round trip, offline replay |
| Snapshot — TUI buffers | ~30 | < 5 s | layouts, states, themes, ASCII mode |
| Benchmark | ~10 | manual | performance gates (§7) |
| Soak / manual | 3 | nightly/manual | memory stability, Windows/macOS smoke |

## 2. Required test seams (built in the phases that need them)

| Seam | Trait/type | Phase | Why |
|------|-----------|-------|-----|
| Terminal | `TerminalOps` (exists) | 00 | fake ordering/failure injection `[verified]` |
| Clock | `Clock` → `ManualClock` | 01 | deterministic ticks, rules windows, replay |
| Engine | `Engine` → `MockEngine` | 03 | no daemon in CI, fault injection |
| Host metrics | `HostSource` trait → `FakeHost` | 02 | deterministic host graphs for UI/replay tests |
| Recording sink | `EventSink` trait → `Vec<u8>` | 06 | no temp files, injectable ENOSPC |
| Jitter | `Jitter { seed }` | 03 | reproducible backoff |
| Input | `mpsc` injection | 01 | scripted key events |

## 3. Test inventory by area

### 3.1 CLI (`tests/cli.rs` + `src/cli`)

- Every subcommand parses; unknown flags/commands exit 2 with a message
  `[exists for Phase 00]`.
- Value validation: `--duration 0`, `--refresh 10ms`, `--history-samples 5000`,
  `--format xml`, container id `zzz` → exit 2 with a specific message.
- Non-interactive guard for TUI commands; `--help`/`--version` still work when
  redirected `[verified]`.
- Env precedence matrix (flag/env/file/default) — one test per row.
- stdout purity: `check`/`report` output contains no `\x1b` and nothing but the
  document.

### 3.2 Metrics math (`engine/stats`, `metrics/*`)

Table-driven, no I/O:

| Case | Expected |
|------|----------|
| first sample | `cpu_pct = None`, rates `None` |
| `system_delta = 0` | `None`, no panic, no division |
| 4-core container at 25 % of one core | `cpu_pct ≈ 25.0` (± 0.01) |
| counter reset (`cur < prev`) | `reset = true`, rates 0, baseline replaced |
| unlimited memory (`limit = 0`) | `mem_pct = None`, usage raw |
| `limit ≥ host total` | `mem_pct = None` |
| cgroup v1 `cache` vs v2 `inactive_file` | correct subtraction per version |
| `Δt > 3 × interval` | rate suppressed for one tick |
| host: 2 refreshes | CPU % within 0.1 of the simulated utilisation |
| per-core 300 cores | 256 shown + aggregate row |

### 3.3 Reducer (`app/update`)

Selection bounds, sort stability (ties keep name order), filter application,
`Esc` precedence (overlay → filter → quit), pause, log focus switch, epoch
invalidation, seek clamping, notice queue cap, help scroll bounds.

### 3.4 Scheduler (`collect`)

With a scripted `MockEngine` and paused time: max in-flight ≤ 8; no duplicate
in-flight per container; sweep overrun abandons and counts; backoff schedule
matches `1,2,4,8,16,30` with the seeded jitter; recovery bumps `epoch` exactly
once; cancellation stops in-flight work within one tick.

### 3.5 Logs (`logs`)

Sanitizer corpus (OSC 52 clipboard, DCS, 8-bit CSI `\x9b`, nested escapes,
`\r\n`, tabs, 1 MiB single line, invalid UTF-8, NUL bytes); ring caps (count and
bytes independently); batch drop counting; generation tagging prevents mixing;
`StopLogs` yields no further events; truncation marker text.

### 3.6 Diagnostics (`diag`)

Per rule: positive fixture, negative fixture, flapping fixture (no duplicate
findings), cooldown fixture, recovery/close fixture, insufficient-samples fixture
(no finding). Cross-rule golden test for the demo scenario: exactly the expected
finding set at the expected times; `exit 137` alone ⇒ `info` "possible signal",
never `crit` OOM.

### 3.7 Recording / replay (`record`, `replay`)

Acceptance criteria R-1…R-16 from
[Incident Replay §6](../architecture/INCIDENT-REPLAY.md#6-acceptance-criteria), plus:
round-trip equality of findings, byte-identical `demo --record` across runs,
seek equivalence at every 100th event, `stdin` replay, and a "no engine
constructed" guard.

### 3.8 TUI snapshots

`TestBackend` at 80×24, 120×30, 160×50 + `TooSmall`; states: loading, empty,
degraded, paused, replay, help, confirm, no-colour, ASCII. Assertions are
`Buffer`-to-string comparisons (`assert_eq!(buffer_text, expected)`) kept in the
test file so diffs are reviewable — no `insta` initially.

### 3.9 Concurrency / stability (scripted, not flaky)

| Test | Shape |
|------|-------|
| No lost wakeups | paused-time loop drives 1000 ticks, asserts all handled |
| Starvation | synthetic key storm + metric storm; asserts ticks are not skipped beyond N |
| Task leak | after shutdown, `JoinSet::len() == 0` and no lingering handles |
| Cancellation | every task exits within the deadline given the token |
| Channel full | producers never block; drop counters increase |
| Memory caps | per-structure cap assertions after 10× cap pushes |

### 3.10 Cross-platform

| Platform | Automated | Manual |
|----------|-----------|--------|
| Linux (Ubuntu 24.04) | full suite + pty smoke | — |
| Windows 11 | build + `--help/--version/demo --record` + unit tests | Interactive TUI smoke checklist, Ctrl+C, resize, named-pipe engine |
| macOS 13+ | build + unit/integration + pty smoke | TUI smoke checklist |

Manual checklist lives in [Compatibility Matrix §6](COMPATIBILITY-MATRIX.md#6-manual-verification-checklist).

## 4. Mandatory quality gates (every PR, then CI)

```console
cargo fmt --all -- --check
cargo check --locked --all-targets
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
cargo build --locked --release
```

Additional gates by phase:

| Gate | From phase | Command |
|------|-----------|---------|
| `cargo audit` (RustSec) | 03 | `cargo audit --deny warnings` |
| `cargo deny check` | 03 | licences + duplicates + sources |
| `cargo fmt` on docs examples | 01 | n/a (docs are not compiled) |
| `cargo llvm-cov --summary-only` (advisory) | 10 | report, not a threshold |
| `cargo bloat --crates` note in PR | 03 | size attribution |
| Bench regression check | 09 | `cargo bench` vs baselines |

**Do not** add a coverage percentage gate in MVP: line coverage rewards tests of
trivial getters and punishes the wide `match` in the reducer. Instead each phase's
Definition of Done requires named behaviours, not a number.

## 5. Tool evaluation (when each is worth it)

| Tool | Worth it? | When / why |
|------|-----------|-----------|
| `cargo-audit` | **yes** | Advisories on ~40 transitive crates; weekly + on lockfile change. |
| `cargo-deny` | **yes** | Licence/source/duplicate policy; single config file; prevents accidental GPL or git-source deps. |
| `cargo-llvm-cov` | advisory | Useful to spot untested modules; not a gate. |
| `cargo-bloat` | **yes (report)** | Binary size is a product promise; run per release. |
| `cargo-flamegraph` | once per phase 09 | CPU attribution at 100 containers. |
| `criterion` | **yes** | Regression detection on the four hot paths. |
| `hyperfine` | **yes** | Process-level startup measurement (`--version`, first frame). |
| `insta` | **no (for now)** | Snapshot churn vs string asserts; revisit in 09. |
| `proptest`/`quickcheck` | **no** | Deterministic pseudo-random loops give the same value without a dependency. |
| `cargo-nextest` | optional | Faster local/test iteration; not required for CI correctness. |
| `mutants`/`tarpaulin` | **no** | Cost/benefit not justified at this size. |
| `cargo-fuzz` | stretch (10) | Only for the recording reader, which parses untrusted files. |
| `miri` | **no** | `#![forbid(unsafe_code)]`; no UB surface of ours. |
| `loom` | **no** | No custom synchronization primitives. |

## 6. Fixtures and their homes

```text
tests/fixtures/
  docker/list.json              # /containers/json response (3 containers)
  docker/stats_running.json     # one-shot stats, cgroup v2
  docker/stats_cgroup_v1.json   # cache field variant
  docker/stats_unlimited.json   # limit = 0
  docker/logs_multiplexed.bin   # 8-byte framed stdout/stderr
  podman/list_compat.json
  recordings/minimal.jsonl      # header + 5 events
  recordings/demo.jsonl         # generated by demo --record, committed
  recordings/truncated.jsonl    # cut mid-line
  recordings/corrupt.jsonl      # bad JSON at line 7
  recordings/future_kind.jsonl  # unknown kind
  recordings/hostile.csv.jsonl  # quotes/commas/newlines in names
```

Fixtures are small (< 100 KiB total), committed, and never generated at test time
(except `demo.jsonl`, which has an equality test against a fresh generation).

## 7. Performance test integration

- Criterion benches run in CI only on `main` and release PRs (5–10 min).
- Baselines are committed as JSON; the comparison step prints a table and fails on
  > 10 % median regression for the four gated benches.
- Soak and fault-injection runs are manual/nightly (they need ≥ 30 min).

## 8. Error-recovery test matrix

| Scenario | Injection | Expected |
|----------|-----------|----------|
| Engine socket missing | `MockEngine::unavailable` | monitor runs host-only, exit 0, actionable notice |
| Permission denied | `EngineError::Forbidden` | slow retry, remediation text, no panic |
| Daemon restart mid-session | epoch bump | rows stale-marked, baselines reset, no rate spikes |
| Log stream killed | stream error | one `LogStreamEnded`, panel shows reason, no leak |
| Recorder disk full | `EventSink` error | recording stops, one notice, partial file readable |
| Replay corrupt | fixture | exit 2 with line number |
| Terminal write fails | fake backend error | fatal path, cleanup attempted, message on stderr |
| Panic in reducer | `panic!` in a test rule | caught, terminal restored `[verified pattern from 00]` |

## 9. Definition of Done for tests (applies to every phase)

- [ ] New public behaviour has at least one unit test naming the behaviour.
- [ ] Every documented cap has an assertion test.
- [ ] Every new error variant has a rendering test (message contains the
      actionable text).
- [ ] No test sleeps for real time; no test depends on a live daemon or a TTY
      (except the explicitly marked pty/`#[ignore]` live tests).
- [ ] Five quality gates pass locally and in CI.
- [ ] New fixtures are < 10 KiB each unless justified in the PR.
