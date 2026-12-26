# ADR-0003: Single-binary architecture

Requested identifier: ADR-002 · Status: **accepted** (size validated in Phase 09)

## Context

Users install tools on servers and dev machines, often in containers, often with
restricted package availability. Phase 00 already delivers one `dockpulse`
executable `[verified]`.

## Problem

Should DockPulse be one binary with subcommands, or separate binaries
(`dockpulse-monitor`, `dockpulse-record`, `dockpulse-replay`, a daemon, a CLI)?

## Decision

**One package, one binary, one library target.** Commands are subcommands of the
same executable: `monitor` (default), `demo`, `record`, `replay`, `check`,
`report`. A thin `src/main.rs` maps argv → `Command` → exit code; all logic lives
in the library target so tests and benchmarks can exercise it.

## Alternatives

| Alternative | Why not |
|-------------|---------|
| One binary per command | Duplicated startup, duplicated dependency graph on disk, confusing install docs, and no shared code reuse without a shared crate anyway. |
| A long-running daemon + thin client | Violates "no background daemon requirement"; doubles the process/RSS budget; adds IPC and lifecycle complexity. |
| A single binary that forks into a background recorder | Same daemon problem; also complicates signal handling and terminal restoration. |

## Advantages

- One download, one entry in `PATH`, one version to report, one SBOM.
- `replay`/`report`/`check` share the same parser and schema code, so a format
  change cannot drift between commands.
- Code-splitting is by process behaviour, not by binary: `monitor` never
  constructs the replay reader, and `replay` never constructs an engine.

## Disadvantages

- The binary contains code a given run does not use (dead-code elimination only
  removes what is unreachable in the *whole* program, and both paths are
  reachable via subcommands). Estimated cost: a few hundred KiB `[estimate]`.
- `cargo bench`/integration tests require the library target, so `main.rs` must
  stay thin (a review rule).

## Consequences

- The lib target is the public-ish surface for tests; `pub(crate)` is preferred
  where possible.
- Startup cost must not include parsing config for commands that do not need it.

## Validation

- Phase 00 `[measured]`: 1 202 760 bytes, stripped, no `.symtab`.
- Phase 03 (post-Docker): binary ≤ 6 MiB stripped `[target]`.
- Phase 09 (final): binary ≤ 10 MiB stripped with `strip = true`, `opt-level = "s"`
  or `3` per the optimisation experiment.
