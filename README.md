# DockPulse
Your containers. Your terminal. Complete visibility.

## Quick start

DockPulse is a Rust 2024 terminal monitor. The `monitor` view shows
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

Prerequisites (from source): Rust 1.95 or newer plus Cargo and
rustfmt/clippy for the checks below. The effective MSRV is 1.95 because
the pinned `sysinfo 0.40.5` declares `rust-version = 1.95` (see
`docs/planning/RELEASE-AUDIT.md`). Prebuilt release archives need no Rust.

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
# record for at most 600 seconds (Ctrl+C stops sooner, cleanly):
./target/release/dockpulse record --duration 600 --output incident.jsonl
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

## Installation

### Supported platforms

| Operating system | Architecture | Target triple | Archive | Status |
|---|---|---|---|---|
| Linux | x86_64 | `x86_64-unknown-linux-gnu` | `.tar.gz` | built + tested (CI; local Linux x86_64 verified) |
| Linux | aarch64 | `aarch64-unknown-linux-gnu` | `.tar.gz` | built on a native ARM CI runner; interactive use unverified |
| Windows | x86_64 | `x86_64-pc-windows-msvc` | `.zip` | built + tested in CI; manual terminal checklist unverified |
| macOS | aarch64 | `aarch64-apple-darwin` | `.tar.gz` | built + tested in CI; manual terminal checklist unverified |
| macOS | x86_64 | `x86_64-apple-darwin` | `.tar.gz` | cross-built in CI (not executed); runtime unverified |

musl/static Linux builds, 32-bit targets, and BSDs are unsupported.
See `docs/planning/COMPATIBILITY-MATRIX.md` for per-feature status
(load average is unavailable on Windows; rootless Podman may report no
block-I/O — both render `-`, never a fabricated zero).

### Download and verify

Download `dockpulse-v1.0.0-<target>.tar.gz` (Linux/macOS) or
`dockpulse-v1.0.0-x86_64-pc-windows-msvc.zip` (Windows), plus
`SHA256SUMS` and the CycloneDX SBOM (`dockpulse.cdx.json`), from the
GitHub Release. Verify before installing:

```sh
# Linux / macOS (from the directory containing the downloads):
sha256sum -c SHA256SUMS            # Linux
shasum -a 256 -c SHA256SUMS        # macOS
```

```powershell
# Windows (PowerShell): compare against the SHA256SUMS entry
(Get-FileHash .\dockpulse-v1.0.0-x86_64-pc-windows-msvc.zip -Algorithm SHA256).Hash
```

Inspect the SBOM with any CycloneDX tool, or read it as JSON; it lists
every crate in `Cargo.lock` for this build.

### Install

```sh
tar -xzf dockpulse-v1.0.0-x86_64-unknown-linux-gnu.tar.gz
install -m 0755 dockpulse-v1.0.0-x86_64-unknown-linux-gnu/dockpulse ~/.local/bin/
# then ensure ~/.local/bin is on your PATH
```

On Windows, extract the `.zip` and put `dockpulse.exe` in a directory on
your `PATH` (e.g. `%USERPROFILE%\scoop\shims` if you use Scoop, or any
folder you add via Settings → Environment Variables). On macOS the steps
mirror Linux; there is no `.pkg` installer and no notarisation.

Verify the installation:

```sh
dockpulse --version   # dockpulse 1.0.0
dockpulse --help
```

### Uninstall

Delete the `dockpulse` binary (and `dockpulse.exe` on Windows). DockPulse
installs no services, drivers, or background components; your config
file (`dockpulse.toml`) and recordings are yours to keep or delete.

### Upgrade

No earlier published DockPulse release exists, so v1.0.0 is a clean
install. From v1.0.0 onward: download the new archive, verify its
checksums, and replace the binary in place. Configuration files and
`dockpulse.record/1` recordings are additive-only by design (schema `/1`
is frozen; unknown record kinds are skipped), so existing files carry
over. To roll back, restore the previous binary — no state migration is
performed.

