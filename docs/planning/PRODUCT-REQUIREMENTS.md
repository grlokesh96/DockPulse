# DockPulse — Product Requirements

Tagline: *Your containers. Your terminal. Complete visibility.*

Status: planning baseline for Phases 01–10. Phase 00 is implemented.
Labels: `[verified]` = checked against the repository or upstream source;
`[assumption]` = believed but not verified; `[estimate]` = arithmetic/judgement.

---

## 1. Who it is for

| Persona | Primary job | What they do today | DockPulse's promise |
|---------|-------------|--------------------|---------------------|
| DevOps Engineer | "Is the host or a container the problem?" | `htop` + `docker stats` in two panes | One screen: host, containers, logs |
| SRE / On-call | "What happened at 02:14?" | Scroll chat/`journalctl`, re-ask colleagues | Record the incident, replay it offline, share the file |
| DevSecOps Engineer | "Did anything change?" | Ad-hoc scripts, read-only socket concerns | Read-only by default, no privileged changes |
| Platform Engineer | "Can I standardise the toolbox?" | Mix of Go/Python tools in base images | One ≤ 10 MiB static binary per platform |
| Backend Developer | "Why is my service OOMing?" | `docker logs -f` + guesswork | Rule-based diagnostics with evidence, stated as observed vs suspected |
| SysAdmin / Homelab | "Keep it light on a small VPS" | btop/ctop | Bounded memory, < 1 % idle CPU |
| Cloud Engineer | "Give me machine-readable output" | `docker ps --format json` | `check`/`report` with stable JSON/CSV and exit codes |

Non-goals: Kubernetes operators, multi-host fleets, alert routing, dashboards for
a browser, image/volume management, CI orchestration.

## 2. Differentiators (ranked)

1. **Offline incident replay** — record on the host, replay anywhere with no
   Docker, no network, no root; `demo` is the same engine with a scripted
   scenario. No mainstream TUI in the comparison set offers this.
2. **Diagnostics with evidence and honest epistemics** — rules state *observed*
   facts separately from *suspected* causes, with windows, thresholds, cooldowns,
   and recovery conditions. No AI, no cloud.
3. **One binary, two runtimes' worth of visibility** — host metrics and container
   metrics in one process with bounded memory (competitors are either
   host-only, container-only, or an interpreter/daemon).
4. **Automation-grade CLI** — `check` and `report` with exit codes 0/1/2, stable
   JSON/CSV, clean stdout for CI.
5. **Read-only by default with a defended terminal** — deliberate security
   posture, including escape-sequence sanitisation of untrusted container output.

## 3. Competitive analysis

Sources are listed in §9. Statements about other tools' features are from their
documentation/READMEs and from the cited secondary comparisons; **we did not
benchmark any competitor** and make no performance claims about them.

| Capability | htop | btop | ctop | lazydocker | oxker | bottom | Glances | `docker stats` | **DockPulse (planned)** |
|-----------|------|------|------|-----------|-------|--------|---------|----------------|--------------------------|
| Host CPU/mem/disk/net | Yes | Yes (+GPU) | No | Partial (via container stats) | No | Yes | Yes (+sensors) | No | Yes |
| Per-container CPU/mem | No | No | Yes | Yes | Yes | No | Yes (plugin) | Yes | Yes |
| Docker | No | No | Yes | Yes | Yes | No | Yes | Yes | Yes |
| Podman | No | No | No | No (Docker socket) | Docker-compatible only | No | Via Docker-compatible socket | Docker CLI only | Planned (Phase 08), compat API |
| Real-time logs | No | No | Yes | Yes | Yes | No | No | `docker logs` separately | Yes, sanitised + bounded |
| Rich TUI | Basic | High | High | High | High | High | Web/TUI modes | No TUI | High |
| Resource footprint | Very low | Low | Low | Moderate (Go, heavier UI) | Low (Rust) | Low | Higher (Python) | Negligible (one-shot) | Very low (target) |
| Offline incident replay | No | No | No | No | No | No | No (export only) | No | **Yes — flagship** |
| Rule-based diagnostics | No | No | No | No | No | No | Basic/alerts | No | **Yes, with evidence** |
| Automation output | Flags/format | No | No | No | No | No | Export to TSDB | `--format` | **`check`/`report` JSON+CSV, exit codes** |
| Cross-platform | Linux/macOS/BSD | Linux/macOS | Linux/macOS/Win | Linux/macOS/Win | Linux/macOS/Win | Linux/macOS/Win | All | All with Docker | Planned: Win11/Linux/macOS |
| Install simplicity | Distro pkg | Distro pkg | Single binary | Single binary/brew | Single binary/cargo | Single binary | pip/container | Built in | Single binary (no runtime) |
| Destructive ops | Kill/renice | Kill | stop/rm | Heavy (rm/rebuild/prune) | start/stop/rm | Kill | No | stop/rm | **Read-only; 3 guarded ops** |

