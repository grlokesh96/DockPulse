# Phase 04 — Logs, Navigation, Filtering and Configuration Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans. Steps use checkbox (`- [ ]`) syntax.

**Goal:** safe, bounded, real-time log streaming for the selected container, with
search/pause/scroll, plus the TOML+env configuration system and the navigation
polish (filters, compose grouping, mouse).

**Architecture:** one cancellable stream task per focused container, a bounded
`LogStore` ring in `AppState`, a sanitizer applied at ingest and at render, and a
generation-tagged batch so two containers can never interleave. Configuration is
resolved once at startup with explicit precedence.

**Tech Stack:** + `toml` (parse only); Bollard `logs` stream.

**Spec:** [DATA-FLOW §2](../architecture/DATA-FLOW.md#2-log-streaming-lifecycle) ·
[SECURITY §4](../architecture/SECURITY-ARCHITECTURE.md#4-terminal-escape-injection) ·
[MODULE-DESIGN M02/M11](../architecture/MODULE-DESIGN.md) ·
[PRODUCT-REQUIREMENTS §4.3](../planning/PRODUCT-REQUIREMENTS.md#43-logs-fr-l)

## Global Constraints

- Log retention: 500 lines **and** 512 KiB; per line 4 KiB; batch ≤ 16 lines / 8 KiB.
- Every externally sourced string passes `sanitize()` before storage **and** reuse at render.
- Focus switch: cancel old token → await task end (≤ 250 ms) → start new stream.
- No regex crate; search is case-insensitive substring.
- Config: flags > `DOCKPULSE_*` env > `./dockpulse.toml` > user config > defaults;
  `deny_unknown_fields`; file size cap 1 MiB.
- All five gates `--locked`.

## Review Focus

1. **Escape-sequence injection from logs** — OSC 52/DCS/8-bit CSI must be stripped;
   pinned by `sanitizer_strips_osc_52_and_dcs` and `no_ansi_reaches_the_buffer`.
2. **Logs from two containers mixed** — generation tagging; pinned by
   `late_batches_from_previous_stream_are_discarded`.
3. **Memory growth under a log flood** — dual caps + drops; pinned by
   `flood_keeps_line_count_and_bytes_under_caps`.
4. **Stream leak on rapid switching** — token cancellation + joined handle; pinned by
   `rapid_switching_leaves_no_running_streams`.
5. **Config typo silently ignored** — `deny_unknown_fields` + explicit message;
   pinned by `unknown_config_key_is_an_error`.

---

## 1. Objective

A trustworthy log viewer and a configurable application.

## 2. Business and technical value

Logs are where users actually diagnose problems; the sanitizer is the project's
most concrete security control; configuration is what makes the tool adoptable in
teams (shared `dockpulse.toml`).

## 3. Prerequisites

Phase 03 (`Engine`, `ContainerId`, cancellation pattern).

## 4. Required skills

ANSI escape-sequence knowledge, stream reassembly, `VecDeque` invariants, TOML/serde
config design, mouse-event wiring (optional).

## 5. Dependencies

`toml` (parse+serde). No `regex`, no `chrono`.

## 6. Files to create

```text
src/logs/mod.rs               # LogStore, LogLine, LogBatch, StreamKey
src/logs/sanitize.rs          # escape/control stripping (the security core)
src/logs/stream.rs            # stream task: connect, reassemble, batch, cancel
src/logs/filter.rs            # substring search + match navigation
src/config/mod.rs             # Config + Default impls (documented values)
src/config/file.rs            # discovery + parse + size cap
src/config/env.rs             # DOCKPULSE_* parsing
src/config/merge.rs           # precedence resolution
src/ui/logs.rs                # log panel: scroll, pause, search highlight
src/ui/overlays/filter.rs     # filter menu
tests/logs_sanitize.rs        # corpus
tests/logs_stream.rs          # interleaving/cancel/caps
tests/config_precedence.rs    # matrix
tests/fixtures/logs/*.bin     # multiplexed frames, hostile escapes
```

## 7. Files to modify

| File | Change |
|------|--------|
| `Cargo.toml` | add toml (no default features beyond parse/serde) |
| `src/engine/mod.rs`, `src/engine/docker.rs` | `logs()` returning a stream + `LogEnd` reason |
| `src/app/event.rs` | `LogBatch`, `LogStreamEnded` |
| `src/app/state.rs` | `LogStore`, `stream_gen: u64`, `decode_errors` |
| `src/app/mod.rs` | `Effect::StartLogs/StopLogs` dispatch, child tokens |
| `src/app/update.rs` | log reducer (append/evict/filter/pause/scroll) |
| `src/ui/table.rs` | compose grouping, filter state display, `[`/`]` navigation |
| `src/main.rs` | load config before TTY setup; map `ConfigError` → exit 2 |
| `src/cli.rs` | `--config`, `--mouse` activation, `--log-tail` (default 200) |

## 8. Tasks

### Task 1: Sanitizer (write this first)

**Files:** Create `src/logs/sanitize.rs`; Test `tests/logs_sanitize.rs`.
**Interfaces:** `pub fn sanitize(input: &str) -> Cow<'_, str>`; `pub fn truncate_line(line: &str, max: usize) -> Cow<'_, str>`; `pub fn decode_lossy(bytes: &[u8]) -> (String, usize /*replacement count*/)`.

- [x] Step 1: Corpus tests: `strips_csi_color`, `strips_osc_52_clipboard`, `strips_dcs_and_apc`,
      `strips_8bit_csi_0x9b`, `keeps_newline_and_tab_only`, `normalises_crlf`,
      `drops_nul`, `invalid_utf8_becomes_replacement_and_counts`, `truncates_at_4kib_with_marker`,
      `sanitize_is_idempotent`, `sanitize_is_linear_on_1mib_input` (timed loosely).
- [x] Step 2: Run — expect failures.
- [x] Step 3: Implement a single-pass byte scanner with a state machine (Ground/Escape/CSI/OSC/DCS/APC).
- [x] Step 4: Run — expect pass; `cargo clippy -D warnings`.
- [x] Step 5: Commit.

### Task 2: `LogStore` with dual caps

**Files:** Create `src/logs/mod.rs`; Test inline.
**Interfaces:**
```rust
pub struct LogLine { pub at: TickMs, pub source_ts: Option<Arc<str>>, pub text: Arc<str>, pub stream: Stream (Stdout|Stderr), pub truncated: bool }
pub struct LogStore { lines: VecDeque<LogLine>, bytes: usize, dropped: u64, decode_errors: u64 }
impl LogStore { pub fn push_batch(&mut self, b: LogBatch); pub fn filtered(&self, q: Option<&str>) -> Vec<usize>; }
```
- [x] Step 1: Tests `evicts_oldest_when_line_cap_hit`, `evicts_when_byte_cap_hit`, `single_huge_line_is_truncated_before_store`, `filter_is_case_insensitive_substring`, `empty_query_returns_all`, `bytes_counter_never_goes_negative`.
- [x] Step 2: Run — expect failure.
- [x] Step 3: Implement.
- [x] Step 4: Run — expect pass.
- [x] Step 5: Commit.

### Task 3: Stream task with generation + cancellation

**Files:** Create `src/logs/stream.rs`; Modify `src/engine/{mod,docker}.rs`.
**Interfaces:** `pub struct StreamKey { pub id: ContainerId, pub epoch: u32, pub gen: u64 }`; `pub async fn run_log_stream(engine: Arc<dyn Engine>, key: StreamKey, tx: mpsc::Sender<AppEvent>, cancel: CancellationToken, tail: usize)`.

- [x] Step 1: Tests `batch_carries_stream_key`, `late_batches_from_previous_stream_are_discarded`,
      `cancel_ends_task_within_250ms`, `stream_end_emits_single_event`, `no_events_after_stop`.
- [x] Step 2: Run — expect failure.
- [x] Step 3: Implement: Bollard `logs` with `follow`, `stdout`, `stderr`, `timestamps`, `tail`; reassemble partial lines; sanitize; batch by 16 lines/8 KiB; `try_send`.
- [x] Step 4: Run — expect pass.
- [x] Step 5: Commit.

### Task 4: Log panel UI + search + pause

**Files:** Create `src/ui/logs.rs`; Modify `src/ui/mod.rs`, `src/ui/keys.rs`.
- [x] Step 1: Tests (buffer): `logs_panel_shows_pause_and_filter_state`, `search_highlights_matches` (styled span present), `scroll_is_clamped_to_content`, `no_ansi_reaches_the_buffer` (assert the rendered text contains no `\x1b`), `stderr_lines_are_distinguished_by_glyph_not_only_colour`.
- [x] Step 2: Run — expect failure.
- [x] Step 3: Implement with a precomputed visible-index vector on state change (no per-frame filtering).
- [x] Step 4: Run — expect pass; snapshot at 120×30 with a hostile line in the store.
- [x] Step 5: Commit.

### Task 5: Configuration system

**Files:** Create `src/config/{mod,file,env,merge}.rs`; Test `tests/config_precedence.rs`.
**Interfaces:**
```rust
pub struct Config { pub refresh: Duration, pub history_samples: usize, pub theme: ThemeKind,
  pub ascii: bool, pub mouse: bool, pub host: Option<String>, pub log_tail: usize,
  pub diag: DiagConfig, pub record: RecordConfig }
pub fn resolve(flags: &Flags, env: &EnvSource, cwd: &Path, home: &Path) -> Result<(Config, Vec<Warning>), ConfigError>;
```
- [x] Step 1: Tests for each row of the precedence matrix (5 rows × representative keys),
      plus `unknown_config_key_is_an_error`, `out_of_range_is_clamped_with_warning`,
      `oversized_config_is_rejected_at_1mib`, `missing_config_is_not_an_error`,
      `env_invalid_value_is_exit_2`.
- [x] Step 2: Run — expect failures.
- [x] Step 3: Implement discovery (`XDG_CONFIG_HOME`, `APPDATA`, `HOME`, `--config`) and merging.
- [x] Step 4: Run — expect pass.
- [x] Step 5: Commit.

### Task 6: Navigation polish (compose grouping, filters, mouse)

**Files:** Modify `src/ui/table.rs`, `src/ui/overlays/filter.rs`, `src/app/update/containers.rs`.
- [x] Step 1: Tests `compose_project_groups_and_sorts_within_group`, `collapse_hides_group_members`,
      `filter_menu_applies_multiple_criteria`, `mouse_click_selects_row` (synthetic `MouseEvent`), `escape_clears_filter_before_leaving`.
- [x] Step 2: Run — expect failure.
- [x] Step 3: Implement; mouse is opt-in via `--mouse` and never required.
- [x] Step 4: Run — expect pass; snapshot the filtered table.
- [x] Step 5: Commit.

### Task 7: Log flood and rapid-switch stress (scripted)

**Files:** Test `tests/logs_stream.rs` (extend).
- [x] Step 1: Tests `flood_keeps_line_count_and_bytes_under_caps` (10 000 lines), `rapid_switching_leaves_no_running_streams` (100 switches), `dropped_counter_increases_when_channel_is_full`.
- [x] Step 2: Run — expect failure.
- [x] Step 3: Fix findings (usually: cap checks after batch, not per line).
- [x] Step 4: Run — expect pass.
- [x] Step 5: Commit.

## 9. Architecture decisions

- Sanitize at ingest **and** reuse at render: the store holds clean text, but the
  render path is idempotent hygiene against future untrusted fields.
- One stream per focused container (+ pinned list later): N streams for N containers
  would multiply sockets and decoders for logs nobody is reading.
- Generation counter instead of comparing epochs alone: two switches within one
  epoch must also be discriminated.
- Config resolved to a plain `Config` struct before any task starts: no config reads
  in the loop.
- Search is substring, not regex: predictable performance on hostile input, no
  backtracking risk, no dependency.

## 10. Data structures and interfaces

`LogLine`, `LogBatch { key, lines: Vec<LogLine>, dropped: u32 }`, `LogStore`,
`StreamKey`, `Config`, `DiagConfig { enabled_rules, thresholds }`,
`RecordConfig { default_duration, max_bytes, stats_every, include_logs }`.

## 11. Testing requirements

Sanitizer corpus ≥ 11 cases including 1 MiB input; store caps; stream lifecycle;
config precedence matrix; UI buffer assertions including "no `\x1b` in buffer".

## 12. Performance requirements

- Sanitizer > 50 MiB/s on 200-byte lines (bench in Phase 09; the linear test guards regressions).
- Log panel render ≤ 3 ms at 120×30 with 500 lines.
- No per-frame filtering/allocation (visible indices precomputed on change).

## 13. Security considerations

Escape-sequence stripping (primary control), line truncation, no raw-log escape
hatch, `0600` not relevant here, config file size cap, no secret logging from our
own `tracing` output.

## 14. Validation commands

> **Execution note (Phase 04, this branch):** all tasks and acceptance
> criteria are implemented and verified by `cargo test --locked`
> (297 passed, 1 ignored) and `cargo check --locked --all-targets` under
> `-D warnings`, plus release-build and PTY smokes — see `PROGRESS.md`.
> `cargo fmt --check`, `cargo clippy`, `cargo audit`, and `cargo deny`
> were **not** executable in the sandbox (binaries absent; registry
> restricted to a local mirror + vendored sources) and must be run with
> a full toolchain before merge. Commit-step granularity was collapsed
> into the single phase commit `feat: implement secure container logs and configuration`.

```console
cargo fmt --all -- --check && cargo check --locked --all-targets \
  && cargo clippy --locked --all-targets -- -D warnings \
  && cargo test --locked && cargo build --locked --release
./target/release/dockpulse monitor    # manual: logs of a chatty container, search, pause, switch
printf 'x %.0s' {1..5000} > /tmp/hostile; # (manual) container printing OSC 52 sequence
```

## 15. Acceptance criteria

- [x] Live logs for the selected container, stdout+stderr distinguishable
- [x] Pause/resume, scroll, wrap toggle, substring search with next/prev
- [x] Caps enforced in both dimensions; `decode_errors` and `dropped` visible
- [x] Switching containers cancels the old stream; no mixing
- [x] Hostile escape sequences never reach the terminal
- [x] Config precedence verified by tests; unknown keys are errors
- [x] Mouse works when enabled and is irrelevant when not

## 16. Definition of done

Tasks checked; sanitizer corpus committed; config documented in README with an
example file; `PROGRESS.md` updated (including measured sanitizer throughput if run).

## 17. Risks and mitigation

| Risk | Mitigation |
|------|-----------|
| Sanitizer misses an escape form | corpus + `no_ansi_reaches_the_buffer` + `--ascii`; documented residual risks (bidi/homoglyphs) |
| Stream leaks on rapid switching | token + join with 250 ms deadline + 100-switch test |
| Config surprises (silent defaults) | `deny_unknown_fields`, warnings list printed at startup with `--verbose` |
| Log panel cost at high line rates | caps + precomputed indices + batched updates |
| Terminal encoding differences | `--ascii`, lossy UTF-8, explicit replacement counting |

## 18. Estimated development effort

6 engineer-days (sanitizer 1, store/stream 2, UI 1, config 1.5, polish/tests 0.5).

## 19. Exit criteria

Logs and configuration complete and tested; Phase 05 can consume log context for
diagnostics evidence.

## 20. Next phase dependencies

Phase 05 needs: lifecycle events (Phase 03), metric windows, `LogStore` for evidence
snippets, and `DiagConfig` thresholds from `Config`.
