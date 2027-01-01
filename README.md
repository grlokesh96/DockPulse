# 🐳 DockPulse

**Your containers. Your terminal. Complete visibility.**

DockPulse is a lightweight terminal dashboard for your machine and your
Docker & Podman containers — live host metrics, per-container stats, secure
logs, evidence-based diagnostics, and incident recordings you can replay
later. One static binary, read-only by default, ~6 MiB RAM at idle.

> [!TIP]
> **No Docker handy?** Run `dockpulse demo` — the full UI, offline, in
> about ten seconds. Everything below works exactly the same live.

---

## ⚡ Quick start — running in 60 seconds

**You'll need:** a terminal, Rust 1.95+ (to build), and optionally Docker
or Podman for live container data.

```bash
git clone https://github.com/grlokesh96/DockPulse.git
cd DockPulse
cargo build --release            # ~1 minute, one static binary

./target/release/dockpulse demo  # 🎉 instant tour — no engine needed
./target/release/dockpulse       # 👀 your real host + containers
```

Press `q` to quit and `?` inside the app for the full key help.

> [!NOTE]
> Prebuilt release archives are **not published yet** — build from source
> for now (the binary it produces is a single self-contained file).
> Interactive modes need a real terminal (TTY); `check`, `report`, and
> `demo --record` work headlessly in scripts and CI.

---

## 🚀 Deploying DockPulse

DockPulse is a single binary with no daemon, database, or background
service. "Deploying" = build it, put it on your `PATH`, point it at your
engine. Five minutes, tops.

### 1 · Build

```bash
cargo build --release
ls -la target/release/dockpulse*   # dockpulse.exe on Windows
```

| Platform | Build host | Binary |
|---|---|---|
| Linux x86_64 / aarch64 | any Linux with Rust 1.95+ | `target/release/dockpulse` |
| macOS (Apple Silicon / Intel) | any Mac with Rust 1.95+ | `target/release/dockpulse` |
| Windows x86_64 | Windows with Rust 1.95+ | `target\release\dockpulse.exe` |

### 2 · Install it on your PATH

```bash
# Linux / macOS — pick your poison
cp target/release/dockpulse ~/.local/bin/        # user install
sudo cp target/release/dockpulse /usr/local/bin/ # system-wide

# Windows (PowerShell): copy dockpulse.exe into a folder on your PATH,
# e.g. %USERPROFILE%\.local\bin, then open a new terminal.
```

Verify: `dockpulse --version` → `dockpulse 1.0.0`

### 3 · Point it at your engine

DockPulse auto-discovers, in order:

1. an explicit `--docker-host` / `$DOCKER_HOST` endpoint (always wins),
2. the platform Docker socket (`/var/run/docker.sock`, or the Windows
   named pipe `npipe:////./pipe/docker_engine`),
3. rootless Podman: `$XDG_RUNTIME_DIR/podman/podman.sock`,
4. rootful Podman: `/run/podman/podman.sock`.

Force one explicitly when you run both:

```bash
dockpulse --engine docker     # Docker only
dockpulse --engine podman     # Podman only
dockpulse --engine auto       # default: Docker first, then Podman
dockpulse --docker-host unix:///run/user/1000/podman/podman.sock
```

No engine reachable? The UI still runs and shows a *disconnected* state —
host metrics keep updating. Start your daemon (or use `demo`) for the
full picture.

### 4 · Configure (optional — zero config works)

Precedence: **flags > `DOCKPULSE_*` env vars > `./dockpulse.toml` >
user config > built-in defaults**.

| OS | User config |
|---|---|
| Linux | `$XDG_CONFIG_HOME/dockpulse/config.toml`, else `~/.config/dockpulse/config.toml` |
| macOS | `~/Library/Application Support/dockpulse/config.toml` |
| Windows | `%APPDATA%\dockpulse\config.toml` |

```bash
DOCKPULSE_THEME=light DOCKPULSE_REFRESH=500 dockpulse   # env overrides
dockpulse --theme dark --refresh-ms 1000 --ascii        # flags win overall
dockpulse --help                                        # every flag, explained
```

