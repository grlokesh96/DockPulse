# DockPulse — Incident Recording and Offline Replay

This is the differentiator: record a real incident on a host, then replay it
byte-for-byte, offline, on a laptop with no Docker, no Podman, no network, and no
root. `demo` is the same code path with a built-in scenario, so the replay engine
is exercised by every demo run.

Commands (contract):

```console
dockpulse record --duration 10m --output incident.jsonl
dockpulse replay incident.jsonl
dockpulse replay - < incident.jsonl          # stdin, Phase 06 stretch
dockpulse demo --record demo.jsonl
dockpulse report incident.jsonl --format json
dockpulse report incident.jsonl --format csv
```

---

## 1. Design constraints

| Constraint | Consequence |
|-----------|-------------|
| Streaming writes, bounded memory | Append-only JSONL; one serialized event in memory at a time; no document tree |
| Crash tolerance | Every line is self-contained; a truncated tail is *detectable* and ignorable |
| Determinism | Relative `t_ms` timestamps derived from a monotonic clock; no wall-clock reads in the replay path |
| Offline integrity | Replay has no engine, no socket, no `sysinfo`, no network code compiled into its path |
| Privacy by default | No logs, no environment variables, no container command lines, no hostname, no image digests unless asked |
| Forward compatibility | Explicit `v` field and an unknown-`kind` policy that skips rather than fails |
| Bounded files | Size cap, event count cap, and dropped-event accounting |

## 2. File format — `dockpulse.record/1`

JSON Lines: one JSON object per line, UTF-8, `\n` terminated, no BOM, no
embedded newlines (strings are escaped).

### 2.1 Common envelope (every line)

| Field | Type | Required | Meaning |
|-------|------|----------|---------|
| `v` | u8 | yes | schema version of the *envelope*, currently `1` |
| `seq` | u64 | yes | monotonically increasing per file, starting at 1; gaps prove loss |
| `t_ms` | u64 | yes | milliseconds since `header.recorded_at_ms` (relative, monotonic, non-decreasing) |
| `kind` | string | yes | event kind (discriminator) |
| … | | | kind-specific fields flattened at the same level (no nesting wrapper) |

Unknown `kind` → skipped and counted as `ignored_kinds` (not an error). Unknown
*extra* fields → ignored (serde default). Missing required field in a known kind
→ `CorruptLine` (fatal mid-file, warning at EOF).

### 2.2 Kinds

| `kind` | Payload highlights | Cadence |
|--------|-------------------|---------|
| `header` | `schema: "dockpulse.record/1"`, `tool_version`, `recorded_at_ms` (unix), `tick_ms`, `first_seq`, `options{include_logs, stats_every, max_bytes}`, `host{os, arch, logical_cpus, mem_total}` — **no hostname by default** | first line, exactly once |
| `host_metric` | `cpu_pct`, `mem_used`, `mem_total`, `swap_used`, `net_rx_bps`, `net_tx_bps`, `disk_read_bps`, `disk_write_bps`, `load1?`, `per_core?[]` | every tick (or aggregated: see `stats_every`) |
| `inventory` | `containers[] { id12, name, image, state, health?, compose_project?, ports[≤8], started_at_ms?, mem_limit?, restart_count }` | on change + every 30 s |
| `container_stat` | `id12`, `cpu_pct?`, `mem_used?`, `mem_limit?`, `mem_pct?`, `net_rx_bps`, `net_tx_bps`, `blk_read_bps`, `blk_write_bps`, `restart_count`, `reset?` | every tick (`stats_every` divisor) |
| `lifecycle` | `id12`, `event: start\|stop\|die\|restart\|health_status\|oom`, `exit_code?`, `oom_killed?`, `health?`, `at_ms` | immediately |
| `finding` | `rule`, `subject` (`host` or `id12`), `severity`, `state: observed\|suspected`, `title`, `evidence{}` (≤ 8 keys, values ≤ 64 chars), `first_seen_ms`, `last_seen_ms`, `occurrences` | on open and on significant change |
| `dropped` | `channel: app_event\|log_batch\|record_event`, `count`, `window_ms` | every 30 s if non-zero |
| `end` | `reason: duration\|signal\|size_limit\|error`, `last_seq`, `events`, `dropped_total`, `truncated: false` | last line if the recorder finalised |

Reference sample (abridged; field values illustrative, not measurements):

