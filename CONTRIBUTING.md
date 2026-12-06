# Contributing

## Setup

```bash
nix develop
```

## Before Opening a PR

Run:

```bash
nix flake check
cargo fmt --all --check
./scripts/lint-shell.sh
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

Or run the CI-parity script:

```bash
scripts/ci-check.sh
```

For decompiler behavior changes, validate with real binaries using:

- `scripts/real-golden.sh`
- `scripts/real-golden-matrix.sh`
- CI's Real Snapshot job diffs `quality.json` for the pinned LocalSend fixture against `testdata/quality/localsend-1.17.0.json`; regenerate it as described in `docs/development.md`

## Commit Style

Use atomic commits with format:

- `type(scope): description`

Examples:

- `feat(decompiler): map internal selector to stdlib name`
- `docs(readability): update selector mapping docs`
- `ci(workflows): add pull request rust checks`

## PR Expectations

- include tests for behavior changes
- keep user docs and development docs updated
- avoid mixing unrelated refactors with feature changes
- use the repository PR template checklist
- use issue templates for bug reports and feature requests