### 5 · Update & uninstall

```bash
# Update: pull the latest source and rebuild in place
git pull && cargo build --release && cp target/release/dockpulse ~/.local/bin/

# Uninstall: remove the binary and (optionally) your config
rm ~/.local/bin/dockpulse ~/.config/dockpulse/config.toml
```

---

## 🎛️ The six modes

| Command | What it does |
|---|---|
| `dockpulse` / `dockpulse monitor` | **Live monitor** (default): host + containers + logs + diagnostics |
| `dockpulse demo` | Deterministic **offline demo** scenario — your safe first tour |
| `dockpulse record` | Live monitor **and** save everything to a recording file |
| `dockpulse replay <file>` | Play a recording back, fully offline (0.25×–8× speeds) |
| `dockpulse check` | **Headless policy gate** for CI: exit `0` healthy / `1` violation / `2` error |
| `dockpulse report <file>` | Summarise a recording as text, JSON, or CSV |

```bash
# Incident drill: record → replay → report
dockpulse record --duration 120 --output incident.jsonl
dockpulse replay incident.jsonl --speed 4
dockpulse report incident.jsonl --format json > summary.json

# CI gate (never needs a terminal)
dockpulse check --fail-on critical
```

---

## 🧠 How DockPulse works

Four ideas explain almost everything:

1. **Collectors never touch the UI.** Small tasks poll the OS and the
   engine, then send immutable events over **bounded channels**
   (input 256 · host 8 · engine 64 · logs 256 · recorder 256).
2. **One reducer owns all state.** A single `update()` function consumes
   every event and is the only writer of `AppState` — no locks, no races,
   no blocking I/O inside it. Side effects (connect, record, act) are
   returned as data and executed by the runtime around it.
3. **Everything is bounded.** Queues drop oldest-first with visible
   counters (never silent), history rings cap at 60 samples (600 max),
   log tails cap at 500 lines / 512 KiB, recordings cap by time and size.
   Overload degrades cadence visibly instead of eating memory.
4. **Live = demo = replay.** All three feed the same reducer (replay uses
   a manual clock), so a recording reproduces the exact incident —
   findings, timeline, and all — deterministically and offline.

```mermaid
graph LR
  subgraph OS["Your machine"]
    PROC["OS metrics<br/>via sysinfo"]
    SOCK["Docker / Podman socket<br/>or named pipe"]
    TTY["Your terminal"]
  end
  subgraph P["dockpulse process"]
    HOST["host collector"]
    ENG["engine poller<br/>list · stats · events"]
    LOG["log streams<br/>sanitized, bounded"]
    REC["recorder<br/>JSONL writer"]
    RED["⚙️ reducer<br/>single-owner AppState"]
    UI["ratatui UI"]
  end
  PROC --> HOST -->|AppEvent| RED
  SOCK --> ENG -->|AppEvent| RED
  SOCK --> LOG -->|AppEvent| RED
  TTY -->|keys / mouse| RED
  RED -->|draw| UI --> TTY
  RED -->|RecordEvent| REC -->|incident.jsonl| OS
```

### Component tour

| Module | Job |
|---|---|
| `engine/` | Docker + Podman over Bollard (HTTP + pipe transports only); discovery, stats math, lifecycle events |
| `metrics/` | Host CPU / memory / swap / disk / network sampling |
| `collect/` | The scheduler: stats sweeps (max 8 concurrent), inventory epochs, stale marking |
| `logs/` | Per-container log streams: bounded rings, ANSI/control sanitization, search |
| `diag/` | Rules D001–D010 evaluated on tick cadence → findings + incident timeline |
| `record/` + `replay/` | `dockpulse.record/1` JSONL incident files; indexed seek, deterministic playback |
| `check/` + `report/` | Headless policy evaluation and recording summaries (text / JSON / CSV) |
| `ui/` | Ratatui panels, themes, adaptive layout, full keyboard map (+ optional mouse) |
| `actions/` | The one guarded mutation path (see Safety) — never reachable without opt-in + confirmation |
| `config/` | TOML + env + flags with strict precedence and validation |

