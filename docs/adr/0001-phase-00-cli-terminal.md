# ADR 0001: Phase 00 CLI and terminal lifecycle

Status: accepted; Phase 00 executable verification is recorded in
`PROGRESS.md`.

## Decision

Use one `dockpulse` Cargo package with Rust edition 2024 and MSRV 1.85. Clap
provides `monitor` and `demo`; no subcommand selects `monitor`. The generated
help subcommand is disabled so the phase exposes only the requested commands,
plus `--help` and `--version`.

Pinned dependencies are Clap 4.5.23, Crossterm 0.28.1, and Ratatui 0.29.0 with
its `crossterm` feature and default features disabled. These choices were
checked against the upstream manifests and source: Ratatui 0.29.0 declares
Crossterm 0.28.1 for its backend, and the inspected Ratatui APIs include
`CrosstermBackend::new`, `Terminal::new`, `Terminal::draw`, and `Frame::area`.
Crossterm 0.28.1 provides the inspected key-event and polling APIs. Clap 4.5.23
provides derived subcommands and `disable_help_subcommand`. Unix also uses the
already-locked signal-hook 0.3.18 flag API for SIGINT; it is a target-specific
dependency, while Windows retains Crossterm key-event handling.

The release profile explicitly uses `panic = "unwind"` so the session can catch
an unwinding panic and restore the terminal. Symbols are stripped for the
initial size-conscious binary; this does not change unwinding behavior.

## Terminal contract

Setup is raw mode, alternate screen, then hidden cursor. Cleanup attempts the
reverse order: show cursor, leave alternate screen, disable raw mode. Attempted
setup steps are tracked because an operation can fail after changing terminal
state. Cleanup continues after an individual failure and reports the errors
after the UI has been left.

A small `TerminalOps` trait keeps this lifecycle testable with a fake terminal.
The application catches UI unwinding while the guard is alive, and temporarily
suppresses the panic hook so diagnostics cannot overwrite the alternate screen.
Normal returns, setup errors, quit keys, Unix SIGINT, and caught panics all pass
through the same guard cleanup path. The SIGINT handler only sets an atomic
flag; interrupted input polls re-enter the same quit path. Errors are printed
only after cleanup.

## Consequences

The first screen is static and event-driven; no collector or real workload is
contacted in this phase. Crossterm supplies the portable Windows/Linux/macOS
terminal operations, while Rust's `IsTerminal` guard keeps redirected help and
version output independent of terminal detection.
