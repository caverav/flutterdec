# Contributing

## Setup

```bash
nix develop
```

## Before Opening a PR

Run:

```bash
nix flake check
./scripts/fmt.sh --check
./scripts/lint-shell.sh
./scripts/lint-python.sh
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
- the same job compares the names recovered from four pinned apps with `testdata/names/`, using `scripts/real-names.sh`

## Code Changes

- Add new files with `mod`, not `include!`. `cargo fmt` skips included files.
- Fix the class of bug, not only the reported case. Search for the same pattern and fix every instance in the same PR.
- A bug fix needs a test that fails without it.

### Decompiler

- Decide from the IR or the lift state, not from emitted text. A pass that must read text has to skip string literals
  and comments, and needs a test with its pattern inside a string.
- Name a value or a call only from evidence about that value or call. Otherwise leave it visibly unresolved.
- State in the commit how often a new rewrite rule fires on a real binary. Remove rules that never fire.
- Test through `emit_pseudocode` where possible, instead of assigning `emitter.lines`.

## Comments

The code is the only source of truth. Express intent with names and types first, then with a test, and use a comment
only for what neither can say.

Do not write comments that:

- say what the code does; rename or extract a function instead
- record history ("changed from X", "fix for review"); git has it
- keep commented-out code

Comments are fine for:

- why a decision was made, or why the obvious approach fails
- external facts the code depends on, such as Dart VM layouts, version differences, and AOT compiler behavior
- `// SAFETY:` on `unsafe`
- `///` docs on public API whose contract is not obvious from its types, and `///` text that `clap` prints as `--help`

When a comment and the code disagree, the code wins: fix or delete the comment in the same PR.

## CLI Design

The CLI must follow [AXI](https://axi.md), the Agent eXperience Interface. Its
[full text](https://github.com/kunchenguid/axi/blob/main/.agents/skills/axi/SKILL.md) is the reference. Read it before
adding or changing a command, flag, output, error, or exit status.

A PR that adds or changes any of these must follow AXI in the part it touches. Some existing behavior predates this rule
and does not follow AXI yet, so do not use it as precedent.

There is one exception. AXI defines only exit statuses 0, 1, and 2, and flutterdec keeps two more because scripts may
depend on them:

- `3`: `decompile` wrote every artifact, but missed a quality gate set on the command line
- `4`: `adapter list` found an installed adapter that is missing or corrupt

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
