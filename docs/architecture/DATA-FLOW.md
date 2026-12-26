# DockPulse — Data Flow

Three flows matter: metrics (host + containers), logs, and incidents. Each is
bounded and each has exactly one producer task and one consumer (the app loop).

Legend for every diagram in this document: `try_send` = non-blocking producer
write; a full queue is a *dropped sample*, never a stalled UI.

---

## 1. Metrics collection data flow

```mermaid
flowchart LR
  subgraph SRC["Sources"]
    PROC["sysinfo refresh (blocking)"]
    API["GET /containers/json"]
    STATS["GET /containers/{id}/stats?stream=false&one-shot=false"]
    EV["GET /events?filters=docker transport"]
  end
  subgraph COL["Collector tasks"]
    HC["host collector (1 task)"]
    INV["inventory poll (every 5 s or on event)"]
    SW["stats sweeper (Semaphore 8)"]
    EVT["events reader (1 stream)"]
  end
  subgraph DER["Derivation (pure)"]
    RATE["HostRate::from(prev,cur)"]
    CSTAT["stats::derive(raw, prev)"]
    INVT["ContainerTable::reconcile(info)"]
  end
  subgraph APP["App loop (single owner)"]
    RED["update::reduce"]
    HIST["HostHistory push (cap 60)"]
    ROW["ContainerRow update"]
  end
  subgraph OUT["Consumers"]
    UI["ui render"]
    DIAG["diag rules (5 s cadence)"]
    REC["recorder (opt-in)"]
  end
  PROC --> HC --> RATE -->|"AppEvent::HostSample"| RED
  API --> INV --> INVT -->|"AppEvent::Inventory"| RED
  STATS --> SW --> CSTAT -->|"AppEvent::ContainerStats"| RED
  EV --> EVT -->|"AppEvent::Lifecycle"| RED
  RED --> HIST --> UI
  RED --> ROW --> UI
  RED --> DIAG
  RED -->|"RecordEvent"| REC
```

### Timing

| Producer | Cadence | Budget | Overrun behaviour |
|----------|---------|--------|------------------|
| Host collector | `refresh_interval` (1 s default, min 250 ms) | ≤ 40 ms per refresh on 16 cores | skip sample, `failed_samples += 1` |
| Inventory | 5 s, or immediately after a lifecycle event | ≤ 50 ms | keep previous inventory, mark `stale` |
| Stats sweep | `refresh_interval`, starts 200 ms after tick | ≤ 80 % of interval | abandon remaining futures, `dropped_sweeps += 1` |
| Engine events | continuous stream | n/a | reconnect with backoff |

### Scaling rule (100+ containers)

A naive sweep issues N stats requests per tick. DockPulse uses a bounded
concurrent sweep and an explicit, *visible* degradation instead of unbounded
fan-out:

```text
max_in_flight      = 8
per_request_budget = 5 s timeout
sweep_deadline     = 0.8 × refresh_interval
effective_interval = max(refresh_interval, ceil(N / max_in_flight) × 0.2 s)
```

For `N = 100` and a 1 s interval the fleet is normally sampled inside ~2.5 s
wall-clock across overlapping sweeps, so each container refreshes every ~2–3 s.
That is an **estimate**, not a measurement: Phase 09 must measure achieved sample
interval and CPU cost at 10/50/100/500 containers and the UI must show
`sampled N/100 · avg 2.4 s` in the header so the degradation is never invisible.

Alternative considered (documented, not chosen for MVP): one persistent
`stream=true` stats connection per container. It removes polling entirely but
holds N sockets and N decoder buffers, and Docker's per-connection overhead at
500 containers was not measured — revisit only if Phase 09 shows polling cost is
the bottleneck.

### Unit and derivation contract

