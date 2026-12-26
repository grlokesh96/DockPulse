# DockPulse — System Architecture

Status: proposed design (planning artefact). Phase 00 is implemented; Phases 01–10
are planned. Every claim below is a **recommendation** unless marked
`[verified]` or `[measured]`.

Related documents:
[Module Design](MODULE-DESIGN.md) ·
[Data Flow](DATA-FLOW.md) ·
[Memory](MEMORY-MANAGEMENT.md) ·
[Concurrency](CONCURRENCY-MODEL.md) ·
[Terminal UI](TERMINAL-UI-DESIGN.md) ·
[Incident Replay](INCIDENT-REPLAY.md) ·
[Security](SECURITY-ARCHITECTURE.md) ·
[Phase 00 record](../adr/0001-phase-00-cli-terminal.md)

---

## 1. Architectural stance

DockPulse is **one process, one binary, one owner of state**.

| Principle | Concrete rule |
|-----------|---------------|
| Single owner state | All mutable application state lives in `App` and is only touched by the main event-loop task. Collectors/tasks own *their* buffers, never the UI state. |
| Message passing, not locking | Cross-task communication is bounded `mpsc` channels of `AppEvent`. No `Mutex`/`RwLock` is introduced in Phases 01–07; if one is ever needed, it must be justified in an ADR. |
| Event-driven, never busy | One `tokio::select!` loop multiplexes input, ticks, collector results, engine health, shutdown. No polling loop shorter than the input poll interval (50 ms). |
| Render is cheap and local | Rendering is a pure function of `&UiState`; it never awaits. Slow I/O cannot block a frame. |
| Offline-first | `demo`, `replay` and `report` never touch a socket, a daemon, or the network. |
| Read-only by default | No lifecycle call is compiled out, but every mutating path is gated by `--allow-actions` **and** a confirmation dialogue. |
| Bounded everything | Every queue, buffer, history and file has a declared cap. Dropped data is counted and surfaced, never silently lost. |
| Fail soft | Engine loss degrades the container panels; it never exits the process. Terminal teardown is guaranteed by the Phase 00 guard. |

Deliberately **not** in scope: daemon mode, multi-host, plugins, a database,
embedded scripting, embedded HTTP server, telemetry, LLM calls.

## 2. Layered view

Four layers, dependencies point downward only. `app` may call `collect`,
`engine`, `logs`, `diag`, `record`, `replay`, `report`, `ui`; the reverse edges
are forbidden (enforced by review, and by the module list in
[AGENTS.md](../../AGENTS.md)).

```mermaid
graph TD
  subgraph L4["L4 · Presentation"]
    UI["ui/ (Ratatui widgets, layout, theme, keymap)"]
    CLI["cli/ (Clap, validation, exit codes)"]
  end
  subgraph L3["L3 · Orchestration"]
    APP["app/ (App, event loop, update, shutdown)"]
    STATE["app/state.rs (single-owner state)"]
  end
  subgraph L2["L2 · Domain services"]
    DIAG["diag/ (rules engine)"]
    REC["record/ (JSONL recorder)"]
    REPLAY["replay/ (offline player)"]
    REPORT["report/ (json/csv)"]
    CHECK["check/ (non-interactive policy)"]
    DEMO["demo/ (scripted scenario)"]
  end
  subgraph L1["L1 · Data acquisition & platform"]
    COLL["collect/ (scheduler)"]
    HOST["metrics/ (sysinfo host collector)"]
    ENG["engine/ (docker, podman, mock, health)"]
    LOGS["logs/ (stream, ring, sanitize, filter)"]
    CFG["config/ (toml, env, precedence)"]
    TERM["terminal/ (guard, session, panic)"]
    UTIL["util/ (time, bytes, text, history)"]
  end
  CLI --> APP
  APP --> STATE
  APP --> UI
  APP --> COLL
  APP --> LOGS
  APP --> DIAG
  APP --> REC
  APP --> REPLAY
  APP --> REPORT
  APP --> CHECK
  APP --> DEMO
  APP --> TERM
  APP --> CFG
  COLL --> HOST
  COLL --> ENG
  ENG --> UTIL
  LOGS --> ENG
  DIAG --> STATE
  REC --> STATE
```

