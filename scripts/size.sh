#!/usr/bin/env bash
# Phase 09 binary-size measurement (PERFORMANCE-BUDGET §5):
# `stat` bytes of the stripped release binary; no `strip`/`upx`/post
# tools (ADR-0011: no post-processing tools). Prints one SIZE line.
set -euo pipefail
cd "$(dirname "$0")/.."

BIN="${1:-target/release/dockpulse}"
bytes=$(stat -c %s "$BIN")
mib=$(awk -v b="$bytes" 'BEGIN { printf "%.3f", b / 1048576 }')
echo "SIZE file=$BIN bytes=$bytes mib=$mib"