## Automation (CI)

`check` and `report` are headless: no terminal required, no alternate
screen, nothing drawn. Stdout carries only the requested document;
warnings and errors go to stderr. Both work on redirected stdio in CI.

```sh
# Policy-check the live engine for a 30s window (defaults shown):
dockpulse check --fail-on critical --format json > check.json

# Policy-check a recording instead (offline, same rules):
dockpulse check --from incident.jsonl --fail-on any --format json > check.json

# Summarise a recording (JSON / CSV / text):
dockpulse report incident.jsonl --format json > report.json
dockpulse report incident.jsonl --format csv  > report.csv
dockpulse report incident.jsonl --format text --output report.txt
```

`check` exit codes (the whole contract):

| Exit | Meaning |
|------|---------|
| `0` | Evaluated with sufficient evidence; policy passed |
| `1` | Policy violated (a finding at/above the `--fail-on` threshold, or an unhealthy running container for `--fail-on unhealthy`) |
| `2` | Invalid usage/configuration, insufficient evidence (no containers, or no container produced a sample), or an execution error (engine unreachable, unreadable/corrupt recording) |

Execution errors print no stdout document — only a stderr message — so
a broken environment can never look like a policy finding. Insufficient
evidence still renders a document whose `outcome` is
`insufficient_evidence`. `--fail-on` accepts `any` (warning+), `critical`
(default), or `unhealthy`. Live mode samples for `--window` (e.g. `30s`,
`2m`; default 30s) or `--samples N` rounds, with a hard deadline of
max(window, samples × interval) + 2 s. Findings observed at any point
during the window/recording count, including ones that later resolved.

`report --format json` emits the stable `dockpulse.report/1` schema
(sorted keys, deterministic ordering, percentages rounded to 3
decimals, no generated timestamps): `recording`, `host`, `containers`,
`findings` (grouped by rule+subject with peak severity and evidence),
`gaps`, and `completeness` (`complete` | `truncated` | `missing_end`).
`--format csv` is RFC 4180 with `\n` endings: a metrics section
(`container,image,stat,value,unit`; stats `cpu_pct_peak`, `cpu_pct_mean`,
`mem_pct_peak`, `mem_pct_mean`, `samples`, `restarts`, `oom_kills`)
followed by a findings section
(`finding,rule,severity,subject,first_seen_ms,last_seen_ms,evidence`).
CSV cells starting with `=`, `+`, `-`, or `@` are prefixed with `'` so
reports are safe to open in spreadsheets. `restarts` counts `restart`
lifecycle events; `oom_kills` counts OOM episodes (a `die` +
`oom` pair within 2 s is one episode). Report findings are derived by
the same reducer pass replay uses, so they agree with the TUI.

GitHub Actions example:

```yaml
- name: DockPulse policy check
  run: dockpulse check --fail-on critical --format json > check.json
- uses: actions/upload-artifact@v4
  if: always()
  with:
    name: dockpulse-check
    path: check.json
```

(The check step fails on exit 1 — a policy violation — and on exit 2 —
an environment/usage error — which is exactly the CI gate semantics.)

## Podman

Podman works through the same Docker-compatible API path as Docker —
no separate engine logic, identical CPU/memory math. Select it with
`--engine podman`, or let `auto` (the default) find whatever answers:

```bash
dockpulse --engine podman            # Podman sockets only
dockpulse --engine docker            # Docker socket only
dockpulse                            # auto: Docker first, then Podman
dockpulse --host unix://$XDG_RUNTIME_DIR/podman/podman.sock
```

Endpoint discovery order (no silent fallback past an explicit value):