Facts that keep the graph honest:

- `ui/` depends on `ratatui` and on read-only view models only; it must not
  import `engine`, `collect`, `record` or `tokio`.
- `engine/` never imports `ui/`, `diag/` or `record/`.
- `replay/` never imports `engine/` or `metrics/`; it consumes recorded events
  only, which is what makes offline replay testable without Docker.

## 3. Runtime topology

Shape `[verified: no such topology exists yet]` — this section is the target.

```mermaid
graph LR
  subgraph OS["Host OS"]
    PROC["/proc · sysinfo · WMI"]
    SOCK["Docker/Podman socket or named pipe"]
    TTY["controlling terminal"]
  end
  subgraph P["dockpulse process"]
    MAIN["main thread · current_thread Tokio · App event loop"]
    BLK["blocking pool (sysinfo refresh, recorder writes)"]
    IN["input thread (crossterm poll/read)"]
    T_HOST["host collector task"]
    T_ENG["engine poller task"]
    T_LOG["log stream tasks (0..n)"]
    T_EVT["engine events task"]
    T_REC["recorder task"]
  end
  TTY -->|"OS events"| IN --> MAIN
  MAIN -->|"Tick / AppEvent"| T_HOST
  T_HOST -->|"AppEvent::HostSample"| MAIN
  BLK --> T_HOST
  T_ENG -->|"GET /containers/json · /stats"| SOCK
  SOCK -->|"/events stream"| T_EVT
  T_ENG -->|"AppEvent::ContainerStats"| MAIN
  T_EVT -->|"AppEvent::Lifecycle"| MAIN
  MAIN -->|"AppEvent::LogFocus(id)"| T_LOG
  T_LOG -->|"AppEvent::LogBatch"| MAIN
  MAIN -->|"RecordEvent"| T_REC -->|"Buffered JSONL"| DISK[(incident.jsonl)]
  MAIN -->|"draw(&UiState)"| TTY
  PROC --> T_HOST
```

Threads: exactly **two** beyond the Runtime — the crossterm input thread and the
Tokio runtime thread; the blocking pool contributes threads only while a
`spawn_blocking` job runs. No other thread is spawned by DockPulse.

## 4. Module inventory

Twenty-one modules, each with an owner concept. Detailed contracts live in
[Module Design](MODULE-DESIGN.md); this table is the map.

| # | Module | Single responsibility | Phase |
|---|--------|----------------------|-------|
| M00 | `app` | Own state, run the event loop, apply events | 01 |
| M01 | `cli` | Parse/validate argv, map to a `Command`, exit codes | 00 |
| M02 | `config` | Resolve, parse, merge, validate TOML + env | 04 |
| M03 | `terminal` | Raw mode/altscreen lifecycle, panic-safe teardown | 00 |
| M04 | `app::event` + `app::update` | The event vocabulary and its state transitions | 01 |
| M05 | `app::state` | The single aggregate of observable state | 01 |
| M06 | `metrics` | Host sampling and rate/percent derivations | 02 |
| M07 | `engine::docker` | Bollard-backed Docker Engine adapter | 03 |
| M08 | `engine::podman` | Podman adapter (compat socket + libpod probe) | 08 |
| M09 | `engine::stats` | Counter-delta → rate math, resets, units | 03 |
| M10 | `collect` | Scheduling, concurrency limits, drop accounting | 03 |
| M11 | `logs` | Stream, ring buffer, sanitize, filter | 04 |
| M12 | `metrics::history` | Fixed-capacity ring buffers + aggregation | 02 |
| M13 | `diag` | Rule evaluation, findings lifecycle, cooldown | 05 |
| M14 | `record` | Event → bounded, atomic JSONL recording | 06 |
| M15 | `replay` | Offline timeline, seek, speed, playback state | 06 |
| M16 | `report` | Recording → deterministic JSON/CSV summary | 07 |
| M17 | `ui` | Layout, widgets, theme, keymap, overlays | 01 |
| M18 | `error` | `AppError` + typed subsystem errors + exit mapping | 00 |
| M19 | `app::shutdown` | Cancellation token, deadlines, ordered teardown | 01 |
| M20 | `check` | Non-interactive policy evaluation (CI) | 07 |

