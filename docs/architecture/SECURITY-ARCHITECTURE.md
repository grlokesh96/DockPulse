# DockPulse — Security Architecture

Threat model and defensive design. DockPulse runs with the privileges the user
already has; it never requests elevation, never changes system permissions, and
never listens on a network port.

---

## 1. Assets and adversaries

| Asset | Why it matters | Exposure |
|-------|----------------|----------|
| Docker/Podman socket | Effectively root on the host | Read by DockPulse (read-only by default) |
| Container logs | Frequently contain secrets, tokens, PII | Displayed, optionally recorded |
| Recorded incidents | Forensic artefacts shared in tickets/chats | Written to disk, later shared |
| Terminal | Escape sequences can be *executed* by some terminals | Written by DockPulse |
| Host metrics | Low sensitivity, but reveal activity | Displayed |
| Build artefacts | Supply-chain vector | Distributed as releases |

Adversaries considered:

| Adversary | Capability | Goal |
|-----------|-----------|------|
| **Malicious container** | Controls its own name, image tag, log output, exit codes, health text | Escape-sequence injection into the user's terminal; corrupt the recording; fake a diagnosis |
| **Malicious recording file** | Fully controls file bytes | Exploit the parser; forge evidence; cause unbounded memory use |
| **Local attacker (other user)** | Can read world-readable files | Read recorded logs / incident data |
| **Operator mistake** | Types the wrong key | Stop the wrong container in production |
| **Supply-chain attacker** | Compromises a crate or a release | Get code into the binary |

## 2. Trust boundaries

```mermaid
graph TB
  subgraph T1["T1 · trusted: DockPulse core"]
    APP["App state / reducer / rules"]
    UI["ui render"]
  end
  subgraph T2["T2 · semi-trusted: local engine"]
    SOCK["Docker/Podman socket"]
  end
  subgraph T3["T3 · untrusted"]
    META["container names, images, health text, compose labels"]
    LOGS["log bytes (arbitrary binary, escape sequences)"]
    REC["recording files (possibly crafted)"]
    ENV["argv / env vars / config file"]
  end
  T2 -->|"JSON over unix socket"| APP
  META --> APP
  LOGS -->|"sanitize → store"| APP
  ENV -->|"validate"| APP
  REC -->|"validated reader"| APP
  APP --> UI --> TTY["terminal"]
```

Crossing rules:

1. Every string that originates outside T1 is **untrusted data**, sanitized at the
   boundary it enters, and never interpreted.
2. No untrusted string is ever passed to a shell, a path join, or a format string
   slot that grants control (`{}` only; never `format!` with a runtime template).
3. The terminal is an *output sink with side effects*: it receives only sanitized
   text (see §4).

## 3. Socket access and least privilege

| Setting | Behaviour |
|---------|-----------|
| Default (`monitor`) | Read-only API calls: `_ping`, `/version`, `/containers/json`, `/containers/{id}/stats`, `/containers/{id}/logs`, `/containers/{id}/json`, `/events` |
| `--allow-actions` | Adds `POST /containers/{id}/start|stop|restart`; requires confirmation; never enables delete/prune/exec/kill/cp/build |
| Missing socket | Host-only mode, exit 0, actionable notice |
| `EACCES` / HTTP 403 | Notice with remediation (`add the user to the docker group`, or the rootless Podman socket path); **never** suggests `sudo`, changing permissions, or `chmod` |
| `tcp://` endpoints | Allowed only with an explicit `--host` and a warning (`unencrypted TCP daemon`), because it widens the trust boundary beyond the local machine |
| TLS/SSH endpoints | **Not supported** in MVP (Bollard features `ssl`/`ssh` stay disabled): keeps binary small and avoids shipping a TLS stack with its own CVE surface |
| Socket path override | `DOCKER_HOST` / `--host` accepted; path is validated (absolute, exists, is a socket) before use |

DockPulse cannot reduce the privilege of a socket it is given; the documented
recommendation is a **read-only socket proxy** (`:ro` bind mount for the container
image, or a socket proxy in front of the daemon) — the same pattern `oxker`
documents.

## 4. Terminal escape injection

Container logs and names are attacker-controlled. Mitigations, in order:

