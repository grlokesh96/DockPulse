# DockPulse
Your containers. Your terminal. Complete visibility.

## Phase 00 quick start

DockPulse Phase 00 is a minimal Rust 2024 binary. It does not connect to Docker,
Podman, a database, or a network service yet.

Prerequisites: stable Rust 1.85 or newer (the first stable release with Rust 2024
support), plus Cargo and rustfmt/clippy for the checks below.

```sh
cargo build --locked --release
```

Run the interactive monitor (the default when no subcommand is supplied):

```sh
./target/release/dockpulse
# or explicitly:
./target/release/dockpulse monitor
```

Run the deterministic, offline demo:

```sh
./target/release/dockpulse demo
```

On Windows, the corresponding executable is `target\release\dockpulse.exe`.
Both interactive modes require stdin and stdout to be a terminal. Press `q`,
`Esc`, or `Ctrl+C` to quit. Help and version do not require a terminal and can
be redirected:

```sh
./target/release/dockpulse --help
./target/release/dockpulse --version
```

If an interactive command is run with redirected stdin or stdout, DockPulse
prints an actionable error instead of attempting to draw a UI.

## Checks

From the package root:

```sh
cargo fmt --all -- --check
cargo check --locked --all-targets
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
cargo build --locked --release
```

See [PROGRESS.md](PROGRESS.md) for the current verification status and
[ADR 0001](docs/adr/0001-phase-00-cli-terminal.md) for dependency and terminal
lifecycle decisions.

## Phase 00 scope

The screen only identifies the active mode and quit keys. Collectors, workload
integration, incident replay, bounded metric channels, and performance
measurements belong to later phases. No real workload mutations are performed.

## Documentation

The architecture and phase-by-phase implementation plan are complete; no phase
after 00 has been implemented yet.

| Start here | Contents |
|------------|----------|
| [MASTER-PLAN.md](MASTER-PLAN.md) | Executive summary, architecture, stack, roadmap, risks, readiness checklist |
| [ROADMAP.md](ROADMAP.md) | Milestones, version plan, capability status board |
| [PROGRESS.md](PROGRESS.md) | What is actually verified — and what is not |
| [docs/architecture/](docs/architecture/) | System, modules, data flow, memory, concurrency, TUI, incident replay, security |
| [docs/planning/](docs/planning/) | Requirements, technology evaluation, roadmap, performance budget, testing, risks, compatibility |
| [docs/adr/](docs/adr/README.md) | Architecture decision records (0001…0013) |
| [docs/phases/](docs/phases/) | Phase 00 (done) through Phase 10, with tasks and acceptance criteria |
| [AGENTS.md](AGENTS.md) | Invariants and working rules for anyone changing the code |

Performance figures in the planning documents are targets with stated measurement
methodology. The only measured value so far is this phase's release binary size
(about 1.15 MiB); resident memory, CPU, startup, and input latency are unmeasured.