```json
{"v":1,"seq":1,"t_ms":0,"kind":"header","schema":"dockpulse.record/1","tool_version":"0.1.0","recorded_at_ms":1798321351000,"tick_ms":1000,"first_seq":1,"options":{"include_logs":false,"stats_every":1,"max_bytes":67108864},"host":{"os":"linux","arch":"x86_64","logical_cpus":8,"mem_total":16777216000}}
{"v":1,"seq":2,"t_ms":0,"kind":"inventory","containers":[{"id12":"3f2a9c1b4d5e","name":"api-gateway","image":"nginx:1.27","state":"running","restart_count":0,"mem_limit":0}]}
{"v":1,"seq":3,"t_ms":1000,"kind":"host_metric","cpu_pct":41.5,"mem_used":9830000000,"mem_total":16777216000,"net_rx_bps":1200000,"net_tx_bps":340000}
{"v":1,"seq":4,"t_ms":1000,"kind":"container_stat","id12":"3f2a9c1b4d5e","cpu_pct":12.4,"mem_used":220200960,"mem_limit":0,"mem_pct":null,"net_rx_bps":1024,"net_tx_bps":512,"blk_read_bps":0,"blk_write_bps":0,"restart_count":0}
{"v":1,"seq":5,"t_ms":742000,"kind":"finding","rule":"D004","subject":"3f2a9c1b4d5e","severity":"warn","state":"suspected","title":"Possible memory leak","evidence":{"growth_pct":"38","window_s":"600","samples":"42"},"first_seen_ms":612000,"last_seen_ms":742000,"occurrences":1}
{"v":1,"seq":6,"t_ms":900000,"kind":"end","reason":"duration","last_seq":6,"events":6,"dropped_total":0,"truncated":false}
```

### 2.3 Versioning policy

- `header.schema` is the compatibility key. `dockpulse.record/1` is frozen once
  Phase 06 ships; a breaking change requires `/2` and a reader that keeps
  supporting `/1`.
- Additive fields are allowed in `/1` (readers ignore unknown fields).
- New `kind`s are allowed in `/1` (readers skip them).
- Removing or repurposing a field is *breaking* → new major identifier.

## 3. Recording

### 3.1 Selection policy

Recorded by default: `header`, `host_metric`, `inventory` (changes + 30 s),
`container_stat` (every `stats_every` ticks), `lifecycle`, `finding`, `dropped`,
`end`. **Not** recorded: log lines (needs `--include-logs`), container
environment, container command/args, image digests, hostname (needs
`--include-host`), process lists, file paths of the user.

### 3.2 Writer mechanics

| Concern | Decision |
|---------|----------|
| Ordering | `seq` assigned by the producer before enqueue; writer preserves FIFO → file order == seq order |
| Buffering | `BufWriter<File>` 64 KiB; explicit `flush()` every 1 s or 32 KiB |
| Durability | `sync_all()` only on graceful finalise (and per `--fsync` interval if requested); crash tolerance comes from per-line integrity, not fsync |
| Permissions | Unix: `OpenOptions::new().mode(0o600)`; Windows: inherited ACL of the directory, documented |
| Size cap | `--max-bytes` (default 64 MiB) checked against bytes written; on hit → `end{reason:"size_limit"}` + close |
| Failure | Write error → stop, notify once, attempt `end{reason:"error"}`; never retry silently |
| Interruption | SIGINT/`q` → flush + `end{reason:"signal"}`; SIGKILL → no `end`, reader reports `truncated: true` |
| Existing file | Refuse to overwrite unless `--force` (exit 2 otherwise) |
| Path | Parent must exist; `--output -` writes to stdout only when combined with `--format jsonl` and redirects are detected (else exit 2) |

### 3.3 Overhead budget

Recording adds one JSON serialize + one buffered write per selected event. At 1 s
ticks with 100 containers that is ~2 events/s + 100 stat events/s ≈ 100
serializations/s of ≤ 400 B ⇒ well under 1 % of a core `[estimate, to be measured
in Phase 09]`. If Phase 09 measures contention, the recorder may pre-aggregate
stats into 5 s buckets (already supported by `stats_every`).

## 4. Replay

### 4.1 Reader

- Reads the first line, validates `schema` and required header fields.
  Wrong schema → `UnsupportedVersion` (exit 2). Unparseable first line →
  `BadHeader` (exit 2).
