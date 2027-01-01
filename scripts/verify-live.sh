#!/usr/bin/env bash
# Live verification checklist for issue #25: everything that needs a
# real Docker/Podman daemon (or a full Rust toolchain), in one run.
#
# Usage:  scripts/verify-live.sh
#
# Sections report PASS / FAIL / SKIP and the script exits non-zero
# only on FAIL. Missing tools (rustfmt/clippy/audit/deny/docker/
# podman/script) report SKIP with the reason — run this on a machine
# with a real daemon + full toolchain for the complete matrix.
# Read-only: nothing here mutates containers or the host.
set -uo pipefail
cd "$(dirname "$0")/.."

PASS=0; FAIL=0; SKIP=0
ok()   { PASS=$((PASS+1)); echo "PASS  $*"; }
bad()  { FAIL=$((FAIL+1)); echo "FAIL  $*"; }
skip() { SKIP=$((SKIP+1)); echo "SKIP  $*"; }
section() { echo; echo "== $* =="; }

DAEMON_DETECTED=0

section "Toolchain checks"
if command -v cargo >/dev/null 2>&1; then
  if cargo fmt --all -- --check >/dev/null 2>&1; then
    ok "cargo fmt --check"
  else
    bad "cargo fmt --check (run: cargo fmt --all)"
  fi
  if cargo clippy --locked --all-targets --all-features -- -D warnings >/dev/null 2>&1; then
    ok "cargo clippy -D warnings"
  else
    bad "cargo clippy -D warnings"
  fi
  if command -v cargo-audit >/dev/null 2>&1; then
    if cargo audit --deny warnings >/dev/null 2>&1; then ok "cargo audit"; else bad "cargo audit"; fi
  else
    skip "cargo audit (cargo-audit not installed)"
  fi
  if command -v cargo-deny >/dev/null 2>&1; then
    if cargo deny check >/dev/null 2>&1; then ok "cargo deny check"; else bad "cargo deny check"; fi
  else
    skip "cargo deny check (cargo-deny not installed)"
  fi
else
  skip "all cargo checks (cargo not found)"
fi

section "Daemon detection"
if command -v docker >/dev/null 2>&1 && docker ping >/dev/null 2>&1; then
  ok "docker daemon reachable ($(docker --version 2>/dev/null | head -1))"
  DAEMON_DETECTED=1
else
  echo "      docker: not reachable"
fi
if command -v podman >/dev/null 2>&1 && podman ping >/dev/null 2>&1; then
  ok "podman daemon reachable ($(podman --version 2>/dev/null | head -1))"
  DAEMON_DETECTED=1
else
  echo "      podman: not reachable"
fi
for sock in /var/run/docker.sock /run/docker.sock /run/podman/podman.sock \
            "${XDG_RUNTIME_DIR:-/nonexistent}/podman/podman.sock"; do
  if [ -S "$sock" ]; then echo "      socket present: $sock"; DAEMON_DETECTED=1; fi
done
if [ "$DAEMON_DETECTED" = 0 ]; then
  echo "      no daemon detected — live sections will SKIP (or fail if forced)"
fi

section "Live engine test (discovery + ping + list + inspect + stats)"
if command -v cargo >/dev/null 2>&1; then
  EXPECT_ENV=()
  if [ "$DAEMON_DETECTED" = 1 ]; then EXPECT_ENV=(DOCKPULSE_LIVE_EXPECT=1); fi
  if env ${EXPECT_ENV[@]+"${EXPECT_ENV[@]}"} cargo test --locked --test live_engine -- --ignored --nocapture > /tmp/dockpulse-live-test.log 2>&1; then
    ok "live_engine ignored test"
    grep -E "live engine:|ping:|list:|inspect\[0\]|stats\[0\]|SKIP" /tmp/dockpulse-live-test.log | sed 's/^/      /' || true
  else
    bad "live_engine ignored test (see /tmp/dockpulse-live-test.log)"
    tail -15 /tmp/dockpulse-live-test.log | sed 's/^/      /'
  fi
else
  skip "live_engine test (cargo not found)"
fi

section "Startup timing (engine-ready leg)"
BIN="target/release/dockpulse"
if [ ! -x "$BIN" ] && [ -x "${BIN}.exe" ]; then BIN="${BIN}.exe"; fi
if [ -x "$BIN" ] && command -v script >/dev/null 2>&1; then
  timeout 8 script -qec "$BIN --print-startup-timing" /dev/null > /tmp/dockpulse-startup.log 2>&1 || true
  LINE=$(sed $'s/\033\\[[0-9;?]*[a-zA-Z]//g' /tmp/dockpulse-startup.log | grep -E "startup_timing" | head -2 | tr '\n' ' ' || true)
  if [ -n "$LINE" ]; then
    ok "startup_timing captured: $LINE"
    case "$LINE" in
      *engine_ready_ms=-*) echo "      NOTE: engine leg still '-' (no engine answered before first frame or at all)" ;;
      *) echo "      engine-ready leg measured live" ;;
    esac
  else
    skip "startup_timing capture (no line in /tmp/dockpulse-startup.log)"
  fi
else
  skip "startup_timing capture (need $BIN built + util-linux script)"
fi

section "Summary"
echo "PASS=$PASS FAIL=$FAIL SKIP=$SKIP"
if [ "$DAEMON_DETECTED" = 0 ]; then
  echo "NOTE: no daemon was detected on this machine — live results above are necessarily incomplete (issue #25)."
fi
[ "$FAIL" = 0 ]
