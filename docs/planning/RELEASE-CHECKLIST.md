# DockPulse v1.0.0 — release checklist

The production release is published **only** when every box below is
checked. Preparing this checklist and opening the release PR does not
authorize publishing.

## Gates (must be green on the exact release commit)

- [ ] `cargo fmt --all -- --check`
- [ ] `cargo check --locked --all-targets`
- [ ] `cargo clippy --locked --all-targets --all-features -- -D warnings`
- [ ] `cargo test --locked`
- [ ] `cargo build --locked --release`
- [ ] `cargo audit --deny warnings`
- [ ] `cargo deny check`
- [ ] CI green on Linux, Windows, macOS + MSRV job (`.github/workflows/ci.yml`)

## Artefacts

- [ ] Release-candidate workflow run (`release.yml`, `workflow_dispatch`,
      `publish=false`) green for all five targets
- [ ] SBOM generated (`dockpulse.cdx.json`, CycloneDX from `Cargo.lock`)
- [ ] `SHA256SUMS` generated after packaging and verified (`sha256sum -c`)
- [ ] Clean-install smoke from an extracted archive: `--version`,
      `--help`, interactive quit, one headless command
- [ ] No secrets, certificates, private keys, or local config in any archive

## Signing

- [ ] Optional keyless cosign signature over `SHA256SUMS` produced by the
      publish job, or its absence recorded in the release notes.
      No long-lived signing secret exists in this repository.

## Documentation

- [ ] `README.md`, `ROADMAP.md`, `PROGRESS.md`, `CHANGELOG.md` consistent
- [ ] Compatibility matrix matches executed checks only
- [ ] Release notes (`.github/release-notes/v1.0.0.md`) match the artefacts

## Publication (approval-gated)

- [ ] Release PR reviewed and approved; PR **not** auto-merged by tooling
- [ ] Tag/workflow_dispatch publish approved in the `production-release`
      GitHub Environment
- [ ] After publishing: re-download assets from the release, re-verify
      `SHA256SUMS`, confirm `--version` output, then announce in-repo only