## 5. Event lifecycle

An *event* is anything that can change state. An *action* is something the user
asked for. Actions become events only after validation, which keeps
`update()` total and side-effect free.

```mermaid
sequenceDiagram
  autonumber
  participant T as Terminal input thread
  participant L as App event loop (main task)
  participant C as Collectors (host, engine, logs)
  participant S as AppState
  participant R as ui render
  participant W as Recorder task

  T->>L: AppEvent::Input(Key)
  L->>S: reduce(Action::MoveDown)
  Note over L,S: update() → Changed | Unchanged
  L->>L: needs_redraw |= changed
  C->>L: AppEvent::HostSample(Arc<HostSample>)
  C->>L: AppEvent::ContainerStats(Vec<ContainerSnapshot>)
  L->>S: reduce(MetricArrived(..)) (bounded ring append)
  L->>S: diag.evaluate(&state) every 5 s
  L->>W: RecordEvent::Finding (bounded try_send)
  L->>R: draw(&UiState) when needs_redraw && frame budget elapsed
  L->>C: Command::FocusLogs(id) / Unfocus via mpsc
  Note over L: select! also waits on shutdown token and frame deadline
```

Reduction rules:

- `update(&mut AppState, AppEvent) -> Changed` is pure with respect to I/O: no
  awaits, no channel sends. Side effects are returned as `Vec<Effect>` and
  dispatched by the loop. This makes every transition unit-testable.
- Events carry **owned, immutable payloads** (`Arc<HostSample>`, `Vec<ContainerStatUpdate>`,
  `LogBatch`) so state never borrows from transient buffers.
- Late/duplicate events are ignorable by construction: every payload carries the
  `engine_epoch` and `tick` that produced it; the reducer discards anything with
  `epoch < current_epoch` (stale) or `tick <= last_tick` for the same subject
  (duplicate).

## 6. Container connection lifecycle

The engine layer is a state machine, not a boolean. Panels stay usable while it
is degraded.

```mermaid
stateDiagram-v2
  [*] --> Disabled: no engine configured / --offline
  [*] --> Probing: startup
  Disabled --> [*]
  Probing --> Connected: /_ping ok + version negotiated
  Probing --> Unavailable: socket missing / EACCES / 500
  Probing --> Incompatible: API version unsupported
  Connected --> Degraded: N consecutive request failures
  Degraded --> Connected: one successful sweep
  Degraded --> Unavailable: socket gone (ENOENT/EPIPE)
  Unavailable --> Probing: backoff elapsed (1s·2^n, cap 30s, jitter)
  Incompatible --> [*]: actionable message, container panels disabled
  Connected --> Draining: shutdown requested
  Degraded --> Draining: shutdown requested
  Draining --> [*]
```

Rules:

- Health transitions are driven by `engine::health` only; UI reads `EngineHealth`.
- On `Degraded`, the last known container table is kept and visibly marked
  `stale (Ns)` — dropping to an empty table loses the user's context.
- Backoff: 1 s, 2 s, 4 s, 8 s, 16 s, 30 s cap, ±20 % jitter, reset on success.
- Permission errors (`EACCES`, HTTP 403) are **terminal for that attempt** but
  retried slowly (30 s) and reported with a remediation hint (socket group /
  rootless socket path), never as a crash.
- Podman probing (Phase 08) tries `$XDG_RUNTIME_DIR/podman/podman.sock`, then
  `/run/podman/podman.sock`, then `DOCKER_HOST`, then `podman system connection`.

## 7. Process lifecycle and graceful shutdown

