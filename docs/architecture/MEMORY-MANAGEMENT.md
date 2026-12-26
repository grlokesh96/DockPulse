# DockPulse — Memory Management

Goal: **bounded**, **predictable**, **measured** memory. Every byte the program
can grow is owned by a structure with a declared cap, and every cap is asserted
in a test.

Labels: `[measured]` = taken from a real run; `[estimate]` = arithmetic from
type sizes and known allocations (`size_of` reasoning, not a profiler run);
`[assumption]` = depends on a platform/runtime behaviour we have not verified.

---

## 1. Ownership model in one screen

```text
main
 └── App (boxed, moved into the event loop)
      └── AppState                      // sole mutable owner of all runtime data
           ├── HostHistory   Vec<HostSample> cap 60          (fixed)
           ├── ContainerTable Vec<ContainerRow> cap 1024     (grow on demand, shrink never)
           │     └── ContainerRow { Arc<str> name, image, id, metrics ring }
           ├── LogStore      RingBuffer<LogLine> 500 lines / 512 KiB
           ├── DiagState     HashMap<(RuleId, SubjectId), Tracker> cap 512
           ├── IncidentTimeline Vec<FindingRef> cap 256
           └── UiState       selection/scroll/filter (bounded strings)
      └── Effects ── mpsc ──► producer tasks (own only per-task scratch)
```

Rules that keep this true:

1. **No `Rc`/`RefCell` for state.** `Arc` is used only for immutable shared
   payloads crossing a channel (`Arc<HostSample>`, `Arc<str>` for interned names)
   and for cancellation tokens/config.
2. **Interning.** Container names and images are `Arc<str>` interned once per
   inventory reconcile, so 100 rows share one copy of `nginx:1.27-alpine`
   instead of 100 `String`s. Measured saving is an estimate: a 24-byte image
   string × 100 rows ≈ 2.4 KiB, trivial; the real win is avoiding per-tick clones.
3. **No clone per frame.** `ui::render` takes `&UiState`; the only owned value in
   the render path is a `String` reused via a `Formatter` for numeric formatting
   or `Span::raw(&'static str)` for labels.
4. **Reuse buffers.** The log decoder owns one `Vec<u8>` line buffer for its
   stream lifetime and clears it per line instead of allocating per line; the
   recorder serializes into one reusable `Vec<u8>`.
5. **Bounded channels.** `mpsc::channel(1024)` for `AppEvent`, 256 for log
   batches, 256 for recorder events. `try_send` everywhere except the input
   thread (which uses `blocking_send` deliberately, so a wedged UI backpressures
   *the keyboard*, not memory).
6. **Capacity from config, fixed at construction.** History rings are allocated
   once with `with_capacity(history_samples)` (default 60, max 600, validated).

## 1.1 Ownership, borrowing, and lifetimes in practice

| Concern | Rule in this codebase |
|---------|----------------------|
| Ownership | Values are created where they are needed and moved once: a collector builds a payload and sends it; the loop receives and stores what it needs. Nothing is shared by reference across tasks. |
| Borrowing | `ui::render(&UiState)` and `diag::evaluate(&DiagInputs<'_>)` take shared borrows; they cannot mutate state by construction. Mutating APIs (`update`) take `&mut AppState` and are only called from the loop. |
| Lifetimes | No lifetime parameter appears in a public type except the borrowed-input structs (`DiagInputs<'_>`, `UiState<'_>`). If a signature needs `impl Trait + 'a` gymnastics, the code is wrong for this design. |
| Zero-copy | Log text and container names live in `Arc<str>`; slices (`&str`) are used for parsing, filtering and rendering. `to_string()` is reserved for values that must outlive their source (notices, evidence). |
| Cloning | `Arc::clone` is cheap and allowed; deep `Vec`/`String` clones of state are forbidden (they appear only in tests for comparison). |
| Immutable snapshots | Payloads crossing channels are `Arc<T>` or owned `Vec`s that the receiver treats as immutable. The UI never mutates what it renders. |
| Mutability creep | `&mut` is confined to `App`, the collector structs and the writer; anything else exposing `&mut self` on shared state is a review failure. |