### 3.1 Pain points observed (documented in the comparison sources)

| Pain | Evidence / source | DockPulse response |
|------|-------------------|--------------------|
| "What was happening *before* the crash?" — every container TUI shows only *now* | [1][3][5] note ctop/lazydocker/`docker stats` retain no history beyond the live view | Record → replay → report |
| Host vs container context requires two tools | [1][2] describe btop/htop for host and ctop/lazydocker for containers | One screen, one keymap |
| Diagnosis is manual guesswork from a spike | [3] walks through manually correlating stats and logs to find an OOM | Rules with evidence + timeline |
| Management-heavy TUIs invite accidents | [1][2] note lazydocker's rm/rebuild/prune power | Read-only default, 3 confirmed actions |
| Socket access is a security concern | [1] explicitly advises read-only socket mounts; [2] praises oxker's read-only mount option | Read-only API usage, no privilege changes |
| Python/Go runtimes inflate images and memory | [1][2] mention "no runtime dependencies" as oxker's selling point; Glances needs Python | Single Rust binary, no runtime |

### 3.2 Features worth prioritising

Host+container single screen; live logs with search/pause; diagnostics;
record/replay/report; `check` for CI; bounded memory; read-only default.

### 3.3 Features to avoid

Image/volume/network management, `exec` shells, multi-host fleets, Kubernetes,
image building, prune/delete, web UI, alerting transports, plugin system,
telemetry, login/auth, background daemon.

### 3.4 Lightweight opportunities

Unicode sparklines instead of graph libraries; JSONL instead of a database;
`sink`-free rate math; a single stats sweep with a semaphore instead of a
goroutine/PID per container; no embedded web server (a whole class of CVEs and
dependencies disappears).

## 4. Functional requirements

Numbering is stable and referenced by phase documents and tests.

### 4.1 Host monitoring (FR-H)

| ID | Requirement | Priority |
|----|-------------|----------|
| FR-H-01 | Total CPU utilisation, 1 s cadence | must |
| FR-H-02 | Per-core utilisation (up to 256 cores displayed, rest aggregated) | should |
| FR-H-03 | Memory used/total + percentage | must |
| FR-H-04 | Swap used/total where supported | should |
| FR-H-05 | Disk usage per mount (top N by usage, `--mounts`) | must |
| FR-H-06 | Disk I/O rates (read/write B/s) | should |
| FR-H-07 | Network throughput per interface (aggregate + detail) | must |
| FR-H-08 | Uptime and boot time | should |
| FR-H-09 | OS/distribution and kernel version in the header/help | should |
| FR-H-10 | Load average where supported; `—` on Windows | should |
| FR-H-11 | 60-sample history with sparklines | must |
| FR-H-12 | Unsupported metric renders `—` and is documented per platform | must |

### 4.2 Container monitoring (FR-C)

