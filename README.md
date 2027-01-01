# DockPulse
Your containers. Your terminal. Complete visibility.

## Quick start

DockPulse is a Rust 2024 terminal monitor. As of Phase 05, `monitor` shows
real host metrics (CPU, memory, swap, disks, network) sampled in the
background via `sysinfo`, plus live Docker containers (state, health, CPU,
memory, network and block-I/O rates, lifecycle events) collected read-only
over the local socket or TCP. The engine endpoint comes from `--docker-host`,
then `$DOCKER_HOST`, then the platform socket (`/var/run/docker.sock` or the
Windows named pipe); connection state, backoff and stale data are shown in
the UI. Sampling interval defaults to 1 s and can be set with `--refresh-ms`
(minimum 250).

Pressing `l` opens the logs panel: one bounded, sanitized stream for the
focused container (stdout/stderr distinguished by glyph, substring search
with `n`/`N`, freeze with `Space`, wrap with `w`, timestamps with `T`, pin
with `p`). Switching containers cancels the old stream — generation-tagged
batches can never interleave. The containers table groups rows by Compose
project (`[`/`]` jump between groups, `z` collapses), and `f` opens a filter
menu (hide-stopped + lifecycle state; Esc always clears the filter before
quitting). `--mouse` optionally enables click-to-select and wheel scrolling.
See [Configuration](#configuration) for the config file system.

Pressing `d` opens the diagnostics panel: evidence-based findings from ten
fixed rules (D001–D010 — CPU saturation, memory pressure, suspected leaks,
OOM kills, restart storms, unhealthy containers, unexpected exits, disk
pressure, and opt-in underutilisation). Each finding shows its rule id,
severity glyph (also in no-color mode), subject, observed-vs-suspected
label, and bounded evidence; `E` expands the investigation hint. `i` opens
the incident timeline, where resolved findings remain. Diagnostics are
strictly observational — nothing is restarted, executed, or claimed as a
proven cause (exit 137 alone is never reported as a confirmed OOM kill).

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

Record a live incident to a bounded
[`dockpulse.record/1`](docs/architecture/INCIDENT-REPLAY.md) JSON Lines file
(owner-only, `0600` on Unix) and replay it fully offline — no daemon,
socket, collector, or network is involved, and nothing in the file is
trusted until validated:

```sh
# record for at most 10 minutes (Ctrl+C stops sooner, cleanly):
./target/release/dockpulse record --duration 10m --output incident.jsonl
# replay with playback controls (Space, Left/Right, ,/. speed, t scrubber):
./target/release/dockpulse replay incident.jsonl
# dump the embedded demo scenario as a recording (byte-identical):
./target/release/dockpulse demo --record demo.jsonl
```

Recordings exclude environment variables, commands, log text, hostnames,
and image digests by default (`--include-logs` opts log lines in). Replay
runs through the same reducer as live mode on a `ManualClock`, supports
seeking with identical state to linear playback, and flags truncated or
gapped files in the header. See
[INCIDENT-REPLAY](docs/architecture/INCIDENT-REPLAY.md) for the frozen
schema.

On Windows, the corresponding executable is `target\release\dockpulse.exe`.

## Configuration

Settings resolve once at startup, highest precedence first: command-line
flags, `DOCKPULSE_*` environment variables, `./dockpulse.toml` (project),
the user config (`$XDG_CONFIG_HOME/dockpulse/config.toml`, or
`%APPDATA%\dockpulse\config.toml` on Windows), then built-in defaults.

Example `dockpulse.toml`:

```toml
refresh_ms = 1000          # sampling interval, clamped to 250..=60000
history_samples = 60       # sparkline history, clamped to 10..=600
theme = "auto"             # auto | dark | light | none
ascii = false
alt_screen = true
mouse = false
# host = "unix:///var/run/docker.sock"
log_tail = 200             # lines fetched per stream, clamped to 0..=10000

[logs]                     # retention caps (defaults shown)
max_lines = 500
max_bytes = 524288
max_line_bytes = 4096

[diag]                     # diagnostics (defaults shown)
enabled = true
# enabled_rules = ["D001", "D004"]   # empty = all enabled except opt-in D010
eval_interval_ms = 5000    # clamped to 1000..=60000
cpu_saturation_pct = 90.0  # D001/D002 breach threshold, clamped to 0..=100
cpu_recovery_pct = 70.0    # D001/D002 recovery threshold
leak_growth_pct = 25.0     # D004 growth over the 300 s window, clamped to 0..=1000
underutilized_cpu_pct = 5.0   # D010 ceilings (D010 is opt-in)
underutilized_mem_pct = 10.0
trackers_max = 512         # hard cap on diagnostic trackers
timeline_max = 500         # incident-timeline retention
```

Environment variables: `DOCKPULSE_HOST`, `DOCKPULSE_REFRESH` (ms),
`DOCKPULSE_THEME`, `DOCKPULSE_LOG` (recording opt-in),
`DOCKPULSE_DIAG_ENABLED`, `DOCKPULSE_DIAG_RULES` (comma-separated rule ids).
`NO_COLOR` and `TERM=dumb` force the no-color theme. Flags include
`--config <path>` (required to exist), `--log-tail`, and `--mouse`.

Error contract: unknown keys in any file are a startup error naming the
key; files are capped at 1 MiB; a missing discovered file is fine, but a
malformed or unreadable one is not. Out-of-range values are clamped with a
warning printed to stderr. Invalid environment values exit with code 2
naming the variable — values are never printed.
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

## Current scope

Phases 00–05: terminal lifecycle, the interactive dashboard with the offline
demo, real host resource monitoring, read-only Docker engine monitoring,
secure bounded container logs, the TOML+env configuration system, and
evidence-based diagnostics (D001–D010). Unsupported metrics render as `-`,
never as fabricated zeros. Recording belongs to a later phase. No workload
mutations are performed.

## Documentation

The architecture and phase-by-phase implementation plan are complete; phases
00–05 are implemented (see `PROGRESS.md` for what is verified per platform).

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
methodology. Measured so far: release binary size and host-refresh cost (see
`PROGRESS.md`); resident memory, idle CPU, startup, and input latency are
unmeasured.