No `unsafe`, no self-referential structs, no `Pin` beyond what Tokio needs, no
`Rc` cycles (there are no `Rc`s), so the leak classes that usually accompany
manual memory management do not exist here.

## 2. Buffer strategy

| Structure | Choice | Rationale |
|-----------|--------|-----------|
| Host history | `Vec<HostSample>` + `head` index (ring) | one allocation; contiguous iteration for sparklines |
| Trend data | `Vec<f32>` pairs (cpu, mem) per container, 60 samples | 8 B × 60 = 480 B/container instead of a full snapshot per sample (~1.2 KiB) |
| Log store | `VecDeque<LogLine>` + running byte total | natural FIFO eviction on both caps |
| Container table | `Vec<ContainerRow>` + `HashMap<ContainerId, u32>` index | O(1) reconcile, stable render order, no per-tick sort allocation (sort indices instead) |
| Diagnostics | `HashMap` of small trackers | sparse by nature (few rules × few subjects) |
| Replay index | `Vec<IndexEntry { offset: u64, t_ms: u32 }>` packed | 12 B/entry via `#[repr(C)]`? → keep 16 B natural alignment, 50 000 × 16 B = 800 KiB cap |
| JSON | `serde_json` into a reusable `Vec<u8>` | no `Value` tree anywhere: `Value` would triple memory for a 64 KiB event |

Deliberately avoided: `serde_json::Value` in hot paths, `String` concatenation in
render, `Vec` growth in per-tick code, `format!` in loops.

## 3. Per-component budget

Estimates for the reference workload: `120×30` terminal, 100 running containers,
60 host samples, 500 log lines, diagnostics enabled.

| Component | Budget | Basis |
|-----------|--------|-------|
| Binary text/rodata resident pages | ~1.5–3 MiB | `[measured]` 1 202 760 B stripped binary (Phase 00). Phase 03+ with Tokio/Bollard/sysinfo is `[estimate]` 4–6 MiB on disk, of which maybe 2–3 MiB is touched at idle. |
| Rust runtime + thread stacks | 0.3 MiB | main thread stack is virtual (8 MiB) but resident use is small `[assumption]`; input thread 8 KiB requested stack |
| Tokio current-thread runtime | ~0.1 MiB | task slots + reactor; multi-thread(2) adds ~0.1–0.2 MiB/thread `[estimate]` |
| Ratatui buffers (2 × 120×30 cells) | ~0.18 MiB | 3 600 cells × ~24 B × 2 `[estimate]` |
| HostHistory (60 samples, 32 cores) | ~0.10 MiB | per sample: ~120 B fixed + 32 × 4 B cores ≈ 250 B |
| ContainerTable (100 rows) | ~0.08 MiB | row ≈ 400 B invariant + 480 B trend ring ≈ 0.9 KiB → 90 KiB |
| PrevSample map (100) | ~0.01 MiB | 96 B each |
| LogStore | 0.55 MiB | 512 KiB cap + 500 × ~48 B overhead |
| DiagState | 0.03 MiB | ≤ 512 × 256 B cap, realistically ~20 trackers |
| IncidentTimeline | 0.02 MiB | 256 × 80 B |
| Channels (1024 AppEvent slots) | 0.10 MiB | enum size ~96 B worst case (Vec payload is a pointer) `[estimate]` |
| Recorder | 0.07 MiB | 64 KiB buffer + 256 queued event headers |
| Replay index (replay mode only) | 0.8 MiB | 50 000 × 16 B, only while replaying |
| Allocator slack/fragmentation | 15 % of live | glibc/mimalloc behaviour `[assumption]` |
| **Total (monitor, 100 containers)** | **≈ 3.3 MiB heap+code, target RSS ≤ 15 MiB** | leaves ~11 MiB of headroom for glibc arenas, page tables, and the /proc reads |

