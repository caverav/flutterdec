# Development Guide

## Toolchain

Use Nix shell for reproducible builds:

```bash
nix develop
```

`nix develop` also exports `FLUTTERDEC_BLUTTER_CMD` to a Nix-managed `flutterdec-blutter`
wrapper, so `--adapter-backend blutter` can run without manual Blutter path wiring.

The r2flutter backend is not bundled. Build it once against radare2 and point
`FLUTTERDEC_R2FLUTTER_BIN` at the result:

```bash
git clone https://github.com/radareorg/r2flutter && cd r2flutter
./configure --prefix="$HOME/.local" && make
export FLUTTERDEC_R2FLUTTER_BIN="$PWD/bin/r2flutter"
```

It is the only backend that yields exact function names and a real `ObjectPool` index
space, so it is worth having when working on the semantic/naming passes; core recovery
(`internal`) cannot exercise them.

Common commands:

```bash
nix flake check
./scripts/fmt.sh --check
./scripts/lint-shell.sh
./scripts/lint-python.sh
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

CI-parity local check:

```bash
scripts/ci-check.sh
# or
nix run .#ci-check
```

## Repository Layout

- `crates/flutterdec-cli`: command parsing and dispatch
- `crates/flutterdec-core`: orchestration, quality, reports, symbol map, engine fingerprint
- `crates/flutterdec-loader`: APK/ELF loading and snapshot extraction
- `crates/flutterdec-adapter`: adapter install/run boundaries
- `crates/flutterdec-disasm-arm64`: ARM64 disassembly
- `crates/flutterdec-ir`: IR + CFG
- `crates/flutterdec-decompiler`: pseudo-Dart emission and readability passes
- `adapters/`: adapter metadata and Python adapter implementation
- `schemas/`: `program-model-v5.schema.json`, the JSON Schema for the adapter's ProgramModel v5 output
- `scripts/`: regression tooling

## Adapter Model Contract Work

`schemas/program-model-v5.schema.json` is committed and checked against the schema the
code generates, so an intentional change to `flutterdec_adapter::model` fails the test
suite until the file is regenerated:

```bash
UPDATE_SCHEMA=1 cargo test -p flutterdec-adapter --test model_v5 the_committed_schema
```

The check is two-part: the committed file must equal `model::schema()`, and a maximal
model must validate against the schema in both directions, so a field added to the model
without a schema entry is caught as well as a schema entry with no field behind it.

## Readability/Decompilation Work

When modifying decompiler behavior:

1. add/adjust focused unit tests first
2. run crate tests
3. validate against real binaries (not only synthetic tests)

Real-binary regression helpers:

- `scripts/real-golden.sh`
- `scripts/real-golden-matrix.sh`
- baselines now also capture `report_metrics.json`, a focused subset of `report.json` covering startup evidence, bootflow coverage, bootstrap-chain source/path counts, manifest-anchored startup-path counts, entrypoint recovery, and engine-symbol-ingestion metrics

Real-binary quality baseline (checked by the Real Snapshot CI job):

```bash
./scripts/fetch-real-snapshot.sh >/dev/null
FLUTTERDEC_SYMBOL_CACHE="$(mktemp -d)" nix develop -c cargo run --release --locked -q -p flutterdec-cli -- \
  decompile target/serwalker-real-snapshot/LocalSend-1.17.0-android-arm64v8.apk -o target/quality \
  --adapter-backend internal --max-placeholder-ifs 999999 --max-unresolved-cf 999999 \
  --max-indirect-call-ratio 1.0 --min-disassembly-ratio 0.0
cp target/quality/quality.json testdata/quality/localsend-1.17.0.json
```

Copy the file byte for byte: it has no trailing newline and CI compares it with an exact `diff`.

That run uses the `internal` backend, so it recovers no names. `scripts/real-names.sh` covers them: it decompiles one
pinned app for each Serwalker profile with the default backend and compares what it recovers with `testdata/names/`.

```bash
nix develop -c ./scripts/real-names.sh check   # `record` accepts an intended change
```

A new profile needs an app in that script.

## Quality and Reports

`decompile` writes:

- `quality.json` (quality gate results)
- `report.json` (semantic/fallback/metadata summaries)

Analysis profile and resolved engine options are written into `report.json` under `analysis`.

Core quality KPIs used to evaluate changes:

- semantic rewrite rates: `semantic_direct_calls`, `semantic_indirect_calls`, and ratios
- unresolved fallback pressure: selector fallback and dynamic/indirect fallback summaries
- symbol quality: placeholder replacement progress and generic name prevalence
- app-focused selection quality in capped runs: selected scope mix and preferred-package ratios
- metadata coverage: pool value/semantic/target symbol counters
- reproducibility: stable output under repeated runs for same input/options

## CI

CI runs on:

- pull requests
- pushes to `main`
- Linux runners only; `macos.yml` runs the same checks and the full test suite on macOS every Monday and on demand. Run it before pushing a release tag: `gh workflow run macos.yml`

Workflow checks:

- `nix flake check`
- `scripts/fmt.sh --check`, which also covers the files that `cargo fmt` skips because they are pulled in with `include!`
- `scripts/lint-shell.sh`
- `scripts/lint-python.sh`
- `cargo clippy` with warnings denied
- `cargo test --workspace`
- `cargo build -p flutterdec-cli --release`
- the Real Snapshot job (`test-suite.yml`, Linux only) decompiles the pinned LocalSend 1.17.0 fixture with `--adapter-backend internal` and diffs its `quality.json` against `testdata/quality/localsend-1.17.0.json`; an intended change in recovered output updates that file in the same pull request (see "Real-binary quality baseline"). It then runs `scripts/real-names.sh check`, which needs about 160 MB of APKs

See: `.github/workflows/ci.yml`
See also: `.github/workflows/test-suite.yml` (full test suite and the Real Snapshot job)
Tag pushes matching `v*` run `.github/workflows/release.yml`: it runs the full test suite and the Real Snapshot job, builds the Linux and macOS archives, and publishes them with a `SHA256SUMS` file in a GitHub release only if all of that passes. On pull requests the same workflow builds and checks the static Linux archive and publishes nothing. Before tagging a stable release, replace `(unreleased)` with the date in its `CHANGELOG.md` section. The workflow publishes only the generated list of changes, so afterwards add that section above it by hand with `gh release edit <tag> --notes-file <file>`, making its links absolute.

Issue and PR templates live under `.github/` and should be used for all external contributions.
Repository defaults also include `.github/CODEOWNERS` for review routing and `.github/dependabot.yml` for weekly Cargo/Actions update PRs.

## Contribution Conventions

- keep commits atomic
- use commit format: `type(scope): description`
- keep docs updated when behavior changes
- avoid broad refactors mixed with feature logic in a single commit

## Related Docs

- internals: [how-it-works.md](how-it-works.md)
- architecture: [architecture.md](architecture.md)
- research constraints: [research-decisions.md](research-decisions.md)
- project context/history: [../context.md](../context.md)
