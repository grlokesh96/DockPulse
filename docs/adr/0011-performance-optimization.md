# ADR-0011: Performance and release-optimisation strategy

Requested identifier: ADR-010 · Status: **decided in Phase 09** (sandbox
matrix; see the outcome note at the end and
[PERFORMANCE-RESULTS.md](../planning/PERFORMANCE-RESULTS.md) §4)

## Context

Budgets: < 10 MiB binary, < 15 MiB idle RSS, < 1 % idle CPU, < 200 ms startup,
p95 input < 100 ms, 100+ containers. Phase 00 measured only the binary size
(1 202 760 B) `[measured]`; everything else is unmeasured.

## Problem

Which release-profile settings and dependency choices meet the budgets without
breaking terminal cleanup or compile-time ergonomics — and how do we decide with
measurements rather than folklore?

## Decision

Start from a conservative, verified profile and only change it when a measurement
justifies the cost:

```toml
[profile.release]
panic = "unwind"        # required for terminal restoration on panic [verified]
strip = true            # [verified] no .symtab in the Phase 00 binary
lto = "thin"            # candidate; measure build time and size delta
codegen-units = 1       # candidate; measure build time cost
opt-level = "s"         # candidate; compare against 3 for CPU-sensitive paths
```

Phase 09 runs a matrix (opt-level `3`/`s`/`z` × LTO thin/fat/off ×
codegen-units 1/16) and records binary size, wall-clock build time, and benchmark
results in [Performance Budget](../planning/PERFORMANCE-BUDGET.md). Selection rule:
choose the smallest binary that does not regress any hot benchmark by > 5 %.

Non-negotiable: `panic = "unwind"` stays. `panic = "abort"` would shrink the
binary further but would break the guaranteed terminal restoration verified in
Phase 00 — a broken terminal is worse than 200 KiB.

## Alternatives

| Alternative | Trade-off |
|-------------|-----------|
| `panic = "abort"` | Smaller/faster, but the alternate screen and raw mode can be left behind on a panic. Rejected. |
| `opt-level = "z"` | Smallest; often 5–20 % slower on integer/parsing work; only if `s` still misses 10 MiB (it will not, by estimate). |
| Fat LTO | Best runtime; slowest builds (minutes); only if thin LTO + cgu=1 misses a budget. |
| `build-std` / nightly | Rejected: keeps MSRV on stable, avoids nightly churn. |
| Custom global allocator | Rejected for MVP (size + dependency). |
| Dynamic linking to system libs | Rejected: hurts single-binary portability. |

## Advantages

- Every change is measurement-gated, so the profile cannot silently regress the
  terminal guarantee.
- Feature-level optimisation (`default-features = false` everywhere) attacks size
  at the source rather than at the linker.
- Benchmarks exist per risky path (stats math, ring buffers, rendering, replay
  read), so optimisations are attributable.

## Disadvantages

- `codegen-units = 1` and LTO significantly increase release build time; CI must
  cache and only build release on tagged/pr flows.
- Optimisation matrix costs engineer time (Phase 09 budget).

## Consequences

- Any change to `panic` or `strip` requires re-running the terminal-restoration
  tests on all three platforms.
- `cargo bloat` reports are attached to Phase 09 output so dependency size is
  attributable to a crate.
- Regression detection: benchmarks stored per-phase baseline; > 10 % regression on
  `stats_derive`, `ring_push`, or `render_frame` blocks the PR.

## Validation

- Phase 00 `[measured]` binary size and `[verified]` panic/cleanup behaviour.
- Phase 09: full matrix + soak + profile; acceptance numbers recorded in
  PERFORMANCE-BUDGET.md with hardware, OS, and method.

## Phase 09 outcome (2027-01-01, sandbox)

Matrix measured (details in PERFORMANCE-RESULTS.md §4): default
5,522,528 B; +thin LTO 5,519,208 B (−3 KiB, neutral — not adopted);
`opt-level="s"` 4,768,464 B but render +58 % / replay +39 % (rejected
per the selection rule); `codegen-units=1` 4,619,816 B (−16.4 %) at
parity on gated benches across 3× repeated medians (**adopted**).
`panic="unwind"` + `strip=true` unchanged; terminal-restoration suite
re-run green under the adopted profile. Regression gate implemented
in `scripts/bench.sh` (>10 % median, 100 ns noise floor; baselines in
`benches/baselines/micro.txt`).
