# DockPulse progress

Single source of truth for what is actually built, verified, and still open. Labels:
`[verified]` = executed here, `[measured]` = a number from a real run,
`[estimate]` = arithmetic/judgement, `planned` = designed, not built.

---

## Planning — architecture and implementation plan

Status: **complete** on 2026-12-26. No application code was written, no dependency
was added, no build was run (planning mode).

Created:

- `MASTER-PLAN.md`, `ROADMAP.md`, this file, `AGENTS.md`
- `docs/architecture/`: SYSTEM-ARCHITECTURE, MODULE-DESIGN, DATA-FLOW,
  MEMORY-MANAGEMENT, CONCURRENCY-MODEL, TERMINAL-UI-DESIGN, INCIDENT-REPLAY,
  SECURITY-ARCHITECTURE
- `docs/planning/`: PRODUCT-REQUIREMENTS, TECHNOLOGY-EVALUATION,
  IMPLEMENTATION-ROADMAP, PERFORMANCE-BUDGET, TESTING-STRATEGY, RISK-ASSESSMENT,
  COMPATIBILITY-MATRIX
- `docs/adr/`: index + ADR-0002 … ADR-0013 (requested ADR-001 … ADR-012);
  ADR-0001 unchanged
- `docs/phases/`: PHASE-00 … PHASE-10

Method notes:

- The `writing-plans` skill (`obra/superpowers`, `skills/writing-plans/SKILL.md`) was
  read before writing. Its default save path (`docs/superpowers/plans/`) was
  overridden by the requested documentation tree; phase plans live in `docs/phases/`.
- Upstream versions/features were checked against GitHub on 2026-12-26 because
  crates.io was unreachable from the planning sandbox. **No version in this
  documentation is a resolved lockfile entry** — Phase 01 Task 1 must verify with
  Cargo before anything is added.
- No benchmark was run. The only measured number in the repository remains the Phase
  00 binary size.

---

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

---

## Phase status board

| Phase | Status | Evidence / blocker |
|-------|--------|--------------------|
| 00 Foundation | **complete** | gates + pty smoke + 1.15 MiB binary |
| 01 Dashboard + demo | planned | needs registry access check (Task 1) |
| 02 Host metrics | planned | depends on 01 |
| 03 Docker | planned | depends on 02 |
| 04 Logs + config | planned | depends on 03 |
| 05 Diagnostics | planned | depends on 02/03/04 |
| 06 Record/replay | planned | depends on 05; schema `/1` freezes at its DoD |
| 07 Automation | planned | depends on 06 |
| 08 Podman + actions | planned | depends on 03/07 |
| 09 Performance | planned | depends on 02–07 |
| 10 Release | planned | depends on all |

## Verified capability matrix (repository-level)

| Capability | Status |
|-----------|--------|
| `monitor` / `demo` commands, default command | verified |
| `--help` / `--version` with redirected output | verified |
| Non-TTY guard → exit 2 with guidance | verified |
| Terminal restore: normal, error, Ctrl+C, SIGINT, panic | verified (Linux x86_64) |
| Reverse cleanup after partial failure | verified (fake terminal) |
| Release profile `panic=unwind`, `strip=true` | verified |
| Binary size < 10 MiB | measured 1.15 MiB |
| Host metrics, containers, logs, diagnostics, replay | planned |
| Windows 11 / macOS behaviour | unverified |
| RSS, idle CPU, startup, input latency | unmeasured |

## Next actions (require explicit instruction)

1. Confirm registry access and toolchain (`rustc`, `cargo`, `cargo add --dry-run`).
2. Phase 01 Task 1: Ratatui/Crossterm version spike and library-target refactor.
3. Then Phase 01 tasks 2–8 in order, updating this file at each phase exit.