```mermaid
sequenceDiagram
  autonumber
  participant OS as OS / TTY
  participant M as main()
  participant G as TerminalGuard
  participant L as Event loop
  participant T as Tasks (JoinSet)
  participant W as Recorder

  M->>M: parse CLI, load config, validate
  M->>G: setup (raw mode → altscreen → hide cursor)
  M->>L: run(Command)
  OS-->>L: SIGINT (signal-hook flag) / KeyCtrlC
  L->>L: state.quit = true (no immediate exit)
  L->>T: CancellationToken.cancel()
  L->>W: End { reason: "signal", seq, dropped }
  par bounded drain
    T-->>L: task exits (stats sweep aborted, log streams closed)
  and
    W-->>L: flush + sync_all (≤ 2 s)
  end
  L->>T: JoinSet.join_next() until empty or 3 s deadline
  L->>M: Ok(())
  M->>G: cleanup (show cursor → leave altscreen → disable raw)
  M-->>OS: exit 0
```

Rules:

- `Ctrl+C` in raw mode arrives as a key event; it sets a *shutdown request*, not
  a process exit — that is what lets the recorder finalise.
- A second `Ctrl+C` (or `SIGINT`) within the drain window forces immediate
  cleanup, still through the guard.
- Shutdown deadlines: task join 3 s total, recorder flush 2 s, terminal cleanup
  unbounded but never skipped (Phase 00 guarantee).
- Panics anywhere in UI/update are caught before the guard drops
  `[verified: src/app.rs implements this]`.

## 8. Error architecture

Three tiers, chosen deliberately (see the [ADR index](../adr/README.md) for the
decisions they serve):

| Tier | Type | Used for | Rendering |
|------|------|----------|-----------|
| Subsystem | `thiserror` enums: `ConfigError`, `EngineError`, `LogStreamError`, `RecordError`, `ReplayError`, `UiError` | Recoverable, must be matched | `Display` + `source()` chain |
| Boundary | `AppError` (Phase 00, kept) | Fatal session errors and terminal failures | `dockpulse: <chain>` on stderr after cleanup |
| Composition root | `anyhow::Result` in `main`/`run` | Context stitching only | exit code mapping |

Exit-code contract (`[planned]`): `0` success, `1` confirmed policy violation
(`check`), `2` invalid input / missing evidence / engine failure / non-interactive
TUI attempt. Phase 00 already returns `2` for the non-interactive case
`[verified: src/main.rs]`.

Fatal vs degraded policy:

- **Degraded** (never exits): engine unavailable, stats timeouts, log decode
  errors, config file missing, recording full, replay truncated tail.
- **Fatal**: terminal setup/teardown failure, argv validation failure,
  recording path unwritable at startup with `--output` explicitly given,
  unrecoverable panic in the reducer.

## 9. Why this shape is "enough"

Rejected alternatives, with the reason:

| Alternative | Why rejected |
|-------------|--------------|
| `Rc<RefCell<AppState>>` shared everywhere | Defeats the single-owner guarantee, makes tests order-dependent, and would require `Send` gymnastics across tasks. |
| `Arc<RwLock<AppState>>` | Every frame takes a write lock; a slow collector can stall rendering. Reintroduces the coupling the design avoids. |
| Separate render thread + triple buffering | Buys <1 ms at 30 fps on a 160×50 grid and costs a channel plus a clone of the view model. Ratatui's diffing already makes frames cheap. |
| `Actor` per collector with request/response | Doubles channel count and adds correlation IDs for no benefit at this scale. |
| `axum`-style embedded metrics endpoint | Out of scope; would add a whole server stack and an attack surface for a TUI whose value is local. |
| Widgets as stateful structs owned by UI | Rendering would need `&mut` state; keeping view state in `AppState` keeps snapshots deterministic. |

## 10. Open decisions

| ID | Question | Resolved by |
|----|----------|-------------|
| O-1 | `current_thread` vs `multi_thread(2)` runtime | Phase 09 measurement ([Concurrency §9](CONCURRENCY-MODEL.md)) |
| O-2 | Ratatui 0.30 upgrade (needs Crossterm 0.29) vs staying on 0.29.0/0.28.1 | Phase 01 spike task |
| O-3 | Persistent per-container log streams beyond the focused container | Phase 04 decision, default: focused container + pinned list (max 4) |
| O-4 | `time` crate vs hand-rolled epoch formatting | Phase 06, default: hand-rolled (§[Technology Evaluation](../planning/TECHNOLOGY-EVALUATION.md)) |
| O-5 | Insta snapshots vs string assertions | Phase 01, default: string assertions |