| ID | Requirement | Priority |
|----|-------------|----------|
| FR-C-01 | ID (12-char), name, image, state, health | must |
| FR-C-02 | CPU % via cgroup deltas with `online_cpus` normalisation | must |
| FR-C-03 | Memory used, limit, % (cache-subtracted; `∞` when unlimited) | must |
| FR-C-04 | Network rx/tx and block read/write as rates | must |
| FR-C-05 | Restart count, uptime, exit code | must |
| FR-C-06 | Port mappings and Compose project grouping | should |
| FR-C-07 | Filter by state/health/project/text; sort by any metric column | must |
| FR-C-08 | Container details panel (bounded key set, no raw inspect dump) | must |
| FR-C-09 | 100+ containers with bounded concurrency and a visible sample interval | must |
| FR-C-10 | Counter reset / restart / unlimited-memory / missing-value handling | must |
| FR-C-11 | Per-container trend history for the selected container | should |

### 4.3 Logs (FR-L)

| ID | Requirement | Priority |
|----|-------------|----------|
| FR-L-01 | Follow stdout+stderr for the selected container | must |
| FR-L-02 | Timestamps (source or receive time), toggleable | must |
| FR-L-03 | Pause/resume, scroll, wrap toggle | must |
| FR-L-04 | Case-insensitive substring search with next/prev | must |
| FR-L-05 | Retention caps: 500 lines / 512 KiB, 4 KiB per line | must |
| FR-L-06 | Invalid UTF-8 → replacement chars, counted | must |
| FR-L-07 | Escape-sequence sanitisation (CSI/OSC/DCS/APC/C0) | must |
| FR-L-08 | Switching containers cancels the previous stream; no mixing | must |
| FR-L-09 | Multi-container log view (pinned, ≤ 4) — deferred | could |

### 4.4 Actions (FR-A) — Phase 08, opt-in

| ID | Requirement |
|----|-------------|
| FR-A-01 | Unreachable without `--allow-actions` |
| FR-A-02 | `start`, `stop`, `restart` only; confirmation required |
| FR-A-03 | Re-inspect (id + state) immediately before the call |
| FR-A-04 | No delete, prune, kill, exec, cp, build, pull |
| FR-A-05 | Diagnostics never remediate automatically |

### 4.5 Diagnostics (FR-D)

