#!/usr/bin/env bash
# Phase 09 scale runner (PERFORMANCE-BUDGET §2): W0/W1/W2/W3 idle
# profiles against MockEngine via examples/perf_scale. Prints SCALE
# lines to stderr; also runs the host-sample probe and the
# channel-injected input-latency probe.
# Usage: scripts/bench_scale.sh [seconds-per-workload]
set -euo pipefail
cd "$(dirname "$0")/.."

SECONDS="${1:-12}"
cargo build --locked --offline --release --example perf_scale

./target/release/examples/perf_scale host --samples 100
for n in 0 10 50 100 500; do
  ./target/release/examples/perf_scale scale --containers "$n" --seconds "$SECONDS"
done
./target/release/examples/perf_scale scale --containers 100 --seconds "$SECONDS" --record
./target/release/examples/perf_scale inputlatency --seconds 30