- Builds a **bounded index** while streaming: one entry per 500 ms of recorded
  time *or* per 200 events (whichever first), max 50 000 entries. Entries store
  `(t_ms, byte_offset, seq)`.
- Then serves playback from a window: it reads forward from the current offset,
  buffering at most 4 MiB of parsed events (`Vec<RecordEvent>`).
- Backward seek → reopen the file, `seek` to the nearest index offset ≤ target,
  scan forward with rendering suppressed.

### 4.2 Playback state machine

```mermaid
stateDiagram-v2
  [*] --> Ready
  Ready --> Playing: Space
  Playing --> Paused: Space
  Paused --> Playing: Space
  Playing --> Playing: tick × speed advances head
  Playing --> Seeking: ←/→/,/. /t
  Paused --> Seeking: ←/→
  Seeking --> Paused: target reached (always lands paused)
  Playing --> Ended: head > last t_ms
  Ended --> Paused: ←
  Playing --> [*]: q
```

- Head advances by `tick_ms × speed` per UI tick; events with `t_ms ≤ head` are
  applied in file order. Speed ∈ {0.25, 0.5, 1, 2, 4, 8}.
- The playhead is displayed as `mm:ss / mm:ss` plus a `▼` timeline marker.
- Seeking always results in `Paused` (a seek during playback does not silently
  resume; the user decides) — deliberate, to keep evidence navigation sane.
- A gap between consecutive events > `3 × tick_ms` is annotated `gap 4.2s` in the
  timeline so a replay never looks like a hang.

### 4.3 Reuse of live code

Replay feeds the **same** `AppEvent`s and the **same** `update()` reducer the live
monitor uses: `HostMetric` → `AppEvent::HostSample`, `container_stat` →
`AppEvent::ContainerStats`, `finding` → `AppEvent::Finding`. Differences are
limited to: engine health is always `Replay`, the clock is `ManualClock`, and
`Effect`s that would touch the engine are rejected (a recorded incident can never
start a container).

### 4.4 Behaviour guarantees

| Guarantee | How |
|-----------|-----|
| Full offline operation | `replay` command constructs no engine, no host collector, no socket; a test runs it with a `MockEngine`-poisoning guard that panics if constructed |
| Determinism | `ManualClock` + fixed data + no wall-clock formatting beyond `t_ms` → identical frame sequence for identical input |
| No silent data loss | `seq` gaps are surfaced as `gaps: N` in the header area and in `report` |
| Truncation visible | missing `end` ⇒ banner `recording truncated after seq N` |
| Bounded memory | index cap + window cap; no file slurp |
| Fast open | index of a 100 MiB / 1 M-event file built in one pass; target < 2 s `[target, unmeasured]` |

## 5. Demo mode is replay

`dockpulse demo` builds a **fixed** in-memory `Vec<RecordEvent>` (the scenario
below) and plays it through the replay engine at 4× by default. Consequences:

- One implementation of the timeline/playback logic, so demo cannot drift from
  replay.
- `demo --record demo.jsonl` dumps exactly the events that were played, which
  makes the scenario a regression fixture for both writers and readers.
- No Docker, no host, no network — so demo works in CI and in a container with no
  daemon.

### 5.1 Deterministic demonstration scenario (fixed script)

Total: 12 minutes of simulated time, 6 phases, 3 containers
(`api` = `app:2.4.1`, `db` = `postgres:16.3`, `proxy` = `nginx:1.27`).

| Phase | Sim. time | Events | Expected diagnostics |
|-------|-----------|--------|----------------------|
| 1 Normal operation | 0:00–3:00 | host metrics 40 % CPU / 55 % mem; container stats for 3; no lifecycle | none |
| 2 Gradual memory increase | 3:00–7:00 | `api.mem_used` +1.2 % per 10 s from 210 MiB → 512 MiB, `mem_limit` 512 MiB, CPU steady 22 % | D004 `suspected` memory leak at ~6:00 |
| 3 Memory pressure warning | 7:00–8:30 | `api.mem_pct` 88 → 97 %, cpu 30 → 45 %, host mem 71 % | D003 `memory_pressure` warn at 7:20; D004 escalates to `observed` growth |
| 4 OOM termination | 8:30 | `lifecycle{die, exit_code:137, oom_killed:true}` + `container_stat` disappears | D005 `confirmed OOM` crit (engine-reported `oom_killed`) |
| 5 Container restart | 8:31–9:10 | `lifecycle{restart}` ×2 within 40 s, `started_at_ms` changes, counters reset (`reset:true` once), restart_count 1 → 3 | D006 `frequent_restarts` warn at 9:05 |
| 6 Service recovery | 9:10–12:00 | memory resets to 180 MiB and stays flat; host CPU 38 %; health `starting` → `healthy` | findings close (recovery); timeline shows resolved |

