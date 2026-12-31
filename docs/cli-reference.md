# CLI Reference

This reference describes the CLI at the current commit. `flutterdec --help` is
the quickest overview, `flutterdec <COMMAND> --help` covers a single command,
and `flutterdec --version` reports the build you are running.

## Stability in 0.1.x

From `v0.1.0` on, what this reference documents is not removed, renamed or given another meaning within 0.1.x.
Additions are allowed, so scripts should ignore JSON fields they do not know. Breaking changes wait for 0.2.0.

The JSON documents covered by this have a `schema_version`, which only goes up when a change breaks their readers.
It is 1 in all of them except `index.json`, where it says how the source is laid out: 2 for `--layout library`, the
default, and 1 for `--layout project`. The [`error` object](#error-categories) of a failed command has none.

These can change in any release:

- text printed without `--json`, error messages, and every [error category](#error-categories) not marked stable
- the pseudocode, generated file names, and the numbers in `quality.json`, so a tight quality gate can start failing
- `engine-fingerprint`, `map-symbols`, `--split-records`, `--emit-ir`, `--analysis-profile`, every `--with-*` and
  `--no-*` flag, and the `blutter` and `r2-flutter` backends
- `dispatch_table.json`, the JSON of `adapter install`, and `report.json` except `adapter_selection.provider`
- environment variables other than `FLUTTERDEC_DATA_DIR`, `FLUTTERDEC_ADAPTER_STORE` and `FLUTTERDEC_SYMBOL_CACHE`

## Exit status

| status | meaning |
| --- | --- |
| `0` | success |
| `1` | the command failed; see [Error categories](#error-categories) |
| `2` | invalid arguments, reported by the argument parser before any command runs |
| `3` | `decompile` wrote every artifact and missed a quality gate set on the command line |
| `4` | `adapter list` found an entry that is `missing` or `corrupt` |

## `flutterdec info`

Usage:

```bash
flutterdec info <INPUT> [--json] [--adapter-backend <BACKEND>] [--adapter-timeout <SECONDS>]
```

Arguments:

- `<INPUT>`: APK or `libapp.so`
- `--json`: print JSON output
- `--adapter-backend <auto|internal|serwalker|blutter|r2-flutter>` (default `auto`: the registry-authorized adapter, Serwalker where registered, or machine-code-only recovery)
- `--adapter-timeout <SECONDS>`: wall-clock deadline for one adapter invocation

Exit status is nonzero when an adapter was authorized, ran, and failed. The
report is still printed, and `adapter_error_category` names what went wrong.

Resolved only after a FullAOT header identity exactly matches a host registry record
(hash, target, and canonical layout-feature fingerprint). The runtime profile is
loaded and SHA-256 verified from that record:

- `dart_aliases` (SDK labels with provenance; never selectors)
- `dart_tag_style` (`CID_INT32`, `CID_SHIFT1`, or `OBJECT_HEADER`)
- `registry_record_present`

If adapter metadata is available, JSON output also includes app-package hints:

- `app_package_count_total`
- `app_package_counts_top`
- `provider`: the block described under [Provider reporting](#provider-reporting), with the backend that
  answered, the producer, the model capabilities, the warnings and the containment. It is `null` when
  `adapter_error` is set

These are known before an adapter runs, so they are reported even when it fails:

- `requested_backend`, `compatibility_record_sha256`
- `snapshot_identity_is_exact`, `identity_rejection`
- `adapter_error`, `adapter_error_category` when an authorized adapter failed

## `flutterdec decompile`

Usage:

```bash
flutterdec decompile <INPUT> -o <OUT_DIR> [OPTIONS]
```

Required:

- `<INPUT>`: APK or `libapp.so`
- `-o, --out <OUT_DIR>`

Prints a plain-text summary with the quality measurements and the paths of the main artifacts, whether
or not the quality gates passed.

General options:

- `--json`: print the contents of `quality.json` instead of the summary
- `--emit-asm` (writes `artifacts/asm/**/*.s`; a pool load shows what the slot holds when it is a string, a field, an
  integer or a double)
- `--emit-asm-opcodes` (requires `--emit-asm`; prepends raw 32-bit opcode words in `artifacts/asm/**/*.s`)
- `--emit-ghidra-script` (writes `ghidra_apply_symbols.py` with function/label symbol application helpers)
- `--emit-ida-script` (writes `ida_apply_symbols.py` with function/label symbol application helpers)
- `--emit-ir`
- `--layout <library|project>` (default `library`: one `.dart` file per library with owner-qualified
  declarations; `project`: one file per recovered function, named `<class>.<function>.dart`)
- `--focus <FOCUS>`
- `--target <TARGET>` (decompile/disassemble a specific function by selector: `id:<N>`, `va:0x<ADDR>`, `0x<ADDR>`, or `<N>`; ambiguous matches fail and require `id:<N>` to choose a declaration)
- `--max-functions <N>`
- `--function-scope <app-unknown|app|all>` (default `app-unknown`)
- `--app-package <NAME>` (repeatable; restricts to selected `package:<NAME>/...` libraries)
- `--split-records` (split a function record that spans more than one real function). A record runs to
  the next start the scan recovered, so a function it **missed is swallowed by its predecessor and never
  emitted on its own**. Before core recovery started a record at every Dart frame push and every `bl`
  target, that hid roughly three quarters of the decoded blocks on the two research samples, which is why
  every figure in `docs/research-pseudocode-quality.md` is measured with this on (5,800 and 8,329 records
  became 22,102 and 28,753 functions). On LocalSend 1.17.0 it now adds 12 functions to 32,154 records.

  Off by default, and the reasons matter: it changes the emitted function count, which **moves every
  absolute quality counter**, and it
  makes `--max-functions` and `--function-scope` apply to *records* rather than to what is emitted.
  `disassembly_ratio` deliberately counts pre-split records on both sides (records decoded over
  records handed to the decoder), so the ratio is not inflated by split pieces. Comparing a split
  run against an unsplit one compares unlike populations.
- `--adapter-backend <auto|internal|serwalker|blutter|r2-flutter>` (default `auto`: the registry-authorized adapter, Serwalker where registered, or machine-code-only recovery)
- `--adapter-timeout <SECONDS>`: wall-clock deadline for one adapter invocation
- `--require-snapshot-hash-match` (fail if adapter-reported snapshot hash differs from loader hash)

Symbol ingestion:
- `--extra-symbol-map-target <PATH>` (repeatable; `--extra-symbol-map-targets` remains accepted as an alias; fails if a target in it is not a direct call or branch target in `libapp.so`)
- `--extra-symbol-elf <PATH>` (repeatable; fails unless its GNU build id is the one of `libapp.so`)
- `--include-nearest-symbol-map`

Quality-gate options:

- `--max-placeholder-ifs <N>`: most placeholder `if` statements
- `--max-unresolved-cf <N>`: most unresolved control-flow edges
- `--max-indirect-call-ratio <R>`: largest fraction of calls that stay indirect
- `--min-disassembly-ratio <R>`: smallest fraction of functions that must decode

None is set by default. A run that sets none exits 0 whatever it measured, and `quality.json` then
has `mode` `report-only` instead of `strict`, so its `passed: true` judged nothing.

A failed gate exits 3 after every artifact is written, and stderr lists the measured value of each
failed gate as the flag that would accept it.

Analysis-engine profile:

- `--analysis-profile <light|balanced>` (default `balanced`)

Analysis-engine feature toggles:

- `--with-canonical-model-symbols`
- `--no-canonical-model-symbols`
- `--with-pool-value-hints`
- `--no-pool-value-hints`
- `--with-pool-semantic-hints`
- `--no-pool-semantic-hints`
- `--with-semantic-reporting`
- `--no-semantic-reporting`
- `--with-bootflow-category-seeds`
- `--no-bootflow-category-seeds`
- `--with-apk-startup-analysis`
- `--no-apk-startup-analysis`

Conflict rule:

- each `--with-*` conflicts with its matching `--no-*`

Target selection behavior:

- when `--target` is set, output is narrowed to the matched function
- `va:` accepts a code body's start or an explicitly listed callable entry; when an address matches multiple declarations, use `id:<N>`
- if scope filters exclude that function, target mode may override scope to keep the explicit match
- selection diagnostics are written to `report.json.target_selection`

Adapter backend environment:

- `FLUTTERDEC_R2FLUTTER_BIN`: path to the `r2flutter` binary
- `FLUTTERDEC_R2FLUTTER_CMD`: full command to execute the r2flutter backend
- `FLUTTERDEC_R2FLUTTER_TIMEOUT`: per-invocation timeout in seconds (default 900)
- `FLUTTERDEC_BLUTTER_CMD`: full command to execute Blutter bridge backend
- `FLUTTERDEC_BLUTTER_PY`: path to `blutter.py` (uses current Python interpreter)

## `flutterdec functions`

Usage:

```bash
flutterdec functions <DIR> [--name <TEXT>] [--class <TEXT>] [--library <TEXT>] [--package <NAME>] [--limit <N>] [--json]
```

Searches `index.json` in a directory `decompile` wrote. It needs neither the input nor an adapter.

- `<DIR>`: the `-o` directory of a previous `decompile`
- `--name <TEXT>`, `--class <TEXT>`, `--library <TEXT>`: keep functions where the value contains the
  text, ignoring case. `--name` looks at `name`, `model_name` and `declared_name`
- `--package <NAME>`: keep functions of exactly this Dart package
- `--limit <N>` (default `20`): how many matches to print
- `--json`: print `total`, `matched` and `functions`, whose items are the entries of `index.json`

Filters combine. Functions whose whole name is the text come first, and the rest keep the order of
the index. The first line always says how many functions match, including zero, which is not an error.

`NAME FROM` is `name_provenance`: `exact` was read from the snapshot, `derived` was composed by the
producer (`allocate_Foo`), and `heuristic` is a guess. `-` means the model has no name for the function,
or the output was written before the index recorded this.

## `flutterdec show`

Usage:

```bash
flutterdec show <DIR> <TARGET> [--json]
```

Prints the pseudocode of one function, preceded by comments with its id, entry address, name, class,
library and source location.

- `<TARGET>`: `id:<N>`, `va:0x<ADDR>`, `0x<ADDR>`, or `<N>`, compared with `function_id` and `entry_va`
  in `index.json`. When several functions share the address, the command fails and lists their ids
- `--json`: print the index entry as `function` and the pseudocode as `source`

It fails with `output_source_mismatch` if a library file no longer has the function where the index
says it is. In files that hold a single function, edits are not detected.

## `flutterdec diff`

Usage:

```bash
flutterdec diff --old <OLD_INPUT> --new <NEW_INPUT> -o <OUT_DIR> [OPTIONS]
```

Required:

- `--old <OLD_INPUT>`: APK or `libapp.so` baseline
- `--new <NEW_INPUT>`: APK or `libapp.so` candidate
- `-o, --out <OUT_DIR>`

Options:

- `--function-scope <app-unknown|app|all>` (default `app-unknown`)
- `--app-package <NAME>` (repeatable; limit compare set to selected app packages)
- `--adapter-backend <auto|internal|serwalker|blutter|r2-flutter>` (default `auto`)
- `--adapter-timeout <SECONDS>`: wall-clock deadline for one adapter invocation, applied to each side
- `--require-snapshot-hash-match` (fail if either side has adapter/loader snapshot hash mismatch)
- `--json`

Output:

- writes `diff_report.json` with function-level deltas and package-level summaries (`added_packages_top`, `removed_packages_top`)
- `old_provider` and `new_provider`, each the block under [Provider reporting](#provider-reporting).
  The two sides are selected independently, so a run whose sides were not produced the same way sets
  `provider_mismatch`: a name-bearing model and a core-recovered one differ in every descriptor whether
  or not the code changed.
- `old_uncomparable_function_count` and `new_uncomparable_function_count`: functions with no name, owner
  or library. An address alone does not survive a rebuild, so these are counted and excluded from the
  compared sets rather than collapsed into one descriptor that would read as "unchanged".
- private names are compared and listed without the library key the Dart VM appends (`_load`, not
  `_load@636496269`). The key depends on how many libraries were loaded earlier, so it changes between
  builds whose code did not.
- a failure on either side names which side it was, and carries that side's error category

## `flutterdec engine-fingerprint`

Usage:

```bash
flutterdec engine-fingerprint <INPUT> [--json] [-o <OUT_DIR>] [--max-markers <N>]
```

Arguments:

- `<INPUT>`: ELF file (usually `libflutter.so`)
- `-o, --out <OUT_DIR>`
- `--max-markers <N>` (default `24`)
- `--json`

## `flutterdec map-symbols`

Usage:

```bash
flutterdec map-symbols --stripped <PATH> --unstripped <PATH> -o <OUT_DIR> [OPTIONS]
```

Fails unless both binaries have the same GNU build id.

Arguments:

- `--stripped <PATH>`
- `--unstripped <PATH>`
- `-o, --out <OUT_DIR>`
- `--include-branches`
- `--nearest-max-distance <N>` (default `8192`)
- `--require-exec-match`
- `--register-local-cache` (copy the generated target summary into the resolved symbol cache and register it in its `manifest.json` for later auto-ingestion; see Resolved locations)
- `--json`

## `flutterdec adapter`

`info`, `decompile` and `diff` install the authorized adapter themselves when the store lacks it or
holds one from an earlier record, with the same checks as `adapter install`, and print
`installed adapter <ID> for snapshot <HASH> in <STORE>` on stderr. Use `adapter install` to do it ahead
of time, to publish an artifact with `--from`, or to replace an installed file that was altered, which
a run refuses with `registry_artifact_rejected` instead of overwriting.

Install:

```bash
flutterdec adapter install --dart-hash <HASH> [--target-arch <ARCH>] [--from <PATH>] [--json]
```

- `--dart-hash <HASH>`: 32 lowercase hexadecimal characters, as `info` reports it. One hash can have a
  record per feature tuple. If those records name different artifacts or profiles, install refuses the
  hash with `store_ambiguous`
- `--target-arch <ARCH>`: required only when one hash has records for more than one target
- `--from <PATH>`: publish this artifact instead of the packaged one. Without it, install reads the
  artifact the package bundles at the record's artifact path under the data directory (Serwalker, in
  release archives and the Nix package), else the reference producer. Either way the bytes must match
  the digest and size the compatibility record declares
- `--json`: print the installation record as JSON

The compatibility registry is the only install authority: a hash with no record, a record that serves
no artifact variant for this host, a requested target the record does not serve, a profile whose digest
no longer matches, a source that is not a regular file, and any bytes that do not match the record's
declared digest and size are all refused with a nonzero exit and no store write. The published path is
store-relative and contained, so an absolute path, `..`, or a symlinked directory in the chain is
refused rather than followed.

Output names the store path, the artifact and profile digests, the host variant, the target, the
compatibility record digest, the protocol/model majors, and whether the result was idempotent
(`installed` or `already-installed`). Installing the same content twice writes nothing.

List:

```bash
flutterdec adapter list [--json]
```

Reports one row per compatibility record, with a state that is verified rather than inferred from file
existence: `verified`, `missing`, `corrupt`, `incompatible`, or `unavailable`. Exit status is 4 when any
entry is `missing` or `corrupt`, 0 otherwise, and nonzero with a message when the store's own state file
cannot be read.

`--json` prints an object with the rows under `adapters`.

## Provider reporting

`info`, `decompile` (`report.json`, under `adapter_selection.provider`) and each
side of `diff` (`old_provider`, `new_provider`) carry the same block. It is
built once from host facts and the protocol result, so the three surfaces cannot
describe one run differently.

- `requested_backend`, `resolved_backend`, `backend_mismatch`,
  `backend_fallback_reason`
- `adapter_executed`, `adapter_exec_path`, `containment`, `builtin_parser`, `profile_path`
- `core_fallback_reason`, `core_fallback_detail`, `core_fallback_effect`
- `producer_id`, `producer_version`, `producer_artifact_sha256`, `producer_trust`
- `registry_record_present`, `compatibility_record_sha256`, `parser_family_id`,
  `profile_id`, `profile_sha256`, `artifact_id`, `artifact_sha256`
- `host_os`, `host_arch` (the machine that ran) and `target_arch` (the machine
  the snapshot targets), which are separate facts
- `snapshot_identity_is_exact`, `identity_rejection`, `capabilities`, `warnings`

## Core recovery

Explicit `--adapter-backend internal` requests machine-code-only recovery. It never loads
a profile or registry, deserializes snapshot objects, or executes Serwalker. It reports
`internal_requested`, local producer provenance, and `adapter_executed: false`.
`builtin_parser` remains null on every path. Use `--adapter-backend serwalker` for the
separate, installed Serwalker executable; its exact registry record pins the artifact,
profile and input identity. See [Serwalker adapter setup](serwalker-adapter.md).

When nothing can parse a snapshot, core recovers what it can from the instruction
bytes. `core_fallback_reason` says which of these it was. An adapter was started only in
the last one, which reports `adapter_executed: true`:

| reason | meaning |
| --- | --- |
| `internal_requested` | the operator explicitly requested machine-code-only recovery |
| `identity_rejected` | not a FullAOT snapshot, or the hash did not come from a header |
| `no_compatibility_record` | the identity is exact and no record covers it |
| `compatibility_unsupported` | a record exists for the hash but not for this target or feature tuple |
| `adapter_not_installed` | a record authorizes an artifact that is not installed and could not be installed for this run; `core_fallback_detail` says why |
| `adapter_backend_unavailable` | the authorized adapter was started under `auto` and its interpreter, or every tool it drives, is not installed or configured |

What core recovery produces: ARM64 code candidates from frame prologues and
call targets, every one of them `heuristic` and unnamed. What it
does not: libraries, classes, class relationships, function names, the original
entry function, and any ObjectPool index space, all of which stay `unavailable`
with a diagnostic saying why.

A malformed registry, two records claiming one snapshot (`registry_ambiguous`),
a record that fails its own invariants, a profile that does not verify, and an
artifact whose bytes, installed or packaged, are not the ones the registry authorized are *not* fallback
conditions. They are integrity failures of the
installation and they stop the command. So does an adapter that was authorized,
spawned, and then failed for any reason but the last one in the table.

`--adapter-backend serwalker`, `--adapter-backend blutter`, and
`--adapter-backend r2-flutter` are refused rather than answered by core recovery when
the requested parser cannot be authorized. That includes a record whose `backends`
list does not name the pinned backend: Serwalker records serve `serwalker`, and the
reference producer's records serve `blutter` and `r2flutter`. The refusal is decided
before any artifact is resolved or spawned and reports `compatibility_unsupported`.
A started parser that fails is also an error, including under `auto`; a parsing
failure is not an unsupported-identity fallback. Pinning `blutter` or `r2-flutter`
without the tool installed fails too, as `adapter_reported_failure`.

## Error categories

Every failure prints `error category: <token>` on stderr alongside its message.
The message is for a human and may be reworded.

These tokens are [stable](#stability-in-01x): `input_unreadable`, `input_malformed`, `input_no_libapp`,
`input_unsupported_arch`, `input_no_snapshot`, `identity_rejected`, `no_compatibility_record`,
`compatibility_unsupported`, `adapter_not_installed`, `adapter_timeout`, `registry_artifact_rejected`,
`store_no_record`, `store_ambiguous`, `layout_no_data_directory`, `quality_gate_failed`, `output_index_invalid`,
`function_not_found`, `function_ambiguous` and `output_source_mismatch`. Treat any other as a plain failure.

With `--json`, a command that fails before it has a report to print also writes the failure to stdout:

```json
{
  "error": {
    "category": "input_unreadable",
    "message": "read input file: ./absent.so: No such file or directory (os error 2)"
  }
}
```

A command that has a report prints that report instead: `info` with `adapter_error_category`,
`decompile` with `passed: false`, and `adapter list` with the state of each entry. Invalid arguments
are reported as text on stderr only.

- identity and registry: `identity_rejected`, `registry_no_record`,
  `registry_target_mismatch`, `registry_feature_mismatch`, `registry_ambiguous`,
  `registry_malformed`, `registry_unsupported_version`, `registry_invalid_record`,
  `registry_profile_rejected`, `registry_artifact_absent`,
  `registry_artifact_rejected`
- a pinned `serwalker`, `blutter` or `r2-flutter` that cannot be served, by the
  reason it was refused: `identity_rejected`,
  `no_compatibility_record`, `compatibility_unsupported` (including a record that
  does not serve the pinned backend) or `adapter_not_installed`
- refused before any child existed: `record_invalid`, `record_digest_mismatch`,
  `unsupported_majors`, `identity_record_mismatch`, `target_mismatch`,
  `feature_mismatch`, `host_variant_mismatch`, `variant_not_in_record`,
  `artifact_path_rejected`, `artifact_not_executable`,
  `artifact_digest_mismatch`, `profile_rejected`, `producer_mismatch`,
  `binding_mismatch`, `input_rejected`, `request_rejected`,
  `output_handle_rejected`, `image_not_sealed`
- a child ran: `spawn_failed`, `workspace_failed`, `adapter_timeout`,
  `adapter_output_limit_exceeded`, `adapter_crashed`, `adapter_no_result`,
  `adapter_document_too_large`, `adapter_malformed_document`,
  `adapter_result_mismatch`, `adapter_model_path_mismatch`,
  `adapter_reported_failure`, `adapter_model_rejected`,
  `containment_unreported`, `adapter_io`
- installing into or reading the adapter store, including the install a run makes: `store_invalid_input`,
  `store_no_record`, `store_ambiguous`, `store_incompatible`,
  `store_artifact_source_rejected`, `store_artifact_digest_mismatch`,
  `store_path_rejected`, `store_profile_rejected`, `store_state_malformed`,
  `store_io`, `store_install_interrupted`
- resolving where the packaged data and the writable store are, before any
  command runs: `layout_executable_unknown`,
  `layout_data_dir_override_invalid`, `layout_no_data_directory`,
  `layout_no_data_home`
- a file named on the command line could not be read: `input_unreadable`
- it was read and cannot be analyzed: `input_malformed` (not a valid APK or ELF file), `input_no_libapp` (an APK
  without `libapp.so`), `input_unsupported_arch` (not ARM64), `input_no_snapshot` (no Dart AOT snapshot that can be
  read, as in `libflutter.so`)
- the run finished and a quality gate failed: `quality_gate_failed`
- `functions` or `show` could not answer from an output directory: `output_index_invalid`,
  `function_not_found`, `function_ambiguous`, `output_source_mismatch`
- `unclassified` for anything else

The category does not depend on which command hit the condition. A registry
record that fails validation reports `registry_invalid_record` through both
`adapter list` and `info`, because the typed error is carried up rather than
flattened into a message.

## Resolved locations

Neither directory depends on the current working directory.

- Read-only package data (`adapters/registry.json`, `data/*.json`, the packaged producer):
  `FLUTTERDEC_DATA_DIR`, else `<binary>/../share/flutterdec`, else `<binary>`, else `<binary>/../..`.
  The first candidate that actually holds `adapters/registry.json` wins, and an override that holds
  none is an error rather than a fallback. A symlink to the binary counts as the file it points to.
- Writable adapter store: `FLUTTERDEC_ADAPTER_STORE`, else `$XDG_DATA_HOME/flutterdec/adapters`, else
  `$HOME/.local/share/flutterdec/adapters`.
- Local symbol cache: `FLUTTERDEC_SYMBOL_CACHE`, else `<data home>/flutterdec/symbols`.

`FLUTTERDEC_INSTALL_FAIL_BEFORE=<lock|stage|publish_artifact|publish_state>` fails an install on purpose
before a named publish step. It exists so the "no partial state" guarantee can be tested.