<details>
<summary><b>🔬 Deep dive: runtime & budgets</b></summary>

- **Runtime:** Tokio `current_thread` + one crossterm input thread.
  Collectors run as tasks; sysinfo refresh and recording writes run on
  the blocking pool so the UI thread never stalls.
- **Tick:** 100 ms. Stats snapshots land ~1 s by default
  (`--refresh-ms`, min 250). Diagnostics evaluate every 5th tick.
- **Measured (sandbox, Phase 09):** idle ~0.2–0.3 % of one core at
  ~6 MiB RSS; 100-container sweep ≈ 0.14 ms against the 1 s cadence;
  replay streams ~690 k events/s. Full methodology and caveats:
  [`docs/planning/PERFORMANCE-RESULTS.md`](docs/planning/PERFORMANCE-RESULTS.md).
- **Failure shape:** engine down → disconnected UI + backoff, host data
  keeps flowing; slow engine → stale markers, never fabricated zeros;
  panic → terminal guard restores your screen (`panic = "unwind"`).

</details>

---

## ⌨️ Keys worth knowing

| Key | Action |
|---|---|
| `j` / `k` or ↑ / ↓ | Move through containers |
| `Tab` / `Shift+Tab` | Switch panel |
| `Enter` · `l` · `d` · `i` | Focus details · logs · diagnostics · timeline |
| `/` | Filter containers by name or image |
| `s` · `S` | Sort column · reverse direction |
| `P` | Pause updates (input stays live) |
| `t` | Cycle theme |
| `?` / `F1` | Full help overlay |
| `q` | Quit |

<details>
<summary><b>✨ Features in one breath</b></summary>

- 📊 Host CPU/memory/swap/disk/network + per-container CPU, memory,
  network & block-I/O rates, health, restarts, OOM kills — unsupported
  metrics show `-`, never invented zeros.
- 🔎 **Diagnostics D001–D010:** CPU saturation, memory pressure,
  suspected leaks, crash loops, unhealthy states, unexpected exits,
  disk pressure — each finding carries bounded evidence and a hint.
- 📜 **Secure logs:** bounded, sanitized streams (ANSI/control codes
  stripped) with search, wrapping, freeze, and timestamps.
- 🎥 **Record & replay:** shareable incident files that reproduce the
  exact UI state offline — no daemon, socket, or network involved.
- 🐳 **Docker and Podman:** auto-discovery or pin one with `--engine`;
  rootless and rootful sockets both work.
- ⚙️ **Automation-ready:** `check` exit codes and `report` machine
  formats designed for pipelines.

</details>

---

## 🛡️ Safety first

DockPulse is **read-only by default** — it never sends a mutating request.
The single exception is opt-in guarded container actions
(start / stop / restart — nothing else):

```bash
dockpulse --allow-actions   # still asks you to confirm, every single time
```

Confirmations display the exact API call, default to **Cancel**, expire
after 30 seconds, and re-inspect the container immediately before acting.
`--allow-actions` is never persisted to config and has no effect in demo,
replay, `check`, or `report`.

---

## 🧑‍💻 For developers

```bash
cargo test --locked            # full test suite
cargo build --release          # optimized binary → target/release/dockpulse
cargo run --release -- demo    # build + run in one step (dev shortcut)
./scripts/bench.sh             # micro-benchmarks vs committed baselines
./scripts/bench_scale.sh       # 0/10/50/100/500-container scale runs
```

Performance budgets, measurements, and honest limitations:
[`docs/planning/PERFORMANCE-RESULTS.md`](docs/planning/PERFORMANCE-RESULTS.md).

---

## 📚 Docs

- [`PROGRESS.md`](PROGRESS.md) — what's verified, per phase
- [`docs/architecture/`](docs/architecture/) — system design, data flow, concurrency model
- [`docs/adr/`](docs/adr/) — decision records: why things are the way they are
- [`docs/planning/PERFORMANCE-BUDGET.md`](docs/planning/PERFORMANCE-BUDGET.md) — targets & workloads

## 📄 License

MIT — see [`LICENSE`](LICENSE).