The script is authored as a table with explicit tick→value functions
(no RNG at all; see Phase 01 task list) so the exported JSONL is byte-stable.

### 5.2 What the scenario proves

- Trend/leak detection needs no engine and no AI: it is arithmetic over a window.
- `exit 137` is *not* treated as OOM on its own: severity `crit` requires
  `oom_killed == true` from the engine's `die` event (Docker/Podman report it);
  without it the finding stays `possible signal termination` at `warn`.
- Recovery is symmetric: every rule has a documented close condition, shown as
  `resolved` in the timeline.

## 6. Acceptance criteria

Deterministic, runnable, no daemon required. Each is a test in Phase 06.

| ID | Criterion | Test shape |
|----|-----------|-----------|
| R-1 | A recording's `seq` values are strictly increasing by 1 | read fixture, assert |
| R-2 | `t_ms` is non-decreasing and ≤ duration | read fixture, assert |
| R-3 | Round-trip: record a mock session → replay → identical finding set (id, subject, severity, first_seen_ms ± 1 tick) | integration test |
| R-4 | Replaying the same file twice yields identical frame command sequences | capture draw calls via `TestBackend`, compare |
| R-5 | `demo --record demo.jsonl` is byte-identical across runs and platforms (LF endings, no locale) | two runs, `assert_eq!` bytes |
| R-6 | A truncated recording loads with `truncated: true` and no panic | fixture cut mid-line |
| R-7 | A corrupt middle line fails with exit 2 and a line number | fixture with `}` mangled |
| R-8 | An unknown future `kind` is skipped and counted | fixture with `"kind":"telemetry"` |
| R-9 | Replay works with `PATH` cleared, no `DOCKER_HOST`, no daemon, no network namespace access | spawn binary with env scrubbed |
| R-10 | Seeking to any event boundary reproduces the same state as linear playback to that point | property test over a generated fixture |
| R-11 | `report --format json` is valid JSON with a documented schema and no ANSI bytes | parse + byte scan |
| R-12 | `report --format csv` escapes quotes/commas/newlines | fixture with hostile container names |
| R-13 | Recording enforces `--max-bytes` and finalises with `reason:"size_limit"` | mocked sink |
| R-14 | Recording file mode is `0600` on Unix | `stat` in test |
| R-15 | No sensitive fields appear: no `env`, `Cmd`, `hostname`, image digest, log lines | grep fixture bytes |
| R-16 | Recording overhead < 2 % of frame budget at 100 containers | Phase 09 benchmark |

## 7. Failure and edge cases

| Case | Behaviour |
|------|-----------|
| Header says `/2` | exit 2: `recording uses schema dockpulse.record/2; this build supports /1` |
| Zero events after header | replay shows an empty timeline and `0 events`; exit 0 |
| Duplicate `seq` | treated as corrupt (fatal, line number) |
| `t_ms` goes backwards | tolerated with a warning counter (`nonmonotonic: N`) and events applied in file order |
| Huge single line (> 1 MiB) | reader line cap 1 MiB → `CorruptLine` with byte offset |
| Recording while daemon is down | host metrics still recorded; inventory empty; `engine_unavailable` lifecycle note |
| `record` without `--output` | defaults to `./dockpulse-YYYYMMDD-HHMMSS.jsonl` (timestamp from the clock, name only) |
| `record --duration 0` | exit 2, `duration must be at least 1s` |
| Replay a file that is being recorded | allowed; reader stops at the last complete line and reports `truncated` |
| Same container name reused after recreation | identity is `id12`; the name is a label, so two generations never merge |

## 8. Deferred

Compressed (`.jsonl.zst`) recordings, multi-file sessions, binary framing,
remote streaming of a recording, attaching logs by default, incident
diffing/merging, and a `--from/--to` export window. Each is explicitly out of MVP
scope ([Roadmap §Deferred](../../ROADMAP.md)).
