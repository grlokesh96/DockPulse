# DockPulse progress

## Phase 00 — Create the smallest runnable app

Status: **complete** on Linux x86_64. Native Windows and macOS runs remain
unverified.

Files:

- `Cargo.toml`, `Cargo.lock`
- `src/main.rs`, `src/cli.rs`, `src/app.rs`, `src/terminal.rs`, `src/error.rs`
- `tests/cli.rs`
- `README.md`, `.gitignore`, `PROGRESS.md`
- `docs/adr/0001-phase-00-cli-terminal.md`

Implemented:

- One Rust 2024 binary package, `dockpulse`, with stable Rust 1.85+ MSRV.
- Default `monitor`, explicit `monitor` and `demo`, Clap help/version, and
  unknown-command/flag rejection.
- Actionable errors for interactive commands without an interactive stdin and
  stdout; redirected help and version remain available.
- Minimal mode-labelled Ratatui screen and `q`/`Esc`/`Ctrl+C` quit handling,
  plus Unix SIGINT flag handling for externally delivered interrupts.
- Reverse-order terminal cleanup on normal return, partial setup failure,
  errors, and unwinding, with fake-terminal ordering/failure tests.
- Unwind-capable, stripped release profile and deterministic offline demo text.

Verification environment:

- Stable Rust/Cargo 1.85.0 on Linux x86_64.
- Direct crates.io archive downloads were unavailable in the sandbox. The
  checks used a temporary `/tmp` directory source containing the locked crate
  versions, assembled from permitted GitHub sources. No vendor directory or
  Cargo source-replacement configuration was added to the repository.
- `Cargo.lock` was generated through Cargo's Git index protocol and accepted by
  stable Cargo in all `--locked` checks below.

Commands and results:

- `cargo fmt --all -- --check` — passed.
- `cargo check --locked --all-targets` — passed.
- `cargo clippy --locked --all-targets -- -D warnings` — passed.
- `cargo test --locked` — passed: 11 unit tests and 4 integration tests (15
  total), including injected setup failure, cleanup ordering, and unwinding.
- `cargo build --locked --release` — passed.
- Redirected CLI smoke — `--help` and `--version` exited 0; an unknown flag
  exited 2; redirected `monitor` and `demo` exited 2 with actionable terminal
  guidance.
- Fake-terminal tests — partial initialization failure and reverse cleanup
  ordering passed; cleanup continues after an injected cleanup error.
- Real pseudo-terminal smoke (80×24) — `monitor` quit with `q`, `demo` quit with
  `Esc`, and `monitor` quit with `Ctrl+C`; all exited 0, displayed the active
  mode, left the alternate screen, showed the cursor, and restored the original
  terminal attributes. An externally delivered Unix SIGINT also exited 0 with
  the same cleanup checks passing.
- Initial stripped release binary size — **1,202,760 bytes (about 1.15 MiB)**;
  `readelf` found no `.symtab` section.

Limitations and unmeasured stretch goals:

- No collectors, Docker/Podman integration, incident replay, or real workload
  mutations are included in Phase 00.
- Native Windows 11 and macOS terminal behavior is unverified; Crossterm and
  Rust `IsTerminal` are used for portability.
- Resident memory, CPU use, time to first usable frame, and p95 input latency
  were not measured in this phase. Only the release binary size target was
  measured; it is below the 10 MiB stretch goal.

Next phase:

Phase 01 has not been started. When continuing, rerun the standard checks with
normal registry access and available native platforms, then add the next scoped
collector/state work without changing the Phase 00 terminal guarantees.