| Metric | Source | Derivation | Invalid cases |
|--------|--------|-----------|---------------|
| Container CPU % | `cpu_stats.cpu_usage.total_usage` (ns), `system_cpu_usage` (ns), `online_cpus` | `(Δcontainer/Δsystem) × online_cpus × 100` | `Δsystem ≤ 0` → `None`; first sample → `None` |
| Container memory used | `memory_stats.usage` − cache | cgroup v1: `stats.cache`; v2: `stats.inactive_file` (fallback `total_inactive_file`) | missing stats → raw `usage` + `partial` flag |
| Container memory % | used / limit | `limit == 0` or `limit ≥ host_total` → `None` (∞) | unlimited → show `—`/`∞`, never a bogus 0 % |
| Net/block I/O | cumulative `rx_bytes`, `tx_bytes`, `blkio_stats` | `Δbytes / Δt` → B/s | counter decrease → `reset`, rate 0 |
| Host CPU % | sysinfo per-core deltas | sysinfo `cpu_usage()` after two refreshes | first refresh → `None` |
| Host net/disk rate | `Networks`, `Disks` cumulative totals | `Δ/Δt` | interface disappearance → rebaseline |

Counter-reset policy: if `cur < prev` for any monotonic counter, the sample is
marked `reset = true`, the delta is treated as `0`, and the baseline is replaced
by `cur`. This covers container restarts, cgroup recreation, and daemon restarts
(the `epoch` bump already invalidates all baselines).

Out-of-order/missing samples: `PrevSample` carries `read_at`; if `Δt` exceeds
`3 × interval`, the derived rate is suppressed for that container for one tick
(avoids 3× spikes after a pause).

---

## 2. Log streaming lifecycle

```mermaid
sequenceDiagram
  autonumber
  participant U as User (selection + `l`)
  participant L as App loop
  participant M as LogStreamManager
  participant E as Engine
  participant S as LogStore (in state)

  U->>L: Key('l')
  L->>L: validate selection, build StreamKey{container, epoch}
  L-->>M: Effect::StartLogs(StreamKey) — cancel previous token first
  M->>M: token = child_cancel_token(); spawn task
  M->>E: logs(id, follow=true, stdout, stderr, timestamps, tail=200)
  loop frames
    E-->>M: bytes (multiplexed, possibly partial line)
    M->>M: reassemble → decode lossy → sanitize → truncate 4 KiB
    M->>L: try_send LogBatch{key, lines ≤16, dropped}
  end
  L->>S: append (evict by count 500 / bytes 512 KiB)
  U->>L: Key(Esc) pause, Key('/') filter
  Note over L,S: filtering is a view over the ring; the ring is never mutated by a filter
  U->>L: switch container
  L-->>M: cancel(token) then StartLogs(new)
  M-->>L: LogStreamEnded{reason: Switched} (late batches for old key discarded)
```

Guarantees:

1. **No cross-contamination.** Every batch carries `StreamKey { id, epoch, gen }`;
   the reducer drops batches whose `gen` is not the current generation.
2. **Bounded.** Ring = 500 lines **and** 512 KiB, whichever binds first. A line
   longer than 4 KiB is truncated with `… (+N bytes)`.