| ID | Requirement |
|----|-------------|
| FR-D-01 | 10 documented rules (see [Rules table](#5-diagnostics-rules)) |
| FR-D-02 | Each rule: window, min samples, threshold, severity, cooldown, recovery |
| FR-D-03 | Observed facts separated from suspected causes |
| FR-D-04 | Exit 137 alone is never "confirmed OOM" |
| FR-D-05 | Findings recorded and replayable; `report` summarises them |
| FR-D-06 | Hysteresis so a rule does not flap |

### 4.6 Recording/replay/report/check (FR-R)

| ID | Requirement |
|----|-------------|
| FR-R-01 | `record --duration --output` writing JSONL `/1` streaming |
| FR-R-02 | Bounded file size, dropped-event counters, interrupted-recording finalisation |
| FR-R-03 | `replay` fully offline with play/pause/speed/seek/timeline |
| FR-R-04 | `demo` deterministic scenario, optionally recorded |
| FR-R-05 | `report --format json|csv` from a recording |
| FR-R-06 | `check --fail-on …` with exit 0/1/2 for CI |
| FR-R-07 | No sensitive fields by default (logs/env/cmd/hostname/digests) |

## 5. Diagnostics rules

| ID | Rule | Inputs | Window / min samples | Severity | Recovery | Cooldown |
|----|------|--------|----------------------|----------|----------|----------|
| D001 | Container CPU saturation | `cpu_pct` | 30 s / 20 | warn | 10 consecutive < 70 % | 120 s |
| D002 | Host CPU saturation | host `cpu_pct` | 30 s / 20 | warn | 10 < 70 % | 120 s |
| D003 | Container memory pressure | `mem_pct` (skip unlimited) | 15 s / 10 | warn at ≥ 85 %, crit ≥ 95 % | 10 < 80 % | 120 s |
| D004 | Possible memory leak (**suspected**) | `mem_used` growth | 300 s / 30 | info→warn | growth stops + 20 % drop | 300 s |
| D005 | OOM termination | `lifecycle{die,oom_killed}` / exit 137 | event-driven | crit if `oom_killed`, else info "possible signal" | container restarts healthy | 60 s |
| D006 | Frequent restarts | `restart_count` deltas | 600 s / 2 | warn at ≥ 3 | no restarts for 600 s | 300 s |
| D007 | Unhealthy container | `health.status` | 3 consecutive | warn | 3 consecutive healthy | 120 s |
| D008 | Unexpected exit | `exit_code != 0` and not OOM | event-driven | warn | container running 60 s | 120 s |
| D009 | Disk capacity pressure | per-mount `used_pct` | 60 s / 5 | warn ≥ 85 %, crit ≥ 95 % | 10 samples < 80 % | 600 s |
| D010 | Persistently underutilised | `cpu_pct`, `mem_pct` | 3600 s / 60 | info (opt-in) | utilisation rises | 3600 s |

### 5.1 Recommended investigation steps (shown in the details panel, never executed)

| Rule | Hint shown |
|------|-----------|
| D001 | Compare with sibling replicas; check for a busy loop or a cold-started instance |
| D002 | Identify the top containers by CPU; check for a runaway batch job |
| D003 | Compare `mem_used` against the limit; check heap settings and request concurrency |
| D004 | Plot the trend; correlate with traffic; look for unbounded caches or retained buffers |
| D005 | Read the `die` event evidence; confirm the limit; check for a leak (D004) or a burst |
| D006 | Read exit codes across restarts; check liveness/readiness probes and dependencies |
| D007 | Read the healthcheck output in the container logs; check start period and timeouts |
| D008 | Read the last log lines before exit; check the entrypoint and config mounts |
| D009 | Identify the mount and the largest consumers; check log rotation and volume growth |
| D010 | Confirm it is intentional (idle replica, sidecar); consider scaling down |

Rule invariants: no rule mutates state, proposes an action, or claims a cause;
each finding carries ≤ 8 evidence keys; each is attributed to `host` or an
`id12`; every rule is individually disableable in config.

## 6. CLI contract

```text
dockpulse [monitor] [--read-only|--allow-actions] [--host <ep>] [--refresh <dur>]
          [--theme <auto|dark|light|no-color>] [--ascii] [--no-alt-screen] [--mouse]
dockpulse demo [--record <path>] [--speed <x>]
dockpulse record [--duration <dur>] [--output <path>] [--include-logs] [--max-bytes <n>] [--force]
dockpulse replay <file|-> [--speed <x>] [--from <t>]
dockpulse check [--fail-on <unhealthy|critical|any>] [--format <text|json>] [--window <dur>]
dockpulse report <file> --format <json|csv|text> [--output <path>]
dockpulse --help | --version
```

| Aspect | Contract |
|--------|----------|
| Defaults | `monitor`; read-only; `--refresh 1s`; theme auto; history 60 |
| Precedence | flags > `DOCKPULSE_*` env > `./dockpulse.toml` > user config > defaults |
| Env | `DOCKPULSE_HOST`, `DOCKPULSE_REFRESH`, `DOCKPULSE_THEME`, `DOCKPULSE_LOG`, `NO_COLOR`, `DOCKER_HOST` (read, not set) |
| Interactive guard | TUI commands require stdin+stdout TTY → else exit 2 with guidance `[verified]` |
| Exit codes | `0` ok · `1` confirmed policy violation (`check`) · `2` invalid input / missing evidence / engine failure / non-TTY |
| stdout purity | machine formats emit only the document; warnings go to stderr; no progress, no ANSI |
| JSON schema | `{"schema":"dockpulse.report/1","tool_version":…,"recording":{…},"host":{…},"containers":[…],"findings":[…],"gaps":[…],"completeness":"complete|truncated"}` |
| CSV schema | header row `container,image,stat,value,unit` for metrics; separate section rows `finding,rule,severity,subject,first_seen_ms,last_seen_ms,evidence`; RFC 4180 quoting, `\n` line endings |
| Non-interactive | `check`, `report`, `demo --record` never open the alt screen |
| CI example | `dockpulse check --fail-on critical --format json > check.json` |

## 7. Non-functional requirements

| ID | Requirement | Target | Verified by |
|----|-------------|--------|-------------|
| NFR-01 | Release binary | < 10 MiB | Phase 09 |
| NFR-02 | Idle RSS | < 15 MiB (internal goal 12) | Phase 09 |
| NFR-03 | Idle CPU | < 1 % of one core | Phase 09 |
| NFR-04 | Startup to first frame | < 200 ms | Phase 09 |
| NFR-05 | Input latency p95 | < 100 ms | Phase 09 |
| NFR-06 | Containers | 100+ at 1 s target cadence | Phase 09 |
| NFR-07 | History | 60 samples default | Phase 02 |
| NFR-08 | Log retention | 500 lines / 512 KiB | Phase 04 |
| NFR-09 | Dependencies | no DB, no cloud, no daemon, no AI | every phase |
| NFR-10 | Offline | demo/replay/report never touch a socket | Phase 06 |
| NFR-11 | Security | read-only default, sanitised terminal output, `0600` recordings | Phases 04/06/08 |
| NFR-12 | Platforms | Windows 11, Ubuntu/Debian/Fedora/Arch, macOS 13+ | Phase 10 |

## 8. Scope

**MVP (v0.1.0)** — Phases 01–06: dashboard, host metrics, Docker monitoring, logs
+ config, diagnostics, record/replay/report-lite (`report` lands in Phase 07 but
the reader is in Phase 06).

**v1.0.0** — + Phase 07 (`check`, `report`), Phase 09 (performance gates), Phase
10 (release).

**Post-1.0** — Podman hardening, guarded actions, mouse, multi-log pinning,
compressed recordings, `.deb`/`.rpm`/Homebrew/Scoop manifests, Prometheus export
(rejected for 1.0: it adds a server).

**Never** — multi-host, Kubernetes, web UI, image management, auto-remediation.

## 9. References

Secondary comparisons (read 2026-12-26, qualitative only):
[1] linuxhandbook.com — "Open Source Tools … Docker Workflow" (lazydocker/oxker/ctop capabilities, read-only socket guidance).
[2] thetechbasket.com — "Best TUI Apps for Linux Developers" (btop/oxker/glances scope).
[3] sumguy.com — "ctop and lazydocker" (ctop maintenance status, workflow pain, OOM hunting).
[5] dash0.com — "Monitoring Container Resource Usage with Docker Stats" (cumulative counters, cache subtraction, no history).

Authoritative references to consult during implementation: Docker Engine API docs
(`/containers/{id}/stats`, `/events`, log multiplexing), Podman docs (compatible
API + rootless sockets), `sysinfo` docs (platform-specific metric support),
Ratatui/Crossterm docs, Tokio docs. No competitor performance numbers are claimed
anywhere in this repository.

## 10. Open product questions

| ID | Question | Owner decision point |
|----|----------|---------------------|
| PQ-1 | Should `record` also be startable from inside `monitor` (`R` key)? | Phase 06 |
| PQ-2 | Default `stats_every` for recordings at 100+ containers (1 vs 2)? | Phase 06 measurement |
| PQ-3 | Is `check` allowed to use a recording instead of a live engine (`check --from file`)? | Phase 07 (planned: yes) |
| PQ-4 | Should the demo run at 4× or real time by default? | Phase 01 |
