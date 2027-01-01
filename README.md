# 🐳 DockPulse

**A lightweight terminal dashboard for your machine and your containers.**

DockPulse watches host CPU / memory / disk / network and your Docker & Podman
containers — live stats, bounded secure logs, evidence-based diagnostics, and
incident recordings you can replay later. It's **read-only by default**,
needs no daemon of its own, and sips resources (~6 MiB RAM at idle).

> [!TIP]
> No Docker handy right now? Run `dockpulse demo` — the full UI, offline,
> in about ten seconds.

## ⚡ Quick start

**You'll need:** a terminal, and optionally Docker or Podman for live
container data. Building from source needs Rust 1.95+.

### Option A — prebuilt binary (easiest)

Grab the archive for your platform (Linux / macOS / Windows) from the
[GitHub Releases page](https://github.com/grlokesh96/DockPulse/releases),
verify it against `SHA256SUMS`, unpack, and run `./dockpulse`.

### Option B — build from source

```bash
git clone https://github.com/grlokesh96/DockPulse.git
cd DockPulse

# Build the release binary
cargo build --release

# 🎉 Try it instantly — no engine required
./target/release/dockpulse demo

# 👀 Watch your real host + containers (default mode)
./target/release/dockpulse
```

That's it. Press `q` to quit, `?` inside the app for the full key help.

> [!NOTE]
> Interactive modes need a real terminal (TTY). `check`, `report`, and
> `demo --record` work headlessly — perfect for scripts and CI.

## 🎛️ Modes

| Command | What it does |
|---|---|
| `dockpulse` | Live monitor (default): host + containers + logs + diagnostics |
| `dockpulse demo` | Deterministic offline demo scenario — great for a first look |
| `dockpulse record` | Monitor UI **and** save everything to a recording file |
| `dockpulse replay <file>` | Play a recording back, offline (speeds 0.25×–8×) |
| `dockpulse check` | Headless policy check; exits `0` healthy / `1` violation / `2` error |
| `dockpulse report <file>` | Summarise a recording as text, JSON, or CSV |

## 🖥️ Running it locally

```bash
# Live monitoring — pick your engine explicitly if you run both
./target/release/dockpulse --engine docker
./target/release/dockpulse --engine podman

# Custom socket / remote-ish endpoint (beats auto-detection)
./target/release/dockpulse --docker-host unix:///run/user/1000/podman/podman.sock

# Record an incident, then replay and summarise it later
./target/release/dockpulse record --duration 120 --output incident.jsonl
./target/release/dockpulse replay incident.jsonl --speed 4
./target/release/dockpulse report incident.jsonl --format json > summary.json

# CI-friendly health gate (exit code tells the story)
./target/release/dockpulse check --fail-on critical
```

No engine reachable? The UI still runs and shows a *disconnected* state —
your host metrics keep updating. Prefer the full experience? `demo` (above)
or replay a recording.

Don't feel like building? While developing you can skip straight to:

```bash
cargo run --release -- demo        # build + run in one step
cargo run --release -- --help      # every flag, explained
```

## ⌨️ Keys worth knowing

| Key | Action |
|---|---|
| `j` / `k` or ↑ / ↓ | Move through containers |
| `Tab` / `Shift+Tab` | Switch panel |
| `Enter` · `l` · `d` · `i` | Focus details · logs · diagnostics · timeline |
| `/` | Filter containers by name or image |
| `s` | Sort column · `S` reverse |
| `P` | Pause updates (input stays live) |
| `t` | Cycle theme |
| `?` / `F1` | Full help overlay |
| `q` | Quit |

## ✨ Features

- 📊 **Host + containers:** CPU, memory, swap, disk, network, per-container
  stats, health, restarts, OOM kills — unsupported values render as `-`,
  never as fake zeros.
- 🔎 **Diagnostics D001–D010:** evidence-based findings (CPU saturation,
  memory pressure, leak suspicion, crash loops…) with an incident timeline.
- 📜 **Secure logs:** bounded, sanitized container log streams (ANSI/control
  sequences stripped) with search, wrapping, and copy-friendly views.
- 🎥 **Record & replay:** deterministic `.jsonl` recordings with seek,
  scrubbing, and offline reports — shareable well beyond your machine.
- 🐳 **Docker *and* Podman:** auto-discovery (Docker socket first, then
  Podman), or pin one with `--engine`.
- ⚙️ **Automation-ready:** `check`/`report` with stable exit codes and
  machine-readable output for pipelines.

## ⚙️ Configuration

Zero config works. When you want it:

- `./dockpulse.toml` (project) or your user config file — CLI flags and
  `DOCKPULSE_*` env vars override both, e.g. `DOCKPULSE_THEME=light`,
  `DOCKPULSE_REFRESH=500`, `DOCKPULSE_DIAG_RULES=D001,D004`.
- Themes (`--theme auto|dark|light|no-color`), `--ascii` for limited
  terminals, `--mouse` if you like clicking rows. The keyboard always works.

Full option list: `dockpulse --help`.

## 🛡️ Safety first

DockPulse is **read-only by default** — it never sends a mutating request.
Container actions (start/stop/restart only, nothing else) are available
behind an explicit opt-in that's never saved to config:

```bash
./target/release/dockpulse --allow-actions   # still asks you to confirm, every time
```

Confirmations show the exact API call, default to **Cancel**, expire after
30 s, and re-check the container right before acting. Off in demo, replay,
`check`, and `report` — always.

## 🧑‍💻 For developers

```bash
cargo test --locked --offline   # full test suite
cargo build --release           # optimized binary -> target/release/dockpulse
./scripts/size.sh               # binary size report
./scripts/bench.sh              # micro-benchmarks vs committed baselines
./scripts/bench_scale.sh        # 0/10/50/100/500-container scale runs
```

Performance budgets, measurements, and honest limitations live in
[`docs/planning/PERFORMANCE-RESULTS.md`](docs/planning/PERFORMANCE-RESULTS.md)
— including what is *not* yet verified on live daemons.

## 📚 Docs

- [`PROGRESS.md`](PROGRESS.md) — what's verified, per phase
- [`docs/architecture/`](docs/architecture/) — system design & concurrency model
- [`docs/adr/`](docs/adr/) — decision records (why things are the way they are)
- [`docs/planning/PERFORMANCE-BUDGET.md`](docs/planning/PERFORMANCE-BUDGET.md) — targets & workload definitions

## 📄 License

MIT — see [`LICENSE`](LICENSE).