3. **Sanitised.** CSI/OSC/DCS/APC sequences and all C0 controls except `\n`/`\t`
   are stripped before storage; `\r\n` normalised to `\n`. This is defence
   against terminal escape injection from container output
   ([Security §4](SECURITY-ARCHITECTURE.md#4-terminal-escape-injection)).
4. **Lossy but honest.** Invalid UTF-8 → U+FFFD plus a `decode_errors` counter
   shown in the log panel footer.
5. **Cancellable.** Focus switch cancels the old stream's token and awaits its
   task handle (≤ 250 ms) before starting the new one; a hung engine therefore
   cannot produce a stream leak.

Backpressure: if the channel is full the batch is dropped and counted; the panel
footer shows `dropped 3`. The producer never blocks, so a slow renderer cannot
stall log decoding, and a fast logger cannot stall the UI.

---

## 3. Incident recording and replay

### 3.1 Recording path

```mermaid
flowchart LR
  subgraph APP["App loop"]
    SEL["event selection filter\n(host, inventory, stats, lifecycle, findings)"]
    SER["serde_json::to_writer\n(one event at a time)"]
  end
  Q["bounded mpsc (256)"]
  W["writer task (blocking)"]
  B["BufWriter 64 KiB"]
  F[("incident.jsonl\n0600")]
  END["finalise: end event,\nflush, sync_all"]
  SEL -->|"try_send"| Q --> W --> B --> F
  W --> END
  APP -.->|"dropped events counted"| Q
```

Selected-event policy keeps files small: host metrics every tick, container
stats every *k*-th tick (`--stats-every`, default 1), inventory on change and
every 30 s, lifecycle immediately, findings immediately, log lines **never**
unless `--include-logs`.

Write ordering contract: `seq` is assigned by the producer (app loop) *before*
queueing, so file order always equals `seq` order even though a separate task
performs the write. A gap in `seq` on read therefore proves loss, which is
exactly what the `dropped` counter in the file must reconcile.

### 3.2 Replay path

```mermaid
flowchart LR
  H["header (v, started_at, options)"]
  IDX["index builder\n(offset, t_ms) every 500 ms or 200 events"]
  RD["streaming reader\n(serde_json Deserializer)"]
  CLK["ManualClock\n(tick × speed)"]
  STA["replay reducer\n(reuses AppState)"]
  UI["same ui::render as live"]
  REP["report summarizer"]
  H --> IDX
  H --> RD --> CLK --> STA --> UI
  RD --> REP
  RD -.->|"seek: reopen at nearest offset ≤ target"| RD
```

Determinism rules:

- Nothing in the replay path reads the wall clock, the host, or a socket. The
  only clock is `ManualClock`, advanced by `tick_ms × speed`.
- `AppState` is reconstructed by the same `update()` used live, so a replayed
  frame and a live frame come from one code path (single implementation; the
  Phase 01 demo reuses it — see [Incident Replay](INCIDENT-REPLAY.md#5-demo-mode-is-replay)).
- Seeking forward skips events; seeking backward re-reads from the nearest index
  entry and fast-forwards with rendering suppressed. Index spacing is the
  worst-case seek cost (≤ 500 ms of recorded time).

### 3.3 Data flow between components (one table)

| Produced by | Event | Consumed by (live) | Recorded | Consumed by (replay) |
|-------------|-------|-------------------|----------|----------------------|
| host collector | `HostSample` | history, UI, rules | yes (every tick) | reducer → history |
| inventory poll | `Inventory` | container table | yes (change + 30 s) | reducer → table |
| stats sweeper | `ContainerStats` | table, rules | yes (`--stats-every`) | reducer → table |
| events stream | `Lifecycle` | table, rules, timeline | yes | reducer → table/timeline |
| diag engine | `Finding` | diagnostics panel, timeline | yes | reducer → panel |
| log stream | `LogBatch` | log store | opt-in | log store (opt-in files only) |
| recorder | `Dropped`/`End` | — | yes | completeness check |

---

## 4. Frame flow (render path)

```mermaid
flowchart TD
  A["drain AppEvent queue (bounded, max 256/iteration)"] --> B{"update() → changed?"}
  B -- yes --> C["needs_redraw = true"]
  B -- no --> D["skip"]
  C --> E{"now - last_frame ≥ 33 ms\nor forced (resize, first frame)?"}
  E -- no --> F["select! again"]
  E -- yes --> G["terminal.draw(|f| ui::render(f, &state.ui_view))"]
  G --> H["Ratatui diffs against previous buffer\n→ minimal ANSI writes"]
  H --> F
```

Frame budget is a *throttle*, not a timer task: at most 30 frames/s, and at least
one frame per state change that survives the throttle. Resize is always forced
(a stale layout is worse than a dropped frame).

---

## 5. Failure flow summary

| Failure | Where detected | Data flow consequence | User-visible |
|---------|----------------|----------------------|--------------|
| Daemon socket gone | M07 request error | epoch unchanged, sweep aborted | header `engine: down (retrying 4s)`, table marked stale |
| Stats request timeout | M07 timeout | that container keeps last row, `stale` flag | row dimmed + `stale 3s` |
| Events stream drops | M07 stream error | lifecycle gap; inventory resync | notice `lifecycle stream reconnected` |
| Recorder queue full | M14 `try_send` | event lost, counted | footer `record: dropped 12` |
| Recording hits size cap | M14 | `end { reason: "size_limit" }` then close | notice `recording stopped at 64 MiB` |
| Replay tail truncated | M15 | last partial line ignored | banner `recording truncated after seq 1234` |
| Terminal write error | M03/M17 | fatal, cleanup | `dockpulse: could not draw terminal UI: …` |
| Panic in reducer | M00 catch | fatal, cleanup, no partial screen | post-cleanup error message |
