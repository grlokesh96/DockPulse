# DockPulse — Concurrency Model

Target: a 1 s refresh, ≤ 1 % idle CPU, ≤ 100 ms p95 input latency, and 100+
containers, with **one async runtime, one event loop, and a bounded number of
tasks**.

---

## 1. Runtime selection

| Option | Verdict |
|--------|---------|
| `current_thread` | **Recommended default.** Every task is I/O-bound or short CPU work. One poller thread means no cross-thread wakeups, minimal memory, and deterministic scheduling for tests (`start_paused`). |
| `multi_thread(N)` | Deferred to a Phase 09 measurement. It only pays off if CPU-bound work (stats parsing at 500 containers, JSON serialization) exceeds one core. Cost: `N` extra threads, extra RSS, nondeterministic tests. |
| No runtime (threads + channels) | Rejected: we would reimplement timeouts, cancellation, and non-blocking socket I/O that Bollard requires (`bollard` is Tokio-native). |
| `smol`/`async-std` | Rejected: Bollard's transport is Tokio-based; mixing executors is not worth it. |

Required Tokio features (and explicitly nothing else):

```toml
tokio = { version = "1", default-features = false,
          features = ["rt", "macros", "sync", "time", "net", "io-util"] }
```

| Feature | Why |
|---------|-----|
| `rt` | runtime + `spawn_blocking` (blocking pool is part of `rt`) |
| `macros` | `select!`, `#[tokio::main]`, `#[tokio::test]` |
| `sync` | `mpsc`, `watch`, `Semaphore`, `oneshot` |
| `time` | `interval`, `timeout`, `sleep`, `Instant` |
| `net` | unix sockets / TCP for hyper (pulled in by Bollard) |
| `io-util` | `AsyncRead`/`AsyncWrite` used by log-stream decoding |

**Deliberately disabled:** `full`, `fs` (file I/O happens in `spawn_blocking`
with `std::fs`), `signal` (Phase 00 already uses `signal-hook`, which keeps the
existing verified behaviour and avoids a second SIGINT path — see
[ADR-0005](../adr/0005-async-runtime-selection.md)), `process`, `parking_lot`,
`rt-multi-thread` (only if Phase 09 adopts it), `test-util` (dev-dependencies may
enable it for `start_paused`, which does not affect the release binary).

## 2. Task inventory

| Task | Count | Owner | Cancellation | Blocking? |
|------|-------|-------|--------------|-----------|
| App event loop (main) | 1 | `main` | returns on quit | no |
| Crossterm input reader | 1 OS thread | `terminal::input` | `AtomicBool` + 50 ms poll timeout | yes (by design) |
| Host collector | 1 | `collect::host` | parent token | `spawn_blocking` for sysinfo |
| Inventory poller | 1 | `collect::inventory` | parent token | no |
| Stats sweeper | 1 per sweep, ≤ 8 concurrent | `collect::stats` | token + per-request `timeout` | no |
| Engine event reader | 1 (0 if engine disabled) | `collect::events` | token | no |
| Log stream | 1 per active stream (≤ 4) | `logs::stream` | child token per stream | no |
| Recorder writer | 1 (0 unless recording) | `record::writer` | token + flush deadline | `spawn_blocking` |
| Replay reader | 1 (replay only) | `replay::reader` | token | no |

Upper bound: **8 + 4 + 3 = 15** live tasks (plus blocking-pool threads, max 2 in
release config), independent of container count. That bound is the whole point:
100 containers does **not** mean 100 tasks.

## 3. Channel map

| Channel | Type | Capacity | Producer policy | Consumer policy |
|---------|------|----------|-----------------|-----------------|
| `events` | `mpsc<AppEvent>` | 1024 | `try_send` (input thread may `blocking_send`) | drain ≤ 256 per iteration, then yield |
| `effects` | `mpsc<Effect>` | 64 | app loop `try_send` | producer tasks `recv` |
| `logs` | `mpsc<LogBatch>` | 256 | `try_send`, drop counted | drained into ring |
| `record` | `mpsc<RecordEvent>` | 256 | `try_send`, drop counted | writer task |
| `engine_health` | `watch<EngineHealth>` | 1 (latest) | sweeper/poller | app loop (also mirrored into events) |
| `shutdown` | `CancellationToken` | n/a | main | every task |

Why `watch` for health: the UI only needs the latest value, and late-joining
tasks (e.g. a re-created log stream) must be able to read it without replaying
history. Everything else uses `mpsc` because each event matters individually.

`oneshot` is used only for the "flush finished" acknowledgement at shutdown.

## 4. The loop

```rust
// shape, not final code
loop {
    tokio::select! {
        biased;                                  // input first: latency matters most
        Some(ev) = events.recv() => { changed |= reduce(&mut state, ev, &mut effects); }
        _ = frame_timer.tick(), if changed || forced => { draw(); changed = false; }
        _ = shutdown.cancelled() => { state.quit = true; }
        _ = tick.tick() => { reduce(&mut state, AppEvent::Tick(clk.now_tick()), &mut effects); }
    }
    dispatch(effects, &mut tx).await;
    if state.quit { break; }
}
```

- `biased` ensures a queued keystroke is handled before a metric batch: input
  latency does not depend on how many containers reported.
- The frame branch has a guard (`changed || forced`) so an idle terminal produces
  **zero** frames — idle CPU is dominated by one `wake` per second.
