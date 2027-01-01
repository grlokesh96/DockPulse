## Summary

<!-- What changes and why. For release PRs: link the audit in PROGRESS.md / docs/planning/RELEASE-AUDIT.md. -->

## Gates

- [ ] `cargo fmt --all -- --check`
- [ ] `cargo check --locked --all-targets`
- [ ] `cargo clippy --locked --all-targets --all-features -- -D warnings`
- [ ] `cargo test --locked`
- [ ] `cargo build --locked --release`
- [ ] `cargo audit --deny warnings` and `cargo deny check` (dependency changes)

## Documentation truth pass

- [ ] No README/ROADMAP claim exceeds what was measured/exercised in this PR
- [ ] `PROGRESS.md` updated if verification status changed
- [ ] Compatibility matrix updated only for platforms actually exercised
- [ ] No secrets, certificates, or local configuration added