1. `--host` / `DOCKER_HOST`, used exactly as given;
2. `$XDG_RUNTIME_DIR/podman/podman.sock` (rootless Podman);
3. `/run/podman/podman.sock` (rootful Podman);
4. otherwise an error listing every candidate tried — run
   `podman system connection list` to locate a socket (Podman machine)
   and pass it with `--host`. DockPulse never parses that output.

Notes: rootless Podman reports no block-I/O counters, so those columns
show `-` (unavailable) rather than a fabricated zero. Permission
failures on the socket print rootless remediation (group membership or
the rootless socket path); DockPulse runs unprivileged and never
suggests `sudo`. If the engine restarts mid-session, the collector
re-probes and reconnects without an app restart.

## Guarded container actions (opt-in, off by default)

DockPulse is **read-only by default**: monitoring, demo, replay,
`check`, and `report` only ever send GET requests. Lifecycle actions
exist behind a flag that must be passed on every invocation:

```bash
dockpulse --allow-actions   # enables the actions menu in monitor/record
```

- Press `A` in the containers panel to open the menu for the selected
  container. Exactly three operations exist: **start**, **stop**,
  **restart**. Delete/prune/kill/exec/cp/build/pull do not exist and
  never will (ADR-0012). `--read-only` conflicts with `--allow-actions`.
- Choosing an op opens a confirmation dialog focused on **Cancel** by
  default, showing the container name, full id, image, current state,
  the selected engine endpoint, and the exact API call (e.g.
  `POST /containers/a1b2c3d4e5f6/restart`). Only a deliberate
  Tab/arrow move to Confirm plus Enter executes; Esc/q cancel.
  Confirmations expire after 30 s.
- Immediately before the call, the container is re-inspected through
  the engine and its identity and state are compared with what the
  dialog showed. Any drift — different container, changed state,
  container gone — aborts **before** anything is sent. (The check is
  not atomic with the call — the engine API has no compare-and-swap —
  but any drift observed at check time stops the action cold.)
- Exactly one attempt is made: timeouts and 5xx responses are never
  retried (a retried restart is a second restart).
- Every terminal outcome — done, rejected (cancelled/expired/drift),
  failed — is written to the recording as an `action` audit line
  (operation, id12, prior state, endpoint, result, reason code; no
  credentials or payloads). Older readers skip the line.
- Demo mode, replay playback, `check`, and `report` can never execute
  actions, enforced in the reducer — not just hidden in the UI.
  `--allow-actions` is per-invocation only; it is never read from a
  config file.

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

## Performance (Phase 09, sandbox-measured)

Release binary 4.41 MiB; idle RSS ~6 MiB at ~0.3 % of one core;
100-container stats sweep ~0.14 ms against the 1 s cadence with
reducer `tick_lag` p99 ≈ 1 ms; replay streams ~690 k events/s.
These are sandbox numbers (no daemon; see
[PERFORMANCE-RESULTS.md](docs/planning/PERFORMANCE-RESULTS.md) for
methodology, baselines in `benches/baselines/`, and what remains
unverified live) — not product claims.

## Current scope

Phases 00–09 (v1.0.0 release candidate, Phase 10): terminal lifecycle, the interactive dashboard with the offline
demo, real host resource monitoring, read-only Docker/Podman engine
monitoring, secure bounded container logs, the TOML+env configuration
system, evidence-based diagnostics (D001–D010), incident recording/replay,
headless `check`/`report` automation, and opt-in guarded lifecycle actions
(`--allow-actions`; see above). Unsupported metrics render as `-`, never as
fabricated zeros. By default no workload mutations are performed.

## Documentation

The architecture and phase-by-phase implementation plan are complete; phases
00–09 are implemented (see `PROGRESS.md` for what is verified per platform).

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
methodology. Phase 09 measured sandbox values (binary size, RSS, idle CPU,
startup, input latency) are recorded in
[`docs/planning/PERFORMANCE-RESULTS.md`](docs/planning/PERFORMANCE-RESULTS.md);
they are sandbox numbers, not guarantees on your hardware.
