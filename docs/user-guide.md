# User Guide

## Scope

Current supported target scope:

- Flutter AOT Android ARM64 binaries
- static analysis only

Inputs:

- APK
- `libapp.so`

If the app ships as split APKs, use a universal APK if you can get one, or the `arm64-v8a` split, which holds
`libapp.so`. Android startup analysis reads the DEX files, which are normally in the base APK, so it finds
nothing in a split that has none.

## Install And Run

If you want the shortest path:

- run without installing: `nix run`
- install persistently with Nix: `nix profile install`
- install a release binary

### Run Without Installing

From GitHub:

```bash
nix run github:caverav/flutterdec -- --help
nix run github:caverav/flutterdec -- info ./sample.apk --json
nix run github:caverav/flutterdec -- decompile ./sample.apk -o ./out
```

From a local checkout:

```bash
nix run . -- --help
nix run . -- info ./sample.apk --json
nix run . -- decompile ./sample.apk -o ./out
```

### Install Persistently With Nix

Install from GitHub:

```bash
nix profile install github:caverav/flutterdec
flutterdec --help
```

Install from a local checkout:

```bash
nix profile install .
flutterdec --help
```

Update later:

```bash
nix profile upgrade flutterdec
```

### Install From A Release Binary

Current prerelease: [`v0.1.0-alpha.6`](https://github.com/caverav/flutterdec/releases/tag/v0.1.0-alpha.6)

The archive is a prefix, not a lone binary: it holds `bin/flutterdec` plus the compatibility
registry, the runtime profiles and the packaged producer under `share/flutterdec`. The CLI finds
that data relative to its own executable, so copy `bin` and `share` to the same prefix and keep
them together. A binary moved out on its own reports which directories it looked in and stops.

Linux x64:

```bash
curl -fLO https://github.com/caverav/flutterdec/releases/download/v0.1.0-alpha.6/flutterdec-v0.1.0-alpha.6-Linux-X64.tar.gz &&
  mkdir flutterdec-v0.1.0-alpha.6 &&
  tar -xzf flutterdec-v0.1.0-alpha.6-Linux-X64.tar.gz -C flutterdec-v0.1.0-alpha.6 &&
  sudo cp -R flutterdec-v0.1.0-alpha.6/bin flutterdec-v0.1.0-alpha.6/share /usr/local/
flutterdec --help
```

macOS arm64:

```bash
curl -fLO https://github.com/caverav/flutterdec/releases/download/v0.1.0-alpha.6/flutterdec-v0.1.0-alpha.6-macOS-ARM64.tar.gz &&
  mkdir flutterdec-v0.1.0-alpha.6 &&
  tar -xzf flutterdec-v0.1.0-alpha.6-macOS-ARM64.tar.gz -C flutterdec-v0.1.0-alpha.6 &&
  sudo cp -R flutterdec-v0.1.0-alpha.6/bin flutterdec-v0.1.0-alpha.6/share /usr/local/
flutterdec --help
```

Releases after `v0.1.0-alpha.6` also include `SHA256SUMS`. To check an archive, download that file next to it and
run this before extracting (on macOS, use `shasum -a 256` instead of `sha256sum`):

```bash
sha256sum --check --ignore-missing SHA256SUMS
```

Other platforms and future tags:

[Releases page](https://github.com/caverav/flutterdec/releases)

### Other Ways To Run It

Install into the user Cargo bin:

```bash
nix develop -c cargo install --path crates/flutterdec-cli
~/.cargo/bin/flutterdec --help
```

Run from source without installing:

```bash
nix develop -c cargo run -p flutterdec-cli -- --help
nix develop -c cargo run -p flutterdec-cli -- info ./sample.apk --json
nix develop -c cargo run -p flutterdec-cli -- decompile ./sample.apk -o ./out
```

Build a local release binary:

```bash
nix develop -c cargo build -p flutterdec-cli --release
./target/release/flutterdec --help
```

A plain `cargo build` bundles no Serwalker executable, so `adapter list` reports the Serwalker records
as `incompatible` and `adapter install` refuses them. `nix run .` bundles it. To use Serwalker from a
cargo build, stage a prefix as described in
[Serwalker adapter](serwalker-adapter.md#shipped-records-and-packaging).

### Where Adapters Live

`flutterdec` uses two directories, and neither one depends on your current directory.

**Read-only package data** holds the compatibility registry (`adapters/registry.json`), the runtime
profiles (`data/*.json`), and the checked-in reference producer. It is resolved from the location of
the binary itself, following symlinks to it, first match wins:

1. `FLUTTERDEC_DATA_DIR`, if set. An explicit override never silently falls back: if it holds no
   `adapters/registry.json`, the command fails and says so.
2. `<binary>/../share/flutterdec`, which is where the Nix package and any normal prefix install put it.
3. `<binary>`, for a flat unpacked distribution.
4. `<binary>/../..`, which is where `cargo build` leaves a binary inside a checkout.

**The writable adapter store** holds installed adapters and the store's own state file. It is:

1. `FLUTTERDEC_ADAPTER_STORE`, if set.
2. otherwise `$XDG_DATA_HOME/flutterdec/adapters`, or `$HOME/.local/share/flutterdec/adapters` when
   `XDG_DATA_HOME` is unset.

The local symbol cache used by `map-symbols --register-local-cache` follows the same rule under
`FLUTTERDEC_SYMBOL_CACHE` or `<data home>/flutterdec/symbols`.

So a release binary works from any directory, installing an adapter never dirties a checkout, and the
same install is visible to `info`, `decompile`, `diff` and `adapter list` in the same environment. If you
want a throwaway store, point `FLUTTERDEC_ADAPTER_STORE` at a temporary directory.

`info`, `decompile` and `diff` install the adapter a snapshot needs when the store lacks it, or holds
the one an earlier flutterdec version installed. They copy it from the package data, never from the
network, and print one line on stderr. `--adapter-backend internal` never touches the store.

A run does not overwrite an installed file that was changed afterwards: it stops with
`registry_artifact_rejected` until you reinstall. When the store cannot be written, `auto` continues
with machine-code-only recovery, and `core_fallback_detail` says why the install failed.

To install ahead of time, for example into an image whose store will be read-only:

```bash
flutterdec info ./sample.apk --json --adapter-backend internal      # read snapshot_hash
flutterdec adapter install --dart-hash <HASH>
flutterdec adapter list
```

The compatibility registry is the only install authority. `adapter install` refuses a hash it has no
record for, a record that does not serve this host, and any artifact whose bytes do not match the digest
and size the record declares. It publishes one file into the store atomically, is safe to run
concurrently, and reports `already-installed` when the store already holds exactly that install. A
failed install leaves nothing behind.

`adapter list` reports a verified state per record rather than whether a file exists:

| state | meaning |
| --- | --- |
| `verified` | installed, present, and byte-for-byte what the record declares |
| `missing` | the store records the install but the artifact file is gone |
| `corrupt` | the artifact is present but is not what the record declares |
| `incompatible` | no artifact variant, or no supported protocol/model major, for this host |
| `unavailable` | authorized by a record, not installed |

`adapter list` exits 4 when any entry is `missing` or `corrupt`, so a broken store is an error rather
than a line of output. Both commands take `--json`.

## First Use

If this is your first run, this is the shortest useful path.

1. Inspect the target:

```bash
flutterdec info ./sample.apk --json
```

For APK inputs, `info` also reports Android startup summary fields:

- `android_startup_present`
- `android_startup_confidence`
- `android_startup_entrypoint_count`
- `android_startup_flutter_activity_count`

If adapter metadata is available, `info` also reports:

- `app_package_counts_top`
- `requested_backend`, `compatibility_record_sha256`
- `dart_aliases` (provenance labels, not selectors)
- `registry_record_present`, `snapshot_identity_is_exact`, `identity_rejection`
- `provider.resolved_backend`, `provider.backend_fallback_reason`
- `provider.producer_id`, `provider.producer_trust`
- `provider.capabilities` (per-domain `complete` / `partial` / `unavailable`)
- `provider.warnings`
- `provider.containment` (which execution controls were established for the adapter
  process, each `applied` with its bound or `unavailable` with the reason)

2. Decompile:

```bash
flutterdec decompile ./sample.apk -o ./out
```

3. Start with:

- `out/lib/**/*.dart` and `out/packages/**/lib/**/*.dart`
- `out/index.json`
- `out/report.json`
- `out/quality.json`

## Basic Commands

Inspect target metadata:

```bash
flutterdec info ./sample.apk --json
```

Decompile with the default app-focused scope:

```bash
flutterdec decompile ./sample.apk -o ./out
```

Find a recovered function and read it, without opening its whole library file:

```bash
flutterdec functions ./out --package my_app --name login
flutterdec show ./out id:42
```

Decompile with extra artifacts:

```bash
flutterdec decompile ./sample.apk -o ./out --emit-asm --emit-ir
```

Compare two builds at recovered-function level:

```bash
flutterdec diff --old ./old.apk --new ./new.apk -o ./out-diff --json
```

Generate a Ghidra import script with recovered symbols:

```bash
flutterdec decompile ./sample.apk -o ./out --emit-ghidra-script
```

Generate an IDA import script with recovered symbols:

```bash
flutterdec decompile ./sample.apk -o ./out --emit-ida-script
```

## Function Scope

Default scope is app-focused:

- `app-unknown` (default): app (`package:*`) plus unknown ownership functions
- `app`: only app (`package:*`) functions
- `all`: include Flutter, Dart runtime, and framework internals too

Include everything:

```bash
flutterdec decompile ./sample.apk -o ./out --function-scope all
```

Limit output to selected app packages:

```bash
flutterdec decompile ./sample.apk -o ./out \
  --function-scope app-unknown \
  --app-package my_app
```

Tip: if you are not sure about package names, check `report.json` under `function_scope.app_package_counts_top`.

## Single-Function Targeting

Decompile and disassemble one specific function:

```bash
flutterdec decompile ./sample.apk -o ./out \
  --target id:42 \
  --emit-asm
```

Target by entry address:

```bash
flutterdec decompile ./sample.apk -o ./out \
  --target va:0x613468 \
  --emit-asm
```

`--target` accepts `id:<N>`, `va:0x<ADDR>`, `0x<ADDR>`, or `<N>`.
When `<N>` matches multiple functions, the command fails and asks for explicit `id:` or `va:`.
Target mode emits only the matched function artifacts and reports selection details in `report.json.target_selection`.
If the match is outside current scope filters, target mode can override scope automatically for that function.

## Analysis Engine Profiles

`decompile` profile controls analysis depth vs throughput.

Profile options:

- `balanced` (default): best readability and semantic recovery
- `light`: reduced analysis for faster large-scale runs

Examples:

```bash
flutterdec decompile ./sample.apk -o ./out --analysis-profile balanced
flutterdec decompile ./sample.apk -o ./out --analysis-profile light
```

Adapter backend options:

- `--adapter-backend auto` (default): run the adapter the registry authorizes for the snapshot (Serwalker, the native parser, wherever it is registered), installing it when needed, or machine-code-only recovery when none is authorized, when it cannot be installed, or when none of the tools it drives is installed or configured
- `--adapter-backend internal`: force machine-code-only recovery without profile lookup or snapshot deserialization
- `--adapter-backend serwalker`: require Serwalker with no fallback
- `--adapter-backend blutter`: require Blutter bridge backend with no fallback
- `--adapter-backend r2-flutter`: require the r2flutter backend with no fallback
- `--require-snapshot-hash-match`: fail unless the snapshot identity came from a real header

A pinned backend must be one the selected record lists in `backends`; otherwise it is refused
before anything runs (`compatibility_unsupported`).

Requested and resolved backend are separate facts. `auto` may fall back, and the
result says which backend answered and why it differed; a named backend either runs or
fails, never silently substituted. Both appear in `info` output and in
`report.json.adapter_selection`.

An adapter runs as a bounded one-shot job: a private working directory with read-only
inputs, an allowlisted environment, an overall deadline, capped output, its own process
group, and CPU, file size, address space, process count and descriptor limits, plus
network isolation where the host permits it. `provider.containment` in `info --json` and
`adapter_selection.provider.containment` in `report.json` say which of those were actually
established; a control the host could not establish is reported `unavailable` with a
reason rather than claimed.

Backend choice decides how much is actually recovered:

| Backend | Function names | Classes | ObjectPool |
| --- | --- | --- | --- |
| `internal` | none; code ranges are unnamed | none | unavailable |
| `serwalker` | read from the snapshot; stub names derived from class names and ObjectStore fields | snapshot classes and their relationships | real slots, hardware index space |
| `r2flutter` | exact, from the AOT instruction table | yes, without library attribution | real slots, hardware index space |
| `blutter` | heuristic, scraped from Blutter's rendered source | yes | `pp.txt` entries, ordinal index space |

Internal recovery scans
instruction bytes for code candidates with no names, classes or object pool. Its
`provider.capabilities` report `function_names: unavailable` and
`pool_index_space: unavailable`. Serwalker and r2flutter deserialize the snapshot
and can recover names and a hardware `ObjectPool`; unresolved metadata stays absent.
See [Serwalker adapter setup](serwalker-adapter.md) for building and registering it.

Only a hardware pool index space lets `flutterdec` turn a `pool[N]` reference in the
disassembly into a value. With an ordinal pool, references are left unresolved on
purpose, and `report.json.pool_metadata.hints_suppressed_reason` explains why. Check
`pool_metadata.index_space_authoritative` if pseudocode has fewer string literals than
you expected.

r2flutter backend environment variables:

- `FLUTTERDEC_R2FLUTTER_BIN`: path to the `r2flutter` binary
- `FLUTTERDEC_R2FLUTTER_CMD`: full command to launch it, when a wrapper is needed
- `FLUTTERDEC_R2FLUTTER_TIMEOUT`: per-invocation timeout in seconds (default 900)
- otherwise `r2flutter` is resolved from `PATH`

Blutter bridge environment variables:

- `FLUTTERDEC_BLUTTER_CMD`: full command used to launch Blutter, for example `python3 /opt/blutter/blutter.py`
- `FLUTTERDEC_BLUTTER_PY`: direct path to `blutter.py`

Nix setup note:

- in `nix develop`, `FLUTTERDEC_BLUTTER_CMD` is exported automatically to a Nix-managed `flutterdec-blutter` wrapper
- direct wrapper invocation is available with `nix run .#blutter-bridge -- --help`

Per-feature toggles:

- `--with-canonical-model-symbols` / `--no-canonical-model-symbols`
- `--with-pool-value-hints` / `--no-pool-value-hints`
- `--with-pool-semantic-hints` / `--no-pool-semantic-hints`
- `--with-semantic-reporting` / `--no-semantic-reporting`
- `--with-bootflow-category-seeds` / `--no-bootflow-category-seeds`
- `--with-apk-startup-analysis` / `--no-apk-startup-analysis`

## Quality Gates

Every run writes its measurements to `quality.json`. None of them fails the run unless you set a
limit with one of:

- `--max-placeholder-ifs`
- `--max-unresolved-cf`
- `--max-indirect-call-ratio`
- `--min-disassembly-ratio`

A run that misses a gate still writes every artifact, prints its summary, and exits 3. The failure
lists the limits that run measured. Pass those back to accept the current output while still failing
if a later run gets worse:

```bash
flutterdec decompile ./sample.apk -o ./out --max-unresolved-cf 7
```

## Name Recovery With Symbols Of The App

Pass the unstripped build of the app's `libapp.so`, or the symbol file split from it:

```bash
flutterdec decompile ./sample.apk -o ./out \
  --extra-symbol-elf ./libapp.unstripped.so
```

For an app built with `flutter build --split-debug-info`, that is the `app.android-arm64.symbols` file of the same build. Without it, most functions of such an app print as `fn_0x<address>`, because the compiler leaves their names out of `libapp.so`. With it, the calls to them have names; the functions themselves keep the address.

Its GNU build id must be the one of the `libapp.so` in the input, otherwise the run fails. Symbols are applied by address, so those of `libflutter.so`, or of another build of the app, would name unrelated functions.

Generate a direct-call target mapping from a stripped/unstripped pair:

```bash
flutterdec map-symbols \
  --stripped ./libapp.so \
  --unstripped ./libapp.unstripped.so \
  -o ./out/symbol-map \
  --register-local-cache
```

When the cached build id matches the input's `libapp.so`, `decompile` auto-loads the registered target summary and reports the match under `report.json.engine_symbol_ingestion`. A summary with a target that `libapp.so` never calls is not applied, and `engine_symbol_ingestion.error` says why.

## Outputs

Main output artifacts:

- `lib/**/*.dart`, `packages/**/lib/**/*.dart`, `sdk/**/*.dart`, `build/**/*.dart`, and `unattributed/*.dart`
- `index.json`
- `pubspec.yaml` and `README.md`
- `report.json`
- `quality.json`
- `dispatch_table.json` if the Serwalker backend parsed the snapshot
- `artifacts/asm/**/*.s` if `--emit-asm`
- `artifacts/ir/**/*.json` if `--emit-ir`
- `ghidra_apply_symbols.py` if `--emit-ghidra-script`
- `ida_apply_symbols.py` if `--emit-ida-script`
- `diff_report.json` if you run `flutterdec diff`

By default each library becomes one `.dart` file and each recovered function becomes an
owner-qualified top-level declaration such as `HomePage_build`. Pass `--layout project` to get
one file per function instead. Functions with no library stay under `unattributed/`, one file
per function in either layout.

Most users should start by reading:

- `lib/**/*.dart`, or `flutterdec functions` and `flutterdec show` to go straight to one function
- `report.json.android_startup`
- `quality.json`

## Finding The Target Of A Virtual Call

A call such as `t1.sel25768()` goes through the dispatch table that the Dart compiler writes into the
snapshot. The code it runs is in the slot `selector offset + class id of the receiver`, here `25768` plus the
class id of `t1`. `dispatch_table.json` holds that table, read from `libapp.so`:

- `runs`: `[first_slot, slot_count, code_id]` for each group of consecutive slots with the same target. A slot
  in no run has no target.
- `codes`: the address of each target and the functions that use it. The compiler merges identical bodies, so
  there can be several.
- `classes`: the name of each class id.

To see what `sel25768` runs on a `Duration`:

```bash
jq -r --argjson sel 25768 --arg class Duration '
  . as $table
  | $table.classes | to_entries[] | select(.value == $class)
  | ($sel + (.key | tonumber)) as $slot
  | $table.runs[] | select(.[0] <= $slot and $slot < .[0] + .[1])
  | $table.codes[.[2] | tostring]
  | .va as $va | .functions[] | "\($va) id:\(.id) \(.class).\(.name)"
' out/dispatch_table.json
```

Use only classes that the receiver can have. The compiler packs the rows of different selectors into the same
table, so for a class without that method the slot can hold a method of another selector. A list of every
class id for one offset therefore contains wrong targets.

## Reading The Arguments Of A Virtual Call

The comment after such a call says how much of its argument list was recovered:

| comment ends with | meaning |
|---|---|
| `selector_offset: N` | The list is complete, also when it is empty. |
| `args: lower bound` | These arguments were found, and others may be missing, at any position. |
| `args: unknown` | No argument was found, which does not mean that there is none. |
| `receiver: unrecovered` | The object the method is called on was not found, and it may be among the arguments. |

Arguments are listed by where they are passed: first the ones in general registers, then unboxed doubles, which
have registers of their own, then the ones on the stack. So a double can come later than its place in the Dart
call. Named arguments are listed by position, without their names.

Arguments in registers are recognised by what the code before the call writes, so a list can now and then hold
one too many: a value the compiler loaded early for something else. Compare calls with the same `selector_offset`
when it matters.

## Reading Value Annotations In The Pseudocode

When the paths into a merge leave different values in a register, the code after it reads a local that each
path assigns. A register whose value the decompiler still could not carry through a merge renders as a bare
`regN`. Where the value it *held* is known, `flutterdec` appends it as a comment rather than substituting it,
so the comment never changes what the code says. Four forms appear, and the distinction between the first two
is the one worth learning:

| form | meaning |
|---|---|
| `regN /* = a \| b */` | **exhaustive.** Every path reaching this merge contributed a value, and they are all listed. `regN` is one of these. |
| `regN /* possible (non-exhaustive): a \| b */` | **incomplete.** At least one incoming path contributed no usable value, so the real value may be something not listed. |
| `regN /* loop-entry value: a \| b */` | the value held on **entry** to the loop, one per entry arm - several when the loop has more than one entry arm and they disagree. The value on the back edge is never shown, and is usually different. |
| `regN /* value before this call: a */` | the value held **immediately before** the adjacent call, which clobbered the register. Not the value after it. Always a single value. |

Expect the incomplete form to dominate, and expect the call form to be rare. Measured on LocalSend 1.17 at
default scope: 74 non-exhaustive, 6 exhaustive, 1 loop-entry, **2** pre-call. Values are listed in
ascending predecessor order, so the order is stable across runs.

Two properties are worth relying on:

- **The annotations are comments and nothing else.** Strip every one and you get byte-identical output to a
  build without them. They do not participate in naming, aliasing or type inference, so they cannot make the
  surrounding code wrong.
- **A listed value was actually observed on the path it is attributed to**, not guessed from context. Values
  the analysis could not attribute are omitted rather than approximated, which is why the non-exhaustive form
  exists and is the more common of the two.

Absence of an annotation means the value was not recovered, not that the register is unimportant. Most bare
`regN` occurrences carry no annotation: see `docs/research-pseudocode-quality.md` R29 for the measured
coverage per site and its limits.

## Troubleshooting

### The pseudocode has no function names

Names come from the adapter. If `adapter_selection.provider.resolved_backend` in `report.json` is `internal`,
nothing parsed the snapshot, and `core_fallback_reason` under `adapter_selection.provider` says why. See
[Core recovery](cli-reference.md#core-recovery) for the reasons.

### String literals are missing

Two things commonly leave `pool[N]` references unresolved:

- The run used `--analysis-profile light`, which turns pool hints off. Use the default `balanced` profile, or
  add `--with-pool-value-hints`.
- The backend did not recover the real `ObjectPool` layout. In `report.json`,
  `pool_metadata.index_space_authoritative` is `false` and `pool_metadata.hints_suppressed_reason` says why.

### `adapter install` refuses the snapshot hash

The registry has no record for that snapshot, or the record does not serve this host. `decompile` still
runs, with core recovery, under the default `--adapter-backend auto`. With `serwalker`, `blutter` or
`r2-flutter` pinned it fails instead. If the error says the adapter "is pinned when a package bundles it", this build
bundles no Serwalker executable: see [Other Ways To Run It](#other-ways-to-run-it).

### `adapter list` exits 4 after an upgrade

Each release ships a Serwalker build with a new digest, so the adapter the previous version installed
reads as `corrupt` until the next `info`, `decompile` or `diff` of that snapshot replaces it.

### A run stops with `registry_artifact_rejected`

The installed adapter was changed after it was installed. A run never overwrites it, so find out why it
changed and then reinstall it with `flutterdec adapter install --dart-hash <HASH>`.
