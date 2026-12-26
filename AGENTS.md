# AGENTS.md — working rules for AI coding agents

This file is the entry contract for any agent (or human) changing this repository.
It is deliberately short; the detail lives in the plan.

## Read order

1. This file.
2. [MASTER-PLAN.md](MASTER-PLAN.md) — where we are and what exists.
3. The phase document for the phase you are working in
   ([docs/phases/](docs/phases/)) — it contains the tasks, tests, and exit criteria.
4. The architecture documents for the modules you touch
   ([docs/architecture/](docs/architecture/), especially
   [MODULE-DESIGN.md](docs/architecture/MODULE-DESIGN.md)).
5. [PROGRESS.md](PROGRESS.md) — what is verified and what is *not*.

Do not start a phase that the user has not explicitly authorised. Phase 00 is
complete; Phases 01–10 are planned only.

## Gates (every change)

```console
cargo fmt --all -- --check
cargo check --locked --all-targets
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
cargo build --locked --release
```

From Phase 03 onward also: `cargo audit --deny warnings` and `cargo deny check`.

Never commit with a red gate. Never use `--allow-dirty`, `--no-verify`, or
`cargo add` without recording the resolved version in the PR/commit message.

## Hard invariants (do not break, even if a test passes)

1. **One owner of state.** `AppState` is mutated only by the main event loop via
   `update()`. No `Mutex`, `RwLock`, `Rc<RefCell<..>>` for application state.
2. **`update()` does no I/O and never awaits.** Effects are returned, not performed.
3. **Every buffer is capped** and the cap has a test. Producers use `try_send`.
4. **The terminal is an untrusted output sink.** Any externally sourced string
   passes `logs::sanitize` before it reaches a `Span`/`Text`.
5. **`panic = "unwind"` stays.** Terminal restoration on panic is a product
   guarantee; `panic = "abort"` is forbidden.
6. **Read-only by default.** No mutating Docker/Podman call may be reachable without
   `--allow-actions` plus a confirmation plus state re-validation. Never add
   delete/prune/kill/exec/cp/build/pull.
7. **Bollard types never leave `engine/docker.rs`.** Engine errors cross as
   `EngineError`.
8. **Replay constructs no engine and reads no wall clock** — only `ManualClock`.
9. **No `unsafe`** (`#![forbid(unsafe_code)]` from Phase 01).
10. **New dependencies require** a ten-field evaluation added to
    [TECHNOLOGY-EVALUATION.md](docs/planning/TECHNOLOGY-EVALUATION.md) and the
    smallest possible feature set.

## Working method (per task)

1. Read the task's **Files** and **Interfaces** blocks. Those are the decisions; you
   write the bodies.
2. Write the failing test named in the task, run it, see it fail for the right reason.
3. Implement the minimum to pass; re-run.
4. Run the gates.
5. Commit with a message naming the behaviour, not the file.
6. Tick the checkbox in the phase document **and** update `PROGRESS.md` if the
   phase's state changed.

## Documentation rules

- Never claim a measurement you did not run. Use `[measured]`, `[verified]`,
  `[estimate]`, `[assumption]`, `[planned]` exactly as the plan does.
- Never compare performance against another tool. We have not measured them.
- Update the compatibility matrix only for rows you actually exercised.
- Prefer editing an existing document over creating a near-duplicate.

## Repository hygiene

- One package, one binary, one library target. No new crates in a workspace without
  an ADR.
- Tests must not require a Docker daemon, a TTY, or real sleeps. Use the existing
  seams: `TerminalOps`, `Clock`, `Engine`/`MockEngine`, `HostSource`, `EventSink`.
- Fixtures stay small (< 50 KiB) and contain no host names, secrets, or real IPs.
- Keep generated artefacts (bench output, soak CSVs, recordings) out of Git unless
  the phase explicitly commits a fixture.