- `tick` uses `MissedTickBehavior::Delay` (not `Burst`): after a suspend/resume
  the UI must not fire 300 ticks in a row. Missed ticks are counted in state and
  shown as `gaps` (they are also recorded, because a gap explains a flat graph).
- Rendering happens in the same task as `update()` but *after* the queue drain, so
  a 5 ms frame can never delay an incoming event by more than one frame.

## 5. Avoiding blocking on the runtime thread

| Work | Placement | Why |
|------|-----------|-----|
| `sysinfo` refresh | `spawn_blocking` | reads `/proc`, `WMI`; can take 10–60 ms on Windows `[assumption]` |
| JSONL writes + `sync_all` | `spawn_blocking` inside a dedicated writer task | `sync_all` can take 100 ms+ on spinning disks |
| JSONL reads (replay) | `spawn_blocking` reader that feeds a bounded channel | keeps replay of a 200 MiB file off the loop |
| `ratatui` draw | main task | it is a memory copy + one `write_all` to stdout |
| Crossterm `event::poll` | dedicated OS thread | it is a blocking syscall by nature |
| Config parse at startup | main, before runtime | one-shot, < 1 ms |

Anything that touches the filesystem or a `sysinfo` handle goes through the seam
`spawn_blocking`, never inline.

## 6. Cancellation, timeouts, retries

| Concern | Policy |
|---------|--------|
| Cancellation | One root `CancellationToken`; children for log streams and per-sweep work. Cancellation is cooperative and *checked* at await points; `select!` arms race with `cancelled()` where a request may be in flight. |
| Request timeout | 5 s engine list/inspect, 5 s stats, 10 s logs connect, 2 s log idle (reconnect if silent longer), 500 ms `_ping`. |
| Retry | Transport/`5xx`/timeout → retry with backoff. `404` → drop the container row. `403`/`EACCES` → no fast retry (30 s) + remediation notice. |
| Backoff | 1 s → 2 → 4 → 8 → 16 → 30 s cap, ±20 % jitter (deterministic in tests via injected RNG seed), reset on first success. |
| Sweep overrun | Abandon remaining futures via the sweep token; count `dropped_sweeps`; do not queue the next sweep behind the unfinished one. |
| Slow consumer | `try_send` + drop counters, never `await` on a full queue from a producer. |
| Duplicate requests | A per-container `in_flight: HashSet<ContainerId>` in the sweeper prevents two concurrent stats calls for the same container; a sweep in progress suppresses a new sweep. |
| Shutdown deadlines | Recorder flush 2 s; `JoinSet` drain 3 s; terminal cleanup always runs afterwards. Second signal → immediate cleanup. |
| Panic isolation | `catch_unwind` in the app loop's reducer path (as in Phase 00) so the guard still restores the terminal; a panicking *task* propagates through `JoinSet` and is reported as an error, not a hang. |

## 7. Error recovery and reconnection

```mermaid
stateDiagram-v2
  [*] --> Healthy
  Healthy --> Failing: request error / timeout
  Failing --> Failing: error count < 3 (keep data, mark stale)
  Failing --> Backoff: error count ≥ 3 or socket error
  Backoff --> Probe: sleep(backoff)
  Probe --> Healthy: ping + sweep ok (epoch += 1)
  Probe --> Backoff: still failing (backoff × 2, cap 30 s)
  Backoff --> [*]: cancelled
  Failing --> Healthy: success
```

`epoch += 1` on every transition into `Healthy` matters: all `PrevSample`
baselines, in-flight sweeps, and log streams from the old epoch are invalidated,
which is what prevents "counter reset" spikes and stale rows after a daemon
restart.

## 8. Determinism for tests

- `Clock` trait (`RealClock` / `ManualClock`) is the only source of time.
- Backoff uses an injected `Jitter { seed }` so retry schedules are reproducible.
- `#[tokio::test(start_paused = true)]` for loop/timing tests; the runtime and
  timers never sleep for real.
- No test depends on a live daemon; the `MockEngine` scripts latency, failures,
  and disconnects.

## 9. Open measurement (Phase 09)

| Question | Method | Decision rule |
|----------|--------|---------------|
| Is `current_thread` enough at 100 containers? | `cargo bench` + 10 min soak, measure loop stall (`tick_lag` p99) and CPU | if `tick_lag` p99 > 200 ms or CPU > 1 %, evaluate `rt-multi-thread` with 2 workers |
| Is `spawn_blocking` for sysinfo hitting pool limits? | count concurrent blocking jobs (assert ≤ 2); measure refresh p95 | if p95 > 40 ms, move host sampling to a dedicated `std::thread` |
| Does the semaphore limit of 8 saturate the daemon at 500 containers? | sweep duration vs limit (4/8/16) | choose the smallest limit meeting the sample-interval target |
| Does `biased` starve the tick branch under continuous input? | stress test with a synthetic key storm | if ticks are missed, alternate the bias per iteration or use `select!` without bias |

## 10. Responsiveness proof sketch (100+ containers)

Input latency is the time from key event to drawn frame. Its path is:
input thread → `blocking_send` (queue 1024) → `biased` select → `reduce()` (pure,
O(rows) at worst, no I/O) → frame throttle (≤ 33 ms) → draw. Nothing on that path
awaits a network call, a file, or a lock. The only way a keystroke is delayed is
if the loop is inside `draw()` (bounded by terminal write throughput, typically
< 5 ms for a 160×50 diff) or if 256 queued events are being drained (bounded,
O(256) small reductions). Hence p95 input latency is bounded by the frame budget,
not by engine latency — which is the property the architecture is built to
preserve.
