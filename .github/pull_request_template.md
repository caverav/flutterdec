## Summary

Describe what changed and why.

## Validation

- [ ] `./scripts/fmt.sh --check`
- [ ] `cargo clippy --workspace --all-targets -- -D warnings`
- [ ] `cargo test --workspace`
- [ ] Real-binary check completed (for decompiler behavior changes; `testdata/quality/localsend-1.17.0.json` updated if recovered output changed on purpose)

## Scope

- [ ] Atomic commits (`type(scope): description`)
- [ ] Docs updated (`README.md`, `docs/*`, `context.md`) when behavior changed
- [ ] No unrelated refactors mixed in
- [ ] New comments follow the Comments section of `CONTRIBUTING.md`
- [ ] CLI changes follow AXI, as the CLI Design section of `CONTRIBUTING.md` requires