Interpretation: the **15 MiB idle RSS** target is achievable with margin, and the
binding constraint is not our data structures but allocator arenas and thread
stacks `[assumption]`. Proposed *tighter* internal budget (Phase 09 gate):
**RSS ≤ 12 MiB idle, ≤ 20 MiB at 100 containers**, with `--history-samples`
reduction as the documented mitigation at 500 containers.

Scale check at 500 containers: table 0.45 MiB, prev 0.05 MiB, trends 0.24 MiB →
still < 1 MiB. The 500-container risk is CPU and socket count, not memory.

## 4. Allocation discipline

| Rule | Enforcement |
|------|-------------|
| No allocation in `update()` except bounded pushes (log/trend ring) | review + `dhat`-style audit deferred to Phase 09; code review checklist now |
| No allocation in `ui::render` other than transient `String`s for numbers | review; `format!` restricted to header/footer, called ≤ 6×/frame |
| No `format!` inside per-row render loops | use `Span::raw` + precomputed labels; violates clippy? no — add `#[deny(clippy::format_in_format_args)]` and a review rule |
| Zero-copy string handling | `&str` slices from owned `String` storage; `Arc<str>` for shared labels; never `to_string()` then `clone()` |
| Reuse buffers | per-task scratch `Vec<u8>` / `String` declared as a field, `clear()` not `drop()` |
| Fixed-capacity collections | `Vec::with_capacity(cap)` + explicit truncation; no unbounded `HashMap::insert` (caps enforced with `if len == cap { evict }`) |

## 5. Leak and growth defences

| Hazard | Defence |
|--------|---------|
| Unbounded history | ring with fixed capacity; capacity is not derived from uptime |
| Log flood | dual cap (lines + bytes) + batch cap + `try_send` drops |
| Container churn (thousands of short-lived containers) | inventory reconcile removes rows not seen in `2 × inventory_interval` and evicts their `PrevSample`/trackers; `ContainerTable` hard cap 1024 with LRU eviction of non-running rows and a visible notice |
| Diagnostics on churning subjects | tracker cap 512, LRU by `last_seen` |
| Orphaned tasks | every spawned task is owned by a `JoinSet` *or* holds a `CancellationToken` child; `shutdown` drains the `JoinSet` |
| Channel growth | all bounded; producers use `try_send` |
| Replay reading a huge file | streaming reader + index cap + window buffer cap; never `read_to_end` |
| Recorder queue growth | bounded 256 + `dropped` counter |
| Escape-sequence explosion in logs | sanitizer is linear, strips before storing, line truncated at 4 KiB |
| Deadlock | Impossible by construction: there are no locks (ADR-0007); the only blocking waits are bounded channels in the app loop. |
| Race between producer generations | Payloads carry `epoch`/`gen`; stale ones are discarded by the reducer instead of being applied out of order. |
| Allocator fragmentation from a churn-heavy log ring | `VecDeque` of `Arc<str>` lines replaced wholesale on eviction; if Phase 09 shows RSS creep, move the ring to a single `Vec<u8>` arena with offsets |

## 6. Verification plan

| Check | Method | Gate |
|-------|--------|------|
| Static caps exist | unit tests assert `len ≤ cap` after N pushes | every phase |
| No growth over time | 2 h soak at 1 s ticks with 100 containers (mock engine); RSS sampled every 10 s | Phase 09 |
| Steady-state allocator behaviour | `valgrind --tool=massif` or `/proc/self/smaps_rollup` sampling in soak | Phase 09 |
| No per-frame leak | render 10 000 frames of a fixed state; RSS delta < 1 % | Phase 09 |
| Log flood resilience | 1 MiB/s of synthetic log lines for 60 s; RSS stays under 512 KiB + slack | Phase 04 |
| Channel saturation | producer 10× faster than consumer; assert drops counted, RSS flat | Phase 04 |

## 7. Explicit non-goals

- No custom global allocator in MVP (jemalloc/mimalloc add binary size and a
  build dependency; revisit only if Phase 09 shows arena bloat).
- No memory-mapped recording files.
- No arena/pool allocation framework; the few hot buffers are plain `Vec`s.
