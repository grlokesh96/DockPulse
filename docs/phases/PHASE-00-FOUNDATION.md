# Phase 00 — Project Foundation and Rust Setup Implementation Plan

> **For agentic workers:** this phase is **complete**. Use this document as the
> as-built record and as the regression contract for later phases. Steps are
> checkboxed; everything below marked `[verified]` was executed and recorded in
> [PROGRESS.md](../../PROGRESS.md).

**Goal:** a single Rust 2024 binary that parses `monitor`/`demo`, enters and always
restores the terminal, and prints an actionable error when interactive mode is
impossible.

**Architecture:** one crate, thin `main`, four modules (`cli`, `app`, `terminal`,
`error`), a `TerminalOps` trait for testability, and a guard that reverses every
attempted setup step.

**Tech Stack:** Rust 1.85 (edition 2024), Clap 4.5.23 (derive), Ratatui 0.29.0
(crossterm only), Crossterm 0.28.1, signal-hook 0.3.18 (Unix only).

**Spec:** [SYSTEM-ARCHITECTURE §4, §7](../architecture/SYSTEM-ARCHITECTURE.md) ·
[ADR-0001](../adr/0001-phase-00-cli-terminal.md) ·
[ADR-0002](../adr/0002-rust-primary-language.md) ·
[ADR-0003](../adr/0003-single-binary-architecture.md)

## Global Constraints

- Rust edition 2024, MSRV 1.85; `publish = false`; licence MIT.
- One binary `dockpulse`; `monitor` is the default command; `help` subcommand disabled.
- Interactive commands require a TTY on stdin **and** stdout, else exit **2**.
- `panic = "unwind"`, `strip = true` in `[profile.release]` — never change `panic`.
- Terminal cleanup order: show cursor → leave alternate screen → disable raw mode.
- No network, no Docker, no database, no background process in this phase.
- All gates locked: `fmt --check`, `check --locked --all-targets`,
  `clippy --locked --all-targets -D warnings`, `test --locked`,
  `build --locked --release`.

## Review Focus

The five failure modes a later change is most likely to introduce, each pinned by
a test that already exists:

1. **Terminal left broken after a panic** — alternate screen/raw mode restored
   during unwind (`drop_restores_terminal_during_unwind`, `[verified]`).
2. **Partial setup failure leaks terminal state** — every attempted step reversed
   (`partial_initialization_failure_still_cleans_up`, `[verified]`).
3. **Cleanup stops at the first error** — remaining steps still attempted
   (`cleanup_attempts_remaining_steps_after_an_error`, `[verified]`).
4. **Redirected output hangs waiting for a TTY** — `--help`/`--version` work with
   redirected stdout; TUI commands exit 2 (`help_works_with_redirected_output`,
   `interactive_commands_explain_non_interactive_use`, `[verified]`).
5. **Key repeat/release misread as a quit** — `KeyEventKind::Release` ignored, plain
   `c` does not quit (`release_and_plain_c_do_not_quit`, `[verified]`).

---

## 1. Objective

Deliver the smallest possible runnable, correct skeleton: argument surface,
terminal lifecycle, quit handling, and a mode-labelled screen.

## 2. Business and technical value

Establishes the two hardest-to-retrofit guarantees (terminal restoration, exit-code
contract) and the packaging shape (single binary, locked deps) before any feature
code exists. Cost of changing them later is high; cost now is two days.

## 3. Prerequisites

Stable Rust 1.85+, Cargo, rustfmt, clippy. No Docker.

## 4. Required skills

Rust basics, `Result` error propagation, RAII, terminal basics (raw mode, alternate
screen), Clap derive, Ratatui `Terminal::draw`.

## 5. Dependencies

Clap (derive), Crossterm, Ratatui (crossterm feature, default features off),
signal-hook (Unix). All pinned exactly `[verified: Cargo.toml]`.

## 6. Files created

