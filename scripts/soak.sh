#!/usr/bin/env bash
# Phase 09 soak driver (PERFORMANCE-BUDGET §2 W3 + MEMORY-MANAGEMENT §6):
# builds the scale harness and runs it in soak mode, streaming
# `SOAK t_s=<s> rss_kb=<n>` lines every 10 s to the given CSV.
# Duration is governed by the harness process (kill to stop); the
# documented soak is 2 h at 100 mock containers, 1 s stats cadence.
# Usage: scripts/soak.sh [containers] [csv-path]
set -euo pipefail
cd "$(dirname "$0")/.."

CONTAINERS="${1:-100}"
CSV="${2:-target/perf/soak.csv}"
mkdir -p "$(dirname "$CSV")"
cargo build --locked --offline --release --example perf_scale
echo "soak_csv=$CSV containers=$CONTAINERS started=$(date -u +%FT%TZ)"
./target/release/examples/perf_scale soak --containers "$CONTAINERS" 2>"$(dirname "$CSV")/soak.err" | tee "$CSV"
