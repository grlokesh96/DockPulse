# DockPulse implementation skill

For agents implementing a phase (see `AGENTS.md` for the hard invariants).

1. Read the phase document's **Files**/**Interfaces** blocks — they are
   the decisions; write only the bodies.
2. Write the failing test named in the task; run it and see the right
   failure. Tests must not need a Docker daemon, a TTY, or real sleeps —
   use `TerminalOps`, `Clock`, `Engine`/`MockEngine`, `HostSource`.
3. Implement the minimum that passes. New dependencies need a ten-field
   evaluation in `docs/planning/TECHNOLOGY-EVALUATION.md` first.
4. Run every gate: `cargo fmt --all -- --check`,
   `cargo check --locked --all-targets`,
   `cargo clippy --locked --all-targets --all-features -- -D warnings`,
   `cargo test --locked`, `cargo build --locked --release`, plus
   `cargo audit --deny warnings` and `cargo deny check`.
5. Update the phase document checkboxes and `PROGRESS.md` with what was
   actually exercised (`[verified]`/`[measured]`/`[planned]`), never a
   claim you did not run.
6. Commit with a message naming the behaviour. Never commit a red gate,
   a secret, or a generated artefact that Git should not track.