1. **Sanitizer at ingest** (`logs::sanitize`): strip `ESC ]` (OSC, incl.
   window-title/clipboard writes `OSC 52`), `ESC P` (DCS), `ESC _` (APC),
   `ESC ^` (PM), CSI sequences, single-character escapes, and all C0 controls
   except `\n` and `\t`; normalize `\r\n` → `\n`; reject lone `\x9b`/`\x9d`
   (8-bit CSI/OSC).
2. **Second sanitizer at render** for every untrusted string (names, images,
   compose labels, health text, evidence values): the same function, applied to
   the already-clean store — cheap defence in depth against a missed path.
3. **No `Text::from` of raw bytes**: only `&str` that has passed the sanitizer.
4. **Truncation before storage** (4 KiB/line) so a single line cannot be used to
   pad the screen or force a long render.
5. **Tests** assert that a table/panel string never contains `\x1b`, and that a
   hostile fixture renders identically to its sanitized form.

Residual risk (documented, not fixed): a terminal that interprets text *without*
escape sequences (bidi overrides, homoglyph spoofing of container names) can still
mislead. Mitigation: the details panel always shows the container **ID prefix**
next to the name, and `--ascii` neutralizes ambiguous glyphs.

## 5. Sensitive data handling

| Data | Default | Opt-in |
|------|---------|--------|
| Log lines in recordings | **excluded** | `--include-logs` (with a printed warning) |
| Container env vars | never read (`inspect` projection excludes `Config.Env`) | — |
| Command lines/args | never read | — |
| Hostname | excluded from recordings | `--include-host` |
| Image digests | excluded | — |
| Host network names/IPs | excluded | — |
| User paths in error messages | shown (needed for diagnosis), never in recordings | — |

Redaction for `--include-logs`: best-effort pattern scrub for
`(?i)(authorization|token|password|secret|api[_-]?key)\s*[:=]\s*\S+` → `***`.
This is **explicitly documented as best-effort** and not a guarantee; the warning
printed when enabling logs says so. No regex crate is added for it: the matcher is
a hand-written case-insensitive scanner over the line (tested, linear time).

## 6. Recording and report files

| Control | Implementation |
|---------|----------------|
| Permissions | Unix `0600` at creation (`OpenOptions::mode`); Windows inherits directory ACL |
| No overwrite | existing path → exit 2 unless `--force` |
| Size bound | `--max-bytes` (default 64 MiB) prevents disk exhaustion |
| Line bound | 1 MiB max per line on read; write path truncates evidence values |
| Path handling | No symlink following on write (`OpenOptions::create_new` when `!force`); refuses paths inside `/proc`, `/sys`, `/dev` |
| Crafted file safety | Reader validates schema first, caps line length, caps index size, caps window buffer; deep nesting is impossible (flat envelope); no recursion |
| Report output | stdout only; `--output` never writes outside the given path; no temp files |

## 7. Input validation summary

| Input | Validation |
|-------|-----------|
| `--duration` | `Ns/Nm/Nh`, 1 s … 24 h |
| `--output` | non-empty, absolute or relative, parent exists, not a directory, extension advisory |
| `--host` | `unix://`, `npipe://`, `tcp://host:port` (warn), absolute paths validated |
| `--refresh` | 250 ms … 60 s |
| `--history-samples` | 10 … 600 |
| `--max-bytes` | 1 KiB … 1 GiB |
| `--format` | `json`, `csv`, `jsonl`, `text` (per command allow-list) |
| `--fail-on` | `unhealthy`, `critical`, `any` |
| config file | `deny_unknown_fields`, typed, ranges clamped with warnings, max 1 MiB, no includes/`!` tags (TOML features disabled) |
| env vars | same parsers as flags; invalid → exit 2 naming the variable |
| container id from CLI | must match `^[0-9a-f]{4,64}$` before any API call |
| action targets | re-resolved via `inspect` immediately before the call; id **and** state re-validated; mismatch → abort with a notice |

## 8. Supply chain and release integrity