| File | Purpose |
|------|---------|
| `Cargo.toml`, `Cargo.lock` | package + locked dependency graph |
| `src/main.rs` | argv → mode → TTY guard → `app::run` → exit code |
| `src/cli.rs` | `Cli`, `Commands`, `Mode` + parse tests |
| `src/app.rs` | quit keys, event polling, panic capture, screen text |
| `src/terminal.rs` | `TerminalOps`, `CrosstermTerminal`, `TerminalGuard` + fake-terminal tests |
| `src/error.rs` | `AppError` (context, cleanup chaining, `From<io::Error>`) |
| `tests/cli.rs` | binary-level exit-code and redirect tests |
| `README.md`, `PROGRESS.md`, `.gitignore` | usage + verification record |
| `docs/adr/0001-phase-00-cli-terminal.md` | decision record |

## 7. Files modified

None (initial phase).

## 8. Tasks (as built)

### Task 1: Package and CLI surface `[verified]`

**Files:** Create `Cargo.toml`, `src/main.rs`, `src/cli.rs`; Test inline in `src/cli.rs`.

**Interfaces:**
- Produces: `enum Mode { Monitor, Demo }` with `label()`, `command()`;
  `struct Cli` implementing `clap::Parser`; `Cli::mode() -> Mode`.

- [x] Step 1: Write tests `no_command_defaults_to_monitor`,
      `explicit_modes_are_supported`, `unsupported_commands_are_rejected`.
- [x] Step 2: Run `cargo test cli` — expect failure (types absent).
- [x] Step 3: Implement `Mode`, `Commands`, `Cli` with `version`, `about`,
      `disable_help_subcommand = true`.
- [x] Step 4: Run `cargo test cli` — expect 3 passing.
- [x] Step 5: Commit (`feat: add monitor and demo commands`).

### Task 2: Non-interactive guard `[verified]`

**Files:** Modify `src/main.rs`; Test `tests/cli.rs`.

**Interfaces:** `fn main() -> ExitCode` returns `ExitCode::from(2)` when not a TTY.

- [x] Step 1: Test `interactive_commands_explain_non_interactive_use` asserting
      stderr contains `interactive terminal` and `Run it in a terminal`.
- [x] Step 2: Run it — expect failure.
- [x] Step 3: Guard with `std::io::IsTerminal` before dispatch.
- [x] Step 4: Test passes; `--help`/`--version` still exit 0 when redirected.
- [x] Step 5: Commit.

### Task 3: Terminal guard with reverse cleanup `[verified]`

**Files:** Create `src/terminal.rs`, `src/error.rs`.

**Interfaces:**
- `trait TerminalOps { fn enable_raw_mode(&mut self) -> Result<(), AppError>; … }`
  (six operations: raw mode on/off, alt screen on/off, cursor hide/show)
- `struct TerminalGuard { … }` with `new<T: TerminalOps>(t: T) -> Result<Self, AppError>`
  and `cleanup(&mut self) -> Result<(), AppError>`; `Drop` performs best-effort cleanup.

- [x] Step 1: Tests with `FakeTerminal`: `cleanup_order_is_reverse_of_setup`,
      `partial_initialization_failure_still_cleans_up`,
      `failed_cursor_setup_restores_all_attempted_state`,
      `cleanup_attempts_remaining_steps_after_an_error`,
      `drop_restores_terminal_during_unwind`.
- [x] Step 2: Run `cargo test terminal` — expect failure.
- [x] Step 3: Implement attempted-step tracking (bitmask) + reverse cleanup + error
      chaining via `AppError::with_cleanup`.
- [x] Step 4: Run — expect 5 passing.
- [x] Step 5: Commit.

### Task 4: Event loop, quit keys, panic capture `[verified]`

**Files:** Modify `src/app.rs`.

**Interfaces:** `pub fn run(mode: Mode) -> Result<(), AppError>`; internal
`should_quit(KeyEvent) -> bool`; `screen_text(Mode) -> String`.

- [x] Step 1: Tests `quit_keys_are_recognised`, `release_and_plain_c_do_not_quit`,
      `screen_identifies_the_active_mode`.
