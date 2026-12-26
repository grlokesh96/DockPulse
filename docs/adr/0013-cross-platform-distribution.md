# ADR-0013: Cross-platform distribution

Requested identifier: ADR-012 · Status: **provisional** (Phase 10)

## Context

Priority order: Windows 11, Ubuntu Linux (and other major distributions), macOS.
Users install via package managers or by downloading a binary; CI runs on
GitHub Actions. Terminal behaviour, socket paths, and metric sources differ
substantially per platform.

## Problem

How do we ship one binary per platform, with predictable installation and
verifiable artefacts, while keeping native behaviour honest (no pretending a
metric exists where it does not)?

## Decision

1. **Targets:** `x86_64-unknown-linux-gnu` (+ `aarch64-unknown-linux-gnu`),
   `x86_64-pc-windows-msvc`, `aarch64-apple-darwin` + `x86_64-apple-darwin`.
   Musl static builds are **deferred** (documented, not promised).
2. **Artefacts per release:** `dockpulse-<ver>-<target>.tar.gz`/`.zip`,
   `SHA256SUMS`, SBOM (`cargo-cyclonedx`), optional cosign signature. No installer
   binaries, no daemon, no service files.
3. **Install paths:** `cargo install --locked --path .` (from source),
   `cargo binstall` (once a release exists), Homebrew tap and Scoop manifest are
   **Phase 10 stretch**; direct download is the baseline.
4. **Engine endpoints:** unix socket (`/var/run/docker.sock`, `DOCKER_HOST`),
   Windows named pipe (`//./pipe/docker_engine`), Podman sockets per platform.
   TCP endpoints allowed only with an explicit warning.
5. **Unsupported metric reporting:** missing platform metric → `—` in the UI, a
   `Option::None` in the data model, and a documented row in the compatibility
   matrix. No fabricated zeros.
6. **CI:** a matrix job per target (build + clippy + tests where a runner exists);
   Windows/macOS-specific tests are `#[cfg]`-gated and never silently skipped
   without a matrix note.

## Alternatives

| Alternative | Why not |
|-------------|---------|
| Distribute only via `cargo install` | Excludes most of the target audience (SysAdmins, SREs) who do not have Rust installed. |
| Docker image as the primary distribution | Contradicts "no daemon/no runtime"; mounting the host socket into a container is a security downgrade, though it remains a documented convenience option. |
| Musl static as the default Linux build | Cross-compiling with `sysinfo`/`openssl`-free stack is plausible, but `sysinfo`'s `/proc` usage and timezone/locale paths need per-target verification; deferred rather than promised. |
| Nightly features / `build-std` | Breaks the stable MSRV promise. |
| Installer/MSI/pkg | Out of scope for a TUI; adds signing infrastructure and size. |

## Advantages

- Release artefacts are simple, inspectable, and verifiable without a package
  manager.
- Honest capability matrix prevents "works on my machine" claims.
- Same source, same features, per-target builds → reproducible behaviour.

## Disadvantages

- No automatic updates (deliberate; users control their versions).
- Four+ build targets multiply CI time.
- Windows named-pipe and console behaviour needs real-hardware verification that
  CI may not fully cover.

## Consequences

- `PROGRESS.md` and the compatibility matrix must mark `planned / verified /
  unsupported` truthfully, per platform.
- Any new dependency must be checked for Windows + macOS support before being
  added (part of the dependency review checklist).

## Validation

- Phase 10: build all targets; run `--version`, `--help`, `demo` (non-interactive
  parts) on each; publish sizes; verify `SHA256SUMS`; document the manual TUI
  smoke checklist for Windows 11 and macOS.
