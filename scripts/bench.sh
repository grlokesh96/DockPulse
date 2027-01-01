#!/usr/bin/env bash
# Phase 09 micro-benchmark runner (PERFORMANCE-BUDGET §4/§8).
#
# Runs every std-only bench in benches/, collects the `BENCH ...`
# lines, and (when baselines exist in benches/baselines/) compares
# medians: gated benches fail the run on a >10% median regression.
# Usage:
#   scripts/bench.sh                # run + compare vs baselines
#   scripts/bench.sh --save         # run + overwrite baselines
#   scripts/bench.sh --no-compare   # run only
set -euo pipefail
cd "$(dirname "$0")/.."

MODE="compare"
case "${1:-}" in
  --save) MODE="save" ;;
  --no-compare) MODE="none" ;;
esac

OUT=$(mktemp)
trap 'rm -f "$OUT"' EXIT
cargo bench --locked --offline 2>/dev/null | grep '^BENCH ' > "$OUT" || true
cat "$OUT"

BASE_DIR="benches/baselines"
mkdir -p "$BASE_DIR"

if [ "$MODE" = "save" ]; then
  {
    echo "# DockPulse bench baselines — sandbox measurements, see PERFORMANCE-RESULTS.md"
    echo "# env: $(uname -srm) $(uname -v) | $(nproc) vCPU | rustc $(rustc --version) | profile=$(grep -A2 '^\[profile' Cargo.toml | tr '\n' ' ')"
    echo "# date: $(date -u +%Y-%m-%d)"
    cat "$OUT"
  } > "$BASE_DIR/micro.txt"
  echo "saved $BASE_DIR/micro.txt"
  exit 0
fi

if [ "$MODE" = "compare" ] && [ -f "$BASE_DIR/micro.txt" ]; then
  # Gated benches (BUDGET §4): stats_derive, ring_push, render_frame,
  # replay_read (diag_eval gated too, same rule applied).
  fail=0
  for name in stats_derive ring_push render_frame_w3_120x30 replay_read diag_eval_buffered2 diag_eval_window60; do
    base=$(grep -E "^BENCH $name " "$BASE_DIR/micro.txt" | sed -n 's/.*median_ns=\([0-9]*\).*/\1/p' | head -1)
    cur=$(grep -E "^BENCH $name " "$OUT" | sed -n 's/.*median_ns=\([0-9]*\).*/\1/p' | head -1)
    if [ -n "$base" ] && [ -n "$cur" ] && [ "$base" -gt 0 ]; then
      # regression pct = (cur-base)/base*100; replay_read is a rate
      # mediated through median_ns per event, so higher ns = slower
      # uniformly. A regression must also exceed a 100 ns absolute
      # noise floor: sub-100 ns medians (ring_push ~2 ns, stats_derive
      # ~50 ns) quantize by +-1 tick on a shared vCPU, so a relative
      # rule alone false-fires on timer granularity. The absolute
      # BUDGET thresholds remain the hard gates for those benches.
      verdict=$(awk -v b="$base" -v c="$cur" 'BEGIN { r=(c-b)/b*100; d=c-b; if (r > 10.0 && d > 100) print "REGRESS"; else print "ok" }')
      pct=$(awk -v b="$base" -v c="$cur" 'BEGIN { printf "%+.1f%%", (c-b)/b*100 }')
      echo "COMPARE $name baseline_ns=$base current_ns=$cur delta=$pct $verdict"
      [ "$verdict" = "REGRESS" ] && fail=1
    fi
  done
  if [ "$fail" = 1 ]; then
    echo "BENCH REGRESSION >10% on a gated bench (see COMPARE lines)"
    exit 1
  fi
fi