- [x] Step 2: Run — expect failure.
- [x] Step 3: Implement `poll_events` (100 ms timeout, interrupt-aware), `render`
      (Paragraph in a bordered Block), `panic::catch_unwind` inside the guard scope
      with the hook suppressed while the alt screen is active.
- [x] Step 4: Run — expect 3 passing; total 11 unit tests.
- [x] Step 5: Commit.

### Task 5: Verification record `[verified]`

**Files:** Create `PROGRESS.md`, update `README.md`, create `docs/adr/0001-…`.

- [x] Step 1: Run the five gates and record exact results.
- [x] Step 2: Run a pseudo-terminal smoke test at 80×24 for `q`, `Esc`, `Ctrl+C`,
      and an external `SIGINT`; verify cursor/attributes restored.
- [x] Step 3: Record the measured stripped binary size (1 202 760 B).
- [x] Step 4: Note limitations explicitly (no collectors, Windows/macOS unverified,
      RSS/CPU/latency unmeasured).
- [x] Step 5: Commit + merge.

## 9. Architecture decisions

- One crate, `main` thin, logic in modules ([ADR-0003](../adr/0003-single-binary-architecture.md)).
- `TerminalOps` seam rather than direct Crossterm calls in the guard.
- Suppress the panic hook during the session and print the message after cleanup.
- `signal-hook` only on Unix, flag-based, re-entering the normal poll path.
- `disable_help_subcommand` so only the two supported commands (plus `--help`) exist.

## 10. Data structures and interfaces

```rust
pub enum Mode { Monitor, Demo }
pub struct Cli { command: Option<Commands> }
pub struct AppError(String);                  // Display + Error + From<io::Error>
pub trait TerminalOps { /* 6 fallible operations */ }
pub struct TerminalGuard { /* attempted-step bitmask */ }
```

## 11. Testing requirements

11 unit + 4 integration tests, all passing `[verified]`. Fake-terminal coverage of
ordering, partial failure, failure-during-cleanup, and unwind. Binary-level tests
for redirect behaviour and exit codes.

## 12. Performance requirements

Only binary size measured: 1 202 760 B `[measured]`. RSS/CPU/startup/latency
explicitly **unmeasured** — they are Phase 09 gates.

## 13. Security considerations

No socket, no file writes, no privilege use. `IsTerminal` prevents drawing into a
pipe. Panic messages never printed inside the alternate screen.

## 14. Validation commands

```console
cargo fmt --all -- --check
cargo check --locked --all-targets
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
cargo build --locked --release
```

## 15. Acceptance criteria

- [x] `dockpulse`, `dockpulse monitor`, `dockpulse demo` display the mode screen
- [x] `q`, `Esc`, `Ctrl+C`, external SIGINT exit 0 with a restored terminal
- [x] Redirected TUI commands exit 2 with guidance; `--help`/`--version` exit 0
- [x] Unknown flag/command exits 2
- [x] Panic during the session restores the terminal
- [x] All five gates pass with `--locked`

## 16. Definition of done

Complete: code, tests, README, PROGRESS, ADR, gates, and a measured binary size.

## 17. Risks and mitigation

| Risk | Mitigation (status) |
|------|--------------------|
| Registry unavailable in sandbox | Locked deps assembled from GitHub sources; no vendor config committed `[verified: PROGRESS]` |
| Windows console differences | Crossterm + `IsTerminal`; native verification deferred and labelled |
| Panic hook hiding real errors | Message reprinted after cleanup, with the payload text |

## 18. Estimated development effort

2 engineer-days (actual delivery included a sandbox-specific build workaround, not
representative of normal development time).

## 19. Exit criteria

Met: runnable binary, verified terminal lifecycle, locked gates, documented gaps.

## 20. Next phase dependencies

Phase 01 consumes `cli::Mode`, `terminal::TerminalGuard`, `error::AppError`, and the
`TerminalOps` test seam. It must **not** weaken any guarantee in Review Focus.
