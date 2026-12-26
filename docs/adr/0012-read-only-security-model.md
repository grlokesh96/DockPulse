# ADR-0012: Read-only by default

Requested identifier: ADR-011 · Status: **accepted**

## Context

Whoever reads the Docker socket effectively has root on the host. Monitoring
tools are often run "just to look" on production hosts by people who should not
be able to stop containers. DockPulse also displays attacker-controlled text
(container names, logs) in a terminal.

## Problem

How do we make the safe behaviour the default, make the dangerous behaviour
visibly opt-in, and prevent terminal-level injection — without requesting new
privileges?

## Decision

1. **Read-only by default.** `monitor`, `demo`, `record`, `replay`, `report`,
   `check` perform GET-only API calls. The action code paths are unreachable
   without `--allow-actions`.
2. **Explicit opt-in + confirmation.** With `--allow-actions`, lifecycle
   operations (`start`, `stop`, `restart`) require a menu selection *and* a
   confirmation dialog that defaults to Cancel, showing name, id12, image, current
   state, and the exact call. Immediately before the call the container is
   re-inspected and the id/state re-validated.
3. **Permanently excluded:** delete, prune, kill, exec, cp, build, pull, and any
   automatic remediation by diagnostics.
4. **No privilege escalation.** DockPulse never suggests `sudo`, never changes
   permissions, never writes to the socket's directory, and reports `EACCES` with
   remediation guidance (group membership or rootless socket path).
5. **Terminal output is treated as an untrusted sink.** All externally sourced
   strings pass through a sanitizer at ingest and again at render; C0/CSI/OSC/DCS
   sequences are stripped.
6. **Privacy-preserving recordings.** No logs, env, cmdline, hostname, or digests
   by default.

## Alternatives

| Alternative | Why not |
|-------------|---------|
| Actions enabled by default (like some TUIs) | One keystroke away from stopping production; unacceptable default for the target audience. |
| `--allow-actions` without confirmation | Mis-key risk is the dominant failure mode in TUIs; confirmation is cheap. |
| Requiring a separate socket-proxy setup to monitor | Good hardening advice (documented), but demanding it would make the tool hard to adopt; read-only API usage is the pragmatic default. |
| Trusting logs as-is | Escape-sequence injection is a real, demonstrated class of attack against terminal emulators. |
| Adding an allow-list of containers for actions | Extra configuration for marginal safety over the two-step confirm; deferred. |

## Advantages

- The default posture is safe on a production host and defensible in review.
- The confirmation dialog shows exactly what will happen, which also documents
  the API surface.
- Sanitising at two layers means a single missed call site cannot leak an escape
  sequence.

## Disadvantages

- Actions are less convenient (two steps).
- Sanitising strips legitimate colour from container logs (acceptable: correctness
  over fidelity; a `--raw-logs` escape hatch is explicitly rejected).

## Consequences

- Phase 08 cannot ship actions without the guard tests (flag absent → no call;
  state changed → abort).
- Any new untrusted string field must be added to the sanitizer's render path and
  the "no `\x1b` in buffer" test.
- Documented residual risks: bidi/homoglyph spoofing, best-effort secret
  redaction.

## Validation

- Phase 04: sanitizer corpus + render assertions.
- Phase 06: recording content audit (R-15) and file permissions (R-14).
- Phase 08: action guard tests and a manual check that the default build cannot
  reach `POST`.