| Control | Plan |
|---------|------|
| Dependency audit | `cargo-audit` (RustSec) weekly in CI + on every PR touching `Cargo.lock` |
| Policy gate | `cargo-deny` (allow-list of licences: MIT/Apache-2.0/BSD/ISC/Zlib; duplicate-version deny; source allow-list: crates.io only) |
| Lockfile | Committed; CI uses `--locked` everywhere |
| MSRV policy | Pinned `rust-version`; CI job on MSRV |
| SBOM | `cargo-cyclonedx` per release, attached as `dockpulse-<ver>.cdx.json` |
| Checksums | `SHA256SUMS` per release; documented verification command |
| Signing | Optional Sigstore/cosign keyless signing of release archives (Phase 10, behind availability of CI identity) |
| Artifact provenance | GitHub Actions OIDC provenance attestation (optional, Phase 10) |
| Reproducibility | `--locked` + fixed toolchain + `SOURCE_DATE_EPOCH` documented; binary reproducibility not claimed |
| Unsafe code | `#![forbid(unsafe_code)]` in our crate (no FFI needed); transitive unsafe is out of our control and noted in `cargo-geiger` output (report only, not a gate) |
| Minimal features | Every dependency uses `default-features = false` plus an explicit feature list ([Technology Evaluation](../planning/TECHNOLOGY-EVALUATION.md)) — fewer enabled code paths, fewer advisories |

## 9. Actions (`--allow-actions`) safety design

Even though actions are optional and deferred to Phase 08, the invariants are
fixed now:

1. Actions are unreachable without the flag: the keymap entry does not exist and
   the menu is not renderable (not merely hidden).
2. Two-step: select in menu → confirmation dialog showing **name, id12, image,
   current state, and the exact API call** to be made; focus defaults to Cancel.
3. Immediately before the call: `inspect` the container and verify the id and
   state still match what the dialog showed; if anything changed → abort.
4. One request at a time; no retries for state-changing calls (retrying a
   non-idempotent `restart` is worse than failing).
5. Excluded forever: `DELETE`, `prune`, `kill`, `pause` of a daemon-wide scope,
   `exec`, `cp`, `build`, `image pull`, `system df --prune`, and any automatic
   remediation by the diagnostics engine.
6. Actions are logged in the recording as `lifecycle`-adjacent `action` events
   (Phase 08 adds the kind; `/1` readers skip unknown kinds by design).

## 10. Denial-of-service / resource exhaustion (self-inflicted or hostile)

| Vector | Defence |
|--------|---------|
| Log flood from one container | dual cap, batch cap, `try_send` drops |
| 10 000 containers | inventory hard cap 1024 rows + LRU eviction + notice |
| Pathological recording (1 M events) | index cap and streaming window |
| 1 MiB JSON line | line cap → corrupt line |
| Daemon hangs (accepts, never answers) | per-request timeout; sweep deadline; UI unaffected |
| `SIGSTOP`-ed terminal / closed pty | write error → fatal path → cleanup attempted |
| Config file with 100k keys | 1 MiB file cap + `deny_unknown_fields` |

## 11. Security testing strategy

| Test | Phase |
|------|-------|
| Sanitizer corpus: OSC 52 clipboard write, DCS, 8-bit CSI, nested escapes, 1 MiB line, invalid UTF-8 | 04 |
| Render-side assertion: no `\x1b` can reach the buffer from untrusted fields | 04 |
| Recording redaction: secrets in logs are not written without `--include-logs`; with it, the scrubber marks them | 06 |
| Crafted recording corpus (bad header, version 2, dup seq, backwards `t_ms`, 2 MiB line, unknown kind, truncated tail) | 06 |
| File permission test (0600) and no-overwrite test | 06 |
| Action guard tests: flag absent → no API call; state changed → abort | 08 |
| `cargo-audit` + `cargo-deny` in CI | 10 |
| Fuzz target for the recording reader (cargo-fuzz, optional, `#[ignore]`d by default) | 10 stretch |

## 12. Out of scope (explicit)

- Multi-user authorisation, RBAC, audit logging for compliance.
- Encrypting recordings (the user's disk encryption is the control; `0600` is the
  app-level control). A `--encrypt` option is deliberately **not** planned: it
  would require key management and a crypto dependency.
- Anti-malware scanning of log content.
- Privilege separation/dropping privileges (DockPulse needs none it does not
  already have).
