# ADR-0002: Rust as the primary language

Requested identifier: ADR-001 · Status: **accepted**

## Context

DockPulse is a single-binary, high-frequency, cross-platform terminal monitor
with hard budgets (< 10 MiB binary, < 15 MiB idle RSS, < 1 % idle CPU, < 200 ms
startup) and no runtime, JVM, interpreter, or daemon. Phase 00 already ships a
1 202 760-byte stripped binary `[measured]` using Rust 2024 and MSRV 1.85.

## Problem

Which implementation language can deliver a small static binary, deterministic
memory behaviour, safe concurrency, and first-class terminal/engine libraries
across Windows, Linux, and macOS, with a maintainable single-team codebase?

## Decision

Rust stable, edition 2024, MSRV 1.85, one crate, no `unsafe` in our code
(`#![forbid(unsafe_code)]`).

## Alternatives

| Alternative | Why not |
|-------------|---------|
| Go | Excellent single-binary story and `docker/docker` client, but GC pauses/memory floor are harder to bound tightly, and terminal libraries (tview/bubbletea) allocate more per frame. `ctop`/`lazydocker` are Go — they work, but "under 15 MiB RSS with 100 containers" is a tighter ask in Go. |
| C/C++ | Full control, but memory safety, cross-platform build complexity, and JSON/async ergonomics cost more engineer time than they save bytes (`btop` is C++). |
| Zig | Promising, but ecosystem maturity for Docker clients and TUI widgets is far behind; MSRV-style stability guarantees are weaker. |
| Python/Node | Fails the startup, memory, and single-binary targets outright (Glances is Python and needs an interpreter). |

## Advantages

- No GC: memory is the sum of declared caps, which makes the memory budget
  auditable.
- `Result`/`Option` force engine failures and missing metrics to be handled.
- One toolchain produces Windows/macOS/Linux binaries; no cross-compilation
  service needed.
- Strong candidate libraries for every layer (Ratatui, Bollard, sysinfo, Clap).

## Disadvantages

- Compile times grow with dependency count (mitigated by feature discipline; see
  [ADR-0011](0011-performance-optimization.md)).
- `async` + lifetimes raise the floor for contributors; mitigated by keeping the
  task count small and state single-owner.
- Binary size grows quickly with dependencies; every dependency needs a size
  justification (Technology Evaluation).

## Consequences

- MSRV is a tested promise, not a suggestion: CI builds on 1.85.
- Edition 2024 idioms (let-chains, `gen` keyword avoidance) are allowed.
- No `unsafe` escape hatches; if one is ever needed it requires a new ADR.

## Validation

- Phase 00 `[verified]`: builds on 1.85, passes fmt/check/clippy/test/build.
- Phase 09: measure binary size, RSS, and startup against budgets; revisit only
  if Rust-specific overhead (not the dependency set) is the cause of a miss.
