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
