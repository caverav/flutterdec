# How flutterdec Works

This document explains the internals of `flutterdec` in a practical way, so you can understand the system without reading all Rust code first.

## What the tool does

Input:

- Android APK with Flutter AOT
- `libapp.so` directly

Output:

- pseudo Dart files (`.dart`) in a project-shaped tree
- `index.json` path-to-function mapping
- optional assembly files (`.s`) under `artifacts/asm/`
- optional IR files (`.json`) under `artifacts/ir/`
- quality report (`quality.json`)
- summary report (`report.json`)

Main goal:

- recover readable behavior from Flutter AOT ARM64 binaries using static analysis

## End to end pipeline

```mermaid
flowchart TB
  A[Input APK or libapp.so] --> B[Loader]
  B --> C[SnapshotBundle]
  C --> D[Adapter Runner]
  D --> E[ProgramModel JSON]
  E --> F[ARM64 Disassembler]
  F --> G[FunctionDisassembly]
  G --> H[LLIR and CFG Builder]
  H --> I[FunctionIr]
  I --> J[Pseudocode Emitter]
  J --> K[PseudocodeArtifact]
  K --> L[Quality Engine]
  L --> M[Artifacts on Disk]
```

## Command flow

```mermaid
sequenceDiagram
  participant User
  participant CLI
  participant Core
  participant Loader
  participant Adapter
  participant Disasm
  participant IR
  participant Decompiler

  User->>CLI: flutterdec decompile input -o out
  CLI->>Core: run_decompile(options)
  Core->>Loader: load_snapshot_bundle(input)
  Loader-->>Core: SnapshotBundle
  Core->>Adapter: run_adapter(exec, AdapterInput)
  Adapter-->>Core: ProgramModel
  Core->>Disasm: disassemble_program(model, isolate_instr)
  Disasm-->>Core: FunctionDisassembly[]
  Core->>IR: build_program_ir(disasm)
  IR-->>Core: FunctionIr[]
  Core->>Decompiler: emit_program(ir, symbol_names)
  Decompiler-->>Core: PseudocodeArtifact[]
  Core->>Core: quality_from_artifacts(...)
  Core-->>CLI: QualityReport
  CLI-->>User: quality JSON stdout
```

## Runtime modes

`flutterdec` currently exposes five command families, each with a different internal path:

1. `info`
- fast metadata path
- loader always runs
- the snapshot identity is gated first: a non-FullAOT, scanned-hash, or unsupported-target
  snapshot reports why it was refused and no manifest, path, or adapter is touched
- adapter runs only if the identity cleared that gate and a record authorizes one for the hash; it is installed first when the store lacks it
- APK inputs also run Android startup evidence extraction from `classes*.dex` and surface summary counts in JSON output
- no disassembly, no IR, no pseudocode writing

2. `decompile`
- full path from loader to pseudocode and quality gates
- writes artifacts under output directory
- fails after writing artifacts if the run set a quality gate and missed it
- supports `--target` to narrow output to one function by id or entry VA
- target mode can override scope filtering when the function is not in the selected scope, and records this in `report.json.target_selection.scope_overridden`
- supports analysis-engine profiles: `balanced` (default) and `light`
- profile defaults can be overridden with per-feature `--with-*` / `--no-*` engine flags (canonical model symbols, pool hints, semantic reporting, bootflow category seeding)
- can ingest the symbol table of the unstripped `libapp.so` and `map-symbols` target JSON made from it to improve direct call naming; they are applied by address, so the run fails unless the ELF file has the build id of `libapp.so` and `libapp.so` has a direct call or branch to every target in the summary, which has no build id of its own
- can also auto-ingest locally cached `map-symbols` target summaries by exact `libapp.so` build-id match when `symbols/manifest.json` is present; one that fails the same target check is reported and not applied
- external descriptive names replace generic placeholders like `sub_*` and `fn_0x*` when addresses match
- direct call targets are named from the whole model, not only from the `--function-scope` selection, so a call from app code into a framework or stdlib function prints the callee's recovered name; `--emit-ghidra-script` and `--emit-ida-script` carry unambiguous model names; body-only labels are kept for display/export but are excluded from call naming and IDA function creation
- auto-generated disassembler names such as `FUN_<hex>`, `nullsub_*`, `loc_*`, and `off_*` are also treated as generic placeholders during merge
- indirect `target_va` symbol rewrites apply the same generic-placeholder filter, so tool placeholders are not emitted as callable names
- pool target metadata now also emits deterministic `package_<pkg>_<Owner>_<method>` symbols for `package:*` libraries (not only `dart:*`/`package:flutter/*`)
- when stronger external names are available for the same VA, heuristic canonical names (`dart_*`/`flutter_*`/`package_*`) are replaced automatically
- recognized call names emit semantic intent comments (stdlib/runtime/native/package) next to call lines
- when intent is deterministic, callsites are rewritten to semantic paths and include `was: <original_name>` for traceability
- canonical `package_<pkg>_<Owner>_<method>` symbols are now rewritten to readable `pkg.Owner.method(...)` callsites with `package:<...>` intent tags
- package intent parsing now supports underscore-heavy owner/method tokens so generated call paths stay stable on sanitized class/method names
- framework intent parsing now supports underscore-heavy class/method tokens from sanitized machine names
- canonical Dart direct-call symbols preserve patch-library and owner segments in emitted semantic paths (for example `dart.core_patch.bool_patch.fromEnvironment` and `dart.typed_data.TypedData.offsetInBytes`)
- a call is named only from evidence about the callee: its recovered symbol name, a dispatch-table selector offset, or the indirect target expression (the `target_va` symbol or pool metadata of the slot the call branches through). An argument's contents are never a naming source, pool metadata included: a selector-shaped argument string is reported as `selector candidate, unverified: <x>` on unresolved indirect calls and dropped on direct calls; a library URI or owner marker in an argument never renames the callee. The target expression is not read for strings either: `pool[40 /* "_offsetInBytes" */].f8` is a field of a String object, so it is annotated and nothing more
- a selector reachable through `state.selector_hints` (a value stored into a field or slot and loaded back as the call target) is not evidence about the callee, so `str x1,[x0,#15]` then `ldr x9,[x0,#15]; blr x9` keeps the recovered target name instead of `dart.core.List.removeAt`
- pool selector metadata names a call only when it also carries an owner class. A selector name alone does not say which class declares it: Serwalker's `Map._fromLiteral@0150898` (no class edge) was read as `map` and printed `dart.core.map()` at 52 LocalSend 1.17.0 sites, and the call now keeps the `target_va` symbol `Map__fromLiteral_0150898`. The library a slot was recovered from never names a method on its own, so there is no `<library>.invoke` name either
- selector-backed intent can also rewrite indirect callsites from the indirect target expression and annotate `indirect via: <target_alias>`
- when a call argument is exactly `pool[<idx>]` and a string hint is known, it is rendered as `"value" /* pool[<idx>] */`
- a `Field` pool entry is rendered as `pool[N /* field: X */]` (and ` (field: X)` in the assembly listing and in Ghidra and IDA comments), never as a string literal
- an `Immediate` pool entry is rendered as `pool[N /* imm: V */]` (and ` (imm: V)` in the assembly listing and in Ghidra and IDA comments): decimal, and for a negative value or one from `0x10000` up also the 64-bit pattern, `3238371032 (0xc1059ed8)`. It gets no type and feeds no inference, because the model does not say whether the bits are an integer or a double. Loaded into a `d` register it is a double and prints as one: `1.0`, or `pool[N] (double: 1.0)` in the listing and the comments
- a `String` pool entry is `pool[N] = "<literal>"` in the assembly listing and in Ghidra and IDA comments: the literal the pseudocode prints, cut at 160 characters with `...` after the closing quote. A string over 256 bytes has no hint and stays `pool[N]` everywhere
- a pool string prints as a one-line literal: `\n`, `\r` and `\t` keep their short escape, other control characters, line separators and bidirectional controls are escaped as `\u{..}`, and inside a comment `*/` and `/*` print as `*\/` and `/\*`
- a direct tail call (a `b` that leaves the function) prints `return <name>(...); // tail call` when the table that names direct calls has a name for the target that is not a placeholder such as `sub_<va>`, and `return tailCall_0x<va>(...);` otherwise. It is not counted as a call
- non-exact pool expressions preserve structure and gain inline pool mapping comments (`pool[<idx> /* "value" */]`)
- selector evidence names an indirect call when it is pool metadata on the indirect target expression that carries an owner class; a selector in a call argument, or a pool string the target slot merely holds, is only reported, never used to rename the callee
- selector resolution also uses pool metadata to build deterministic owner-qualified semantic paths when the metadata is evidence about the callee (the indirect target expression); in ProgramModel v5 a pool entry carries only `kind`, `value`, and `target_va`, so owner and library come from the function that `target_va` points at, resolved through typed `ClassId`/`LibraryId` edges; the same metadata on a call argument names nothing
- owner-only metadata (a selector plus a resolved owning class whose library is unknown) can still deterministically rewrite to owner-qualified call paths (`owner:Class.method`) when that evidence is about the callee
- where the model resolves no owner at all, host-side `ProgramHints` can supply a selector or owner; a hint never overrides a model fact
- if pool metadata carries `target_va` and symbol resolution for that VA is non-generic, indirect callsites can rewrite through that symbol path with `target_va` traceability comments
- selector extraction ignores file/URI/path-like strings to reduce false-positive selector claims
- unresolved `dispatchTarget` callsites use callable target form `<resolvedTarget>(...)` when the target expression is known, and otherwise `dispatchTarget(...)` itself, because the lifter never recorded what the register held and nothing in the binary names the callee `invoke`; a library URI in an argument does not supply a semantic invoke path
- noisy dispatch slot target expressions like `reg21.f0` are normalized behind a readable alias (`dispatchTargetFn`) before unresolved callable calls
- unresolved generic indirect aliases (for example `indirectTarget9`) now render as callable fallback `<target>(...)` before resorting to raw `dynamicCall(...)`
- stack-pointer offset arguments print as addresses (`(sp - 0x10)`), while `sp[-0x10]` is the value that slot holds, so a loaded value is never folded back as an address
- wrapped member-access chains are normalized to cleaner dotted form when safe (for example `((((obj.f7)).f23)).f7` -> `obj.f7.f23.f7`)
- canonical names derived from adapter class/library ownership can deterministically label Flutter framework calls (`framework:flutter.*`), Dart stdlib calls (`stdlib:dart.*`), and package-owned calls (`package:*`)
- argument/local declaration typing uses deterministic context from semantic call ownership and literal assignments, allowing concrete types like `flutter.widgets.State`, `dart.async.Future`, `String`, and `bool` instead of defaulting to `dynamic`; a `dslotN` is a `double`, the only thing Dart passes in a `d` register

3. `adapter`
- management path for adapter installation and listing
- installs into the writable adapter store, verified against the compatibility registry
- reports a verified state per record rather than whether a file exists
- does not inspect binaries directly

4. `map-symbols`
- compares a stripped and unstripped ARM64 ELF pair, which must have the same GNU build id
- extracts function symbols from the unstripped binary
- scans direct call targets in the stripped binary and resolves them to exact/nearest symbols
- writes mapping artifacts under output directory

5. `engine-fingerprint`
- inspects ELF metadata, note sections, and marker strings
- emits build-id and version hints with a confidence score
- optional JSON artifact for reproducible comparisons

## Pipeline walkthrough with concrete contracts

This table shows what each stage consumes and produces.

| Stage | Consumes | Produces | Main code |
|---|---|---|---|
| Loader | APK or ELF bytes | `SnapshotBundle` | `crates/flutterdec-loader/src/lib.rs` |
| Adapter runner | `SnapshotBundle` slices + VAs | `ProgramModel` | `crates/flutterdec-adapter/src/lib.rs` |
| Disassembler | `ProgramModel.functions` + isolate instructions | `FunctionDisassembly[]` | `crates/flutterdec-disasm-arm64/src/lib.rs` |
| IR builder | `FunctionDisassembly[]` | `FunctionIr[]` | `crates/flutterdec-ir/src/lib.rs` |
| Decompiler | `FunctionIr[]` + symbol map | `PseudocodeArtifact[]` | `crates/flutterdec-decompiler/src/lib.rs` |
| Quality/reporting | model + disasm + pseudo + options | `QualityReport` + report files | `crates/flutterdec-core/src/lib.rs` and `crates/flutterdec-core/src/pipeline/*.rs` |

## Decompile lifecycle in pseudo code

This is the effective high-level control flow in `run_decompile`:

bundle = load_snapshot_bundle(input)
key = bundle.identity.exact_selection_key()   // FullAOT/header gate
record = load_registry("adapters/registry.json").select(key)
profile = verify_profile(record.profile, record.profile.sha256)
artifact = verify_host_variant(record.artifact, host_os, host_arch)
model = run_adapter(artifact, bundle, record, profile)
scoped_model = apply_scope_filter(model, function_scope, app_package_filters)
selected_model = apply_target_filter(scoped_model, model, target?)  // optional --target id/va

if selected_model.arch != "arm64":
    fail

disasm = disassemble_program(
    selected_model,
    bundle.isolate_instr,
    bundle.isolate_instr_va,
    target ? none : focus,
    target ? none : max_functions
)
ir = build_program_ir(disasm)
symbols = merge(selected_model.functions names, disasm names)
symbols = merge(extra ELF symbols, with generic-name replacement policy)
symbols = merge(extra symbol-map targets, exact-only unless nearest explicitly enabled)
symbols = normalize external names (demangle + canonical runtime/native/stdlib aliases)
symbols = canonicalize adapter-owned Dart/Flutter standard names from selected_model class/library metadata
pseudo = emit_program(ir, symbols)

write project-shaped .dart tree, one file per library by default
write index.json mapping each function to its file and line span, plus pubspec.yaml and README.md
optionally write asm files under artifacts/asm
optionally write ir files under artifacts/ir

quality = quality_from_artifacts(selected_model, disasm, pseudo, options)
write quality.json
write report.json

if !quality.passed:
    fail with path to quality.json
```

Important detail:

- quality evaluation happens after artifacts are generated
- this is intentional so failed runs still leave useful files for debugging

## Repository map

- `crates/flutterdec-cli`: command parsing and command dispatch
- `crates/flutterdec-core`: orchestration, file output, quality gates, stripped/unstripped call-target mapping, and ELF engine fingerprinting
- `crates/flutterdec-loader`: APK and ELF loading, snapshot symbol extraction, and shared APK session caching
- `crates/flutterdec-adapter`: adapter process management and model contract
- `crates/flutterdec-disasm-arm64`: instruction decode and annotations
- `crates/flutterdec-ir`: LLIR construction and CFG recovery
- `crates/flutterdec-decompiler`: structured pseudo Dart emission and readability passes
- `adapters/python/adapter_template.py`: default adapter implementation
- `schemas/program-model-v5.schema.json`: generated JSON Schema for ProgramModel v5

## Data models

### SnapshotBundle

Produced by loader. Contains:

- snapshot bytes (`vm_data`, `isolate_data`)
- instructions bytes (`vm_instr`, `isolate_instr`)
- base virtual addresses for instruction images
- detected snapshot hash
- normalized arch (`arm64`)

Example shape:

```text
SnapshotBundle {
  input_path: ".../app.apk",
  libapp_path: "lib/arm64-v8a/libapp.so",
  arch: "arm64",
  snapshot_hash: "63f9...abcd",
  vm_data: Vec<u8>,
  isolate_data: Vec<u8>,
  vm_instr: Vec<u8>,
  isolate_instr: Vec<u8>,
  vm_instr_va: 0x....
  isolate_instr_va: 0x....
}
```

### ProgramModel v5

Produced by the adapter. v5 is the only accepted contract: `ProgramModel::from_json`
rejects `model_version: 4` as unsupported and rejects documents carrying `schema_version`
as legacy models; there is no migration path. Fields:

- `model_version` (always 5)
- `producer` (id, version, artifact SHA-256, host-assigned trust)
- `input` (the host's snapshot identity plus the region table with digests)
- `compatibility` (record digest, parser family, profile id and digest)
- `capabilities` (per-domain `complete` / `partial` / `unavailable`)
- `libraries[]`, `classes[]`, `functions[]`, `codes[]`
- `object_pool` (index space, optional geometry, entries)
- `diagnostics[]`
- `extensions` (the only object that accepts undeclared keys)

Four properties are what separate it from v3:

- **Unknown is representable.** A function name is `Option`, a class's library is
  `Option`, a superclass edge is `Option`. A function whose name was not recovered has
  no name, rather than being called `sub_1234`.
- **Every fact carries provenance.** `exact`, `derived`, or `heuristic`, and only a
  heuristic fact may carry a `confidence`. Per-domain capabilities say how much of a
  domain was recovered, and validation rejects a model whose capability claims
  contradict its contents.
- **The host decides, the adapter reports.** Identity, producer, and compatibility are
  compared against what the host selected. An adapter cannot promote its own trust,
  change which snapshot it was given, or claim a different compatibility record.
- **Identity is a gate, not a label.** A snapshot that cannot produce an exact selection
  key never reaches manifest loading, executable resolution, or a process spawn; it is
  refused with the typed rejection rather than run under a lower trust level. Every
  producer record that exists therefore says `local`.

In v5, a function declaration stores its typed `code_id`; the referenced `Code` owns the
machine-code range, section base, and provenance once. Its `entry_points` list records
callable addresses, with all kinds for an address grouped under one `va`. The list must
contain at least one callable entry. A code body's start is not assumed to be callable, and a call target is resolved only through an explicit entry point.

Minimal example, from a producer that recovered code ranges and nothing else:

```json
{
  "model_version": 5,
  "producer": {"id": "flutterdec-local-python", "version": "unknown", "artifact_sha256": "9f2c...", "trust": "local"},
  "input": {
    "identity": {"hash": "63f9...", "hash_source": "header", "kind": "full_aot", "target_arch": "arm64",
                 "features": {"raw": "product arm64 compressed-pointers", "normalized": ["arm64", "compressed-pointers", "product"]},
                 "pointer_compression": "compressed"},
    "regions": [{"region": "isolate_instructions", "size": 8192, "sha256": "1a2b...", "virtual_address": 6635520, "executable": true}]
  },
  "compatibility": {"record_sha256": "44de...", "parser_family_id": "flutterdec-local-python", "profile_id": "3.9.0", "profile_sha256": "7b10..."},
  "capabilities": {"libraries": "partial", "classes": "unavailable", "class_relationships": "unavailable",
                   "functions": "partial", "function_names": "unavailable", "object_pool": "partial", "pool_index_space": "unavailable"},
  "libraries": [{"id": 0, "uri": "package:app/main.dart", "display_name": null, "provenance": "heuristic"}],
  "classes": [],
  "functions": [{"id": 0, "code_id": 0, "name": null, "owner": null}],
  "codes": [{"id": 0, "range": {"start_va": 6640668, "size": 320}, "code_section_va": 6635520,
             "provenance": "heuristic", "entry_points": [{"va": 6640668, "kinds": ["entry"]}]}],
  "object_pool": {"index_space": "ordinal", "geometry": null,
                  "entries": [{"index": 0, "kind": "string", "value": "package:app/main.dart",
                               "target_va": null, "provenance": "heuristic", "confidence": null}]},
  "diagnostics": [{"code": "domain_not_recovered", "severity": "warning", "subject": "function_names",
                   "message": "no function names are recoverable from instruction bytes alone"}],
  "extensions": {}
}
```

### Adapter protocol v1

One adapter run is one process invocation. The host writes the snapshot regions (four, or
the two isolate ones for the single image of Dart 3.13 and later)
and the verified profile into a scratch directory along with a request document, runs the adapter there, and
reads back a result document plus the model.

The request carries the protocol and model majors, the host's identity, the producer
and compatibility records to echo, the requested backend, one relative
`InputHandle` per region (path, size, SHA-256, load address), and the output path.
Snapshot bytes are never embedded: a request for a half-gigabyte snapshot is a few
hundred bytes. There is no session, no JSON-RPC lifecycle, and no persistent worker.

The result carries the same two majors, a structured status (`ok` / `unsupported` /
`failed`), the model path on success, a stable error code on failure, the backend that
actually ran, an optional fallback reason, and diagnostics.

Backends are a closed vocabulary of four tokens - `internal`, `serwalker`, `blutter`, `r2flutter` -
and the request's `requested_backend` and the result's `resolved_backend` spell them the
same way, so a producer can answer with the token it was handed. `requested_backend` is
additionally allowed to be `auto`, which is the only case in which a producer may pick a
backend and the only case in which `fallback_reason` may be set: a pinned backend fails
rather than substituting.

Each compatibility record also lists the backends its adapter serves in
`backends`: `serwalker` for Serwalker records, `blutter` and `r2flutter` for the
reference producer. The host compares a pinned backend against that list before it
resolves an artifact or spawns anything, so `--adapter-backend serwalker` is never
handed to a producer whose only possible answer is a refusal. `auto` runs the
record's adapter, installing it first when the store ledger does not record it as
installed for that record, and recovers in core as described below when that is not
possible. The host refuses an `auto` result that
resolved a backend the record does not list. `internal` is core's own recovery and no
record can list it, so an adapter never answers with it.

### When no adapter parses the snapshot

An explicit `internal` request uses machine-code-only recovery. It does not read a
profile, consult the registry, deserialize snapshot objects, or spawn an adapter.
Serwalker is a separate protocol-v1 executable selected by an exact registry record,
and the default backend wherever such a record exists. The checked-in registry pins
each Serwalker profile but not the executable, whose bytes only exist once a package
is built: packaging bundles it at `share/flutterdec/artifacts/flutterdec-serwalker`
and writes its digest into the staged registry, and installing publishes that
bundled file. The host stages the verified profile bytes at `in/profile.json`; the
adapter checks them against the compatibility binding before decoding. No filename-based recipe
discovery is used for an authorized adapter invocation.

External selection can end without an adapter to run: the identity gate refused the snapshot, no
compatibility record covers it, a record exists but not for this target or
feature tuple, or a record authorizes an artifact that is not installed and could not be
installed, for example because the store is read-only. Under `auto`, an adapter that runs
and reports `backend_unavailable` ends the same way: it drives external tools, none of
them is installed or configured, and nothing looked at the snapshot. So does one that exits 127
without a result, because its interpreter is missing. None of those is a fact about a
broken installation, and none of them is a reason to stop.

Core recovers what instruction bytes can support: code ranges from Dart frame
pushes (`stp x29, x30, [x15, #imm]!` right after a return, branch, trap or call)
and from every `bl` target, each range bounded by the next start and capped at
32 KiB. A push that an earlier conditional branch reaches opens the frame of a
slow path, so the function starts where the code with that branch does. Every
one is `heuristic` and carries no name and no owner, because a prologue is
evidence of a boundary and of nothing else. `libraries`, `classes`,
`class_relationships`, `function_names`, `object_pool` and `pool_index_space`
stay `unavailable`, each with a diagnostic naming why, so nothing downstream can
mistake a scan for a parse. The model has no compatibility binding at all
(`compatibility: null`): writing one would mean inventing a record digest, a
parser family and a profile that no registry ever selected. It goes through the
same `validate` an adapter model does.

The conditions that stay loud are the ones about the installation rather than
about the snapshot: a malformed registry, two records claiming one snapshot, a
record that fails its own invariants, a profile that does not verify, an
artifact whose bytes are not the authorized bytes, and any adapter that was
authorized, spawned, and then failed for a reason other than those two.
Ambiguity belongs on that list rather than with the unsupported-snapshot reasons: it
says the registry cannot name a parser for a snapshot the host may well have one for,
so recovering heuristically would answer a broken install with a plausible-looking
result.
A pinned external backend is also refused rather than answered, for the same
reason the protocol refuses substitution inside a run.

Automatic installation follows the same split. A run installs what the store never had
and what an earlier record authorized, because the ledger shows both. A file that differs
from what a current ledger entry claims was changed by something other than flutterdec, so the run stops
instead of overwriting it.

### Adapter execution containment

An adapter is a third-party executable, so the host treats one run as a bounded,
one-shot job.

Everything is decided before a process exists. Before `run_adapter` spawns anything it
re-derives, from the compatibility record rather than from the caller: the record's own
SHA-256, the protocol and model majors, the snapshot hash, the target architecture, the
canonical feature tuple, the host artifact variant, the profile digest, and the artifact
digest and size. It also requires the executable to be a regular file with an execute
bit, to live inside the adapter store, and to be exactly the path the record names; the
producer record and compatibility binding to follow from the record; and every snapshot
region and the output handle to be usable. Each refusal is a distinct `HostError`
variant, and the ones that mean "no process was created" answer `true` to
`HostError::is_pre_spawn`.

It also requires the store ledger to hold an installation for *this* record on this
host. A file that satisfies every check above is still only a file: two records can name
one artifact path with one digest — the shipped registry has exactly that pair — so
installing for one of them leaves bytes on disk that the other's checks all pass.
`<store>/store.json` is what records which record an install was authorized under, and it
is the same ledger `adapter list` reports from, so a record the listing calls
`unavailable` cannot execute and a record it calls `verified` is not refused for want of
an install. The refusal is `HostError::NotInstalled`, carrying the `EntryState` the
listing would print. Digest verification is unchanged and still runs: the ledger says an
install happened, the digest says the bytes are the authorized ones, and both are
required.

The bytes that run are the bytes that were checked, and a mode bit is not what makes
that true: the owner of a `0500` file can `chmod` it back, rename it, unlink it, or drop
a different file at the same name. So the store artifact is read once, digested from that
buffer, and turned into an executable inode the host holds open for the rest of the run.

On Linux that inode is an anonymous, write-sealed `memfd` that never had a name, and the
child is created from the descriptor with `execveat(AT_EMPTY_PATH)`, which resolves the
inode and never a path. The seals (`F_SEAL_WRITE`, `F_SEAL_GROW`, `F_SEAL_SHRINK`,
`F_SEAL_SEAL`) are added and then read back with `F_GET_SEALS` before anything is
executed, and a host that cannot create the anonymous file, write all of it, or prove the
whole seal set refuses the run with `HostError::ImageNotSealed` before a process exists.
It does not quietly execute a named file instead: that would withdraw the guarantee
exactly on the kernels — old, or seccomp-restricted — where it is worth the most. There
is no invocation copy for a same-user process to find, `chmod`, rename, or overwrite, and
scripts still work because the kernel hands a `#!` interpreter `/dev/fd/N`, which is the
held descriptor and not a name on any filesystem, so the descriptor is deliberately left
open across the `exec`.

Darwin cannot execute a descriptor at all. `/dev/fd/N` there is not a second name for the
file behind it: it is a node whose reported mode is the *descriptor's* access mode, so it
never carries an execute bit, and `execve` on it is refused with `EACCES` whether the file
is still linked or not. There is no `fexecve` and no `execveat`. So there the image is a
file created `O_EXCL` at mode `0500` inside the private invocation directory, written,
reopened read-only, and then made immutable through that descriptor rather than through
its name. While the flag is set the kernel refuses a write, a truncation, a rename and an
unlink through the name, so the name and the bytes stay welded together for the whole run;
the freeze is lifted through the same descriptor when the workspace is removed. Failing to
establish it is the same typed pre-spawn refusal, with the name taken back out.

That is less than Linux gets, because the flag is a user flag and its owner may clear it —
and a same-user attacker is the owner. Two things follow. The child re-checks, immediately
before `execve` and after every containment control is in place, that the pathname it is
about to execute still resolves to the descriptor the host has held since it verified the
bytes (same device, same inode) and that the freeze is still on it. A name that has been
re-pointed or thawed is not executed: the run ends as `HostError::ImageNotSealed` with no
process created and the workspace removed as usual. The check allocates nothing, takes no
locks, and is two `stat` calls.

What that reaches is narrower than it looks, and the exact edge matters. Comparing device
and inode against the held descriptor catches every attack that puts a different object at
the name: unlink-and-replace, rename, a swap of one file for another, anything at all that
moves the inode. Re-reading the flag catches a name left thawed. What neither half catches
is an owner who clears the flag, rewrites the bytes through the same inode, and sets the
flag again: afterwards the device matches, the inode matches and the flag is present, so
the check passes and the rewritten bytes are what executes. Only re-reading the whole image
between the check and the `execve` would see that, and the platform cannot make those two
atomic, so it is not attempted.

So the state is reported rather than claimed. The containment report carries
`image_integrity` alongside the other controls: `applied` only for the sealed anonymous
inode whose whole seal set the host read back off the descriptor it executed, and
`unavailable` on Darwin with a reason naming the frozen pathname the image rests on,
`UF_IMMUTABLE`, the fact that its owner can clear it, and that image integrity is
therefore best effort. That residue is exactly what "best effort" is there to admit: the
Darwin image is narrowed as far as the platform allows and is never described as sealed.

Either way an adapter is exactly one file: nothing else in the store is beside the running
script, because nothing else in the store was authorized by the record.

One containment control has to give way to this. Asking for an empty route table without
privileges means asking for a user namespace, and some kernels answer that by placing the
caller under a mandatory access control profile instead of by refusing it. Such a profile
decides what may be executed by pathname, which the Linux image does not have, so a child
that took the namespace could no longer start the adapter. The host reads that switch
before it forks and skips the user-namespace route where it is set, reporting network
isolation unavailable rather than claiming it at the price of the run.

The child that does run gets a private invocation directory (mode `0700`) holding
read-only input handles under `in/`, its output under `out/`, and its own `HOME` and
`TMPDIR`; a cleared environment plus a small allowlist (`PATH`, locale, `XDG_CACHE_HOME`,
and the variables the checked-in producer reads to find an external backend);
`/dev/null` on stdin; its own session and process group; and close-on-exec on every
inherited descriptor above the standard three. The directory is removed on every path,
including timeout and including one an adapter deliberately made unwritable.

`XDG_CACHE_HOME` is the one variable that lets a backend keep something across runs, and
it is passed through rather than set because the choice is the operator's. With it
unset, an external backend that builds itself on first use caches inside the private
workspace and rebuilds on every invocation; with it set, it caches where the operator
already keeps caches. The Blutter bridge is the backend this matters to: its wrapper
keys its source cache on `XDG_CACHE_HOME`, falling back to `$HOME/.cache`.

The host holds an overall wall-clock deadline and caps stdout, stderr, the result
document and the model. On a timeout or a cap breach it signals the whole process group,
waits, and reaps. It signals the group after a clean exit too: a backend that shelled
out and abandoned a grandchild leaves one behind on the clean path as well, and that
grandchild would otherwise hold the host's pipes open. Diagnostics quote a bounded,
escaped tail of child output, never the whole stream.

The child also applies `RLIMIT_CPU`, `RLIMIT_FSIZE`, `RLIMIT_AS`, `RLIMIT_NPROC` and
`RLIMIT_NOFILE`, and on Linux drops into an empty network namespace where the host
permits one.

None of that is claimed unless it was established. The child applies each control
between `fork` and `exec` and writes one fixed-size record of per-control outcomes back
through a close-on-exec pipe; the host turns that record into a containment report where
each control is either `applied` with its bound or `unavailable` with the reason. The
report appears in `flutterdec info --json` under `provider.containment` and in
`report.json` under `adapter_selection.provider.containment`.

Platform differences are stated rather than smoothed over. Darwin does not enforce
`RLIMIT_AS`, offers no network namespace, and gives no cheap way to observe the per-user
task count, so all three are reported `unavailable` there instead of being set and
assumed. `RLIMIT_NPROC` counts every task of the real user id, so the budget on Linux is
the host's current task count plus an allowance; when the child gets its own user
namespace the count restarts there, and the budget becomes the allowance alone.

### FunctionDisassembly

Produced by disassembler. Per function:

- function metadata (`id`, `entry_va`, `size`, and optional `name`/`owner_class`).
  `name` is `None` when the model recovered none; the printed label is then derived from
  the entry address (`fn_0x<va>`), so an address-derived string can never be read back as
  a recovered name
- decoded instruction list (`AsmInstruction[]`)
- per instruction annotation (`call`, `branch`, `return`, `pool[<index>]`, `poolOff[<displacement>]`, empty)

Example instruction:

```json
{
  "va": 6640704,
  "word": 2545131072,
  "mnemonic": "bl",
  "op_str": "#0xea32e8",
  "annotation": "call"
}
```

### FunctionIr

Produced by IR builder. Contains:

- basic blocks
- block leader addresses
- block successors and predecessors
- LLIR instruction categories (`Call`, `Branch`, `Jump`, `Return`, `Trap`, `LoadPool`, `RuntimeCheck`, `Other`)

Design note:

- IR is intentionally low-risk and predictable
- no aggressive graph rewriting at this stage
- most readability work is deferred to the decompiler

### PseudocodeArtifact

Produced by decompiler. Contains:

- full pseudo source text
- per function counters for control flow and call quality

The counters let the quality engine detect regressions without parsing ASTs.

## Stage by stage internals

## 1) Loader

Main tasks:

- if input is APK, locate `libapp.so` in `lib/arm64-v8a/` or fallback paths
- parse ELF symbols
- locate Flutter snapshot symbols:
  - through Dart 3.12: `_kDartVmSnapshotData`, `_kDartIsolateSnapshotData`,
    `_kDartVmSnapshotInstructions` and `_kDartIsolateSnapshotInstructions`
  - since Dart 3.13.0: `_kDartSnapshotData` and `_kDartSnapshotText`, one image for both,
    which fills `isolate_data` and `isolate_instr` and leaves the VM regions empty
- convert VA to file offsets
- extract byte ranges
- detect snapshot hash from snapshot headers

Key implementation details:

- APK mode now creates one shared loader session per run, so manifest reads, `classes*.dex` startup scans, `libapp.so` extraction, and `libflutter.so` engine fingerprint lookup reuse one indexed ZIP view instead of reopening the APK for each stage
- APK mode scans preferred lib paths first, then fallback file names
- ELF symbol lookup merges dynamic and static symbol tables
- symbol VA is converted to file offset through program headers
- symbol spans are bounds checked against file size before slicing

Key functions:

- `load_snapshot_bundle`
- `find_libapp_in_apk`
- `collect_symbols`
- `read_symbol_span`
- `detect_snapshot_hash`

Failure modes:

- missing `libapp.so`
- unsupported machine type
- missing or zero-sized symbols

## 2) Adapter runner

The adapter is process based. Core writes input binaries to temp files, runs adapter executable, and reads `model.json`.

The current Python template adapter:

- drives `r2flutter` or Blutter, in that order under `auto`, and reads no snapshot bytes itself
- reports `backend_unavailable` when no tool it could use is installed or configured, and `parse_failed` when one is and fails, which includes a configured one that cannot start
- core supports `auto|internal|serwalker|blutter|r2flutter`; the reference Python producer supports `blutter|r2flutter`, `internal` is core's own recovery, and Serwalker is a separate executable
- in Blutter mode, parses `asm/*.dart` and `pp.txt`; a declaration it cannot parse yields a function with no name, not a synthesized one
- in r2flutter mode, shells out to `r2flutter -jH/-ji/-jc/-jxz/-jzz/-jp` and maps the AOT instruction table, class table, and ObjectPool-referenced strings onto the model
- emits ProgramModel v5 and an adapter protocol v1 result

No backend invents a library, class, function name, or pool index it did not recover.
When a domain comes back empty it is reported `unavailable` with a diagnostic saying
why, which is what lets a reader tell "this snapshot has no such thing" apart from
"this backend cannot see it".

### Pool index space

`object_pool.index_space` says what an entry's `index` counts. `hardware` means a real
`ObjectPool` entry index, the value a `ldr xN, [x27, #disp]` resolves to; it requires
`geometry` (`entries_offset`, `word_size`), and core converts displacements with
`index = (disp - entries_offset) / word_size`. `ordinal` means a position in the
producer's own list, which carries no address meaning at all.

The Blutter backend is ordinal: its entries come from `pp.txt` and are numbered by their
position in it. Built-in Serwalker reports hardware indexes from the
deserialized ObjectPool instead. Core reads the declared
index space and skips pool value and semantic hints entirely rather than joining two
unrelated index spaces, which would attach real-looking strings to the wrong slots.
Validation makes the two consistent by construction: `hardware` without geometry is
rejected, and `ordinal` with geometry is rejected. `report.json.pool_metadata` records
`index_space_authoritative`, the geometry, and `hints_suppressed_reason`.

Validation in Rust enforces, before any model reaches core analysis:

- `model_version` is 5; a `schema_version` field is a legacy model and is rejected
- identity, producer, compatibility, and the region table match what the host selected
- no duplicate ids or pool indexes, no dangling references, no superclass cycles
- canonical ascending order for every collection, so equal models serialize equal
- no placeholder strings standing in for unrecovered names
- confidence only on heuristic facts, and only within `[0, 1]`
- capability claims that match the model's contents, and a diagnostic for every
  unavailable domain
- checked arithmetic on every address: no overflowing or empty code body, every body
  inside a declared executable region, every entry point inside its body, and every pool
  target inside an executable region
- entry-point addresses and kinds are unique, sorted, and grouped canonically; empty
  entry-point and kind lists are rejected

Execution model:

- core writes the snapshot regions and a protocol v1 request into a scratch dir
- the adapter runs there as a child process, given only relative paths
- the adapter writes the model to the requested output path and a result document
- Rust parses the result, checks it answers the request, then parses and validates
  the model against the host's own view before returning it

Why process-based adapters:

- keeps parser logic isolated from core binary
- allows faster adapter iteration in Python
- makes version-specific parser replacement simple

Key functions:

- `CompatibilityRegistry::select`
- `RegistrySelection::load_profile`
- `RegistrySelection::resolve_current_artifact`
- `run_adapter`
- `validate::validate`

## 3) Disassembler

Uses Capstone ARM64 mode.

Important behavior:

- emits best effort disassembly; if decode fails, uses raw 4-byte words
- tags instruction classes:
  - direct or indirect call
  - jump
  - conditional branch
  - return
- detects pool loads and annotates them with the resolved entry, `pool[index]`
  - direct form: `ldr xN, [x27, #disp]`
  - page form: `add xD, x27, #K, lsl #S` followed by `ldr xN, [xD, #off]`, which Dart
    emits whenever the displacement exceeds the load-immediate range and which is the
    majority of pool traffic in real binaries
  - page bases are tracked per function and dropped on any write to the register or on
    control flow, so a stale base can never invent a slot
  - with an ordinal index space the annotation is `poolOff[<byte displacement>]`
    instead, which is honest about what is known and never matches a value hint

Filtering behavior:

- `focus_prefix` can restrict functions by name or owner class prefix
- `max_functions` bounds output volume for fast sampling runs

Fallback behavior:

- if Capstone is unavailable or decode fails, function bytes are emitted as 4-byte words
- pipeline continues instead of crashing

Key functions:

- `disassemble_program`
- `decode_function`
- `annotation_for`

## 4) IR and CFG

IR builder is intentionally simple and deterministic:

- classify each asm instruction into LLIR op kind
- detect block leaders:
  - function entry
  - branch and jump targets
  - the instruction after a branch, jump, return or trap
- build blocks by VA ranges
- derive CFG edges from terminator behavior

This keeps CFG generation stable even with partial instruction quality.

Leader and edge logic:

- branch target becomes leader
- branch fallthrough becomes leader
- jump target becomes leader
- return and trap (`brk`) have no outgoing edge
- non-terminator block falls through to next block

Key functions:

- `build_function_ir`
- `build_program_ir`
- `llir_from_disasm`

## 5) Decompiler and readability pipeline

The decompiler has two layers:

1. lifting while walking blocks:
- register value tracking
- comparison tracking for condition reconstruction:
  - `cmn x, #n` is how a comparison with a negative constant is encoded, so it is written as one: `x == -1`
  - `<`, `<=`, `>` and `>=` between integers are signed, as in Dart; an unsigned comparison is written `unsignedLess(a, b)`, `unsignedLessOrEqual(a, b)`, `unsignedGreater(a, b)` or `unsignedGreaterOrEqual(a, b)`, because a range check such as `x - 0x3b <= 1`, read as signed, would also hold for every `x` below `0x3b`
  - after `fcmp`, `lt`, `le`, `hi` and `hs` also hold when an operand is a NaN, and `<`, `<=`, `>` and `>=` do not, so they are written as the negated opposite: `b.le` is `!(a > b)`
  - after `fcmp`, `vs` holds when an operand is a NaN, so it is written `isNaN(a) || isNaN(b)`, without the operands that are numbers
- double arithmetic, as operators and `sqrt(a)`, with `toDouble`, `toFloat32`, `truncateToInt`, `floorToInt`, `ceilToInt`, `bitsToDouble` and `doubleToBits` for the conversions; single-precision and vector arithmetic is not lifted, and its result keeps the register name
- the result of a function, read from `x0`, or from `d0` when a path to a `ret` writes `d0` last: a function that returns an unboxed double leaves nothing meaningful in `x0`
- basic memory and local handling
- values that differ between the paths into a block: a register the code after the merge reads becomes a local, and each path assigns it just before the merge, so a value computed only in a register is not lost:
  - a loop counter or accumulator is assigned before the loop and again at the end of each iteration: `tmp13 = (((tmp13 * 0x2021) ^ tmp14) & 0xffffffffffff);`
  - when every path brings the same value, that value is used and there is no local; a local that nothing reads is not written either
  - a register that a path leaves with no known value is assigned its register name on that path: `tmp3 = reg5;`
  - finding them takes several renderings of the function; one that has not settled after 24 is rendered without these locals, and the registers read as regN
- a value that names a register is dropped when that register is written, so `reg9 + 1` is never read after `x9` changed
- a computed value too long to substitute (over 512 characters) is written once as `final tN = ...;`
- call emission for direct and indirect targets
- calls through the dispatch table, as `receiver.sel<offset>(arguments)`, with the arguments the call site shows:
  - a callee takes all its arguments on the Dart stack, or its receiver in `x1` and the next ones in registers; a receiver in an outgoing slot (`[x15, #N]`) tells the first kind, and there the slots give the list exactly
  - in the second kind an argument is a register, in order from `x2`, that the block wrote and nothing has read since; a register reloaded from the frame before the class id is loaded does not count, and unboxed doubles (`d0` to `d5`) are listed after those, then the slots, which hold what did not fit in registers
  - a list with no `args:` label is complete: since the last call that changes registers, no path wrote the next argument register, and no slot below the last one found is missing
  - otherwise it is labelled `args: lower bound`, or `args: unknown` when empty; the usual reason is a parameter of the function passed on in the register it came in
- the arguments of any other call, in register order, the `d` registers after the `x` ones:
  - when the callee is known (a direct call, a tail call, or an indirect call through a pool object that names an address), they are the registers that callee takes, read from its own code: the ones it reads before writing them, and the ones it hands on untouched to another function that reads them
  - a Dart call fills `x1`, `x2`, `x3`, `x5`, `x6` and `x7` in that order, so the ones below the last that a Dart function reads are arguments too. A parameter its body ignores leaves no read; it is printed when every call sets that register just before
  - a runtime stub picks its own registers, and only those are printed: `throw_stub(t7)` passes `x0`
  - a call to a closure, or through a switchable call site, passes everything on the stack, so no register is printed
  - for a call to any other callee they are the argument registers up to the last one the caller has written, which can be too few or too many; a tail call to one prints none
  - the whole program is read for this, so `--function-scope` and `--max-functions` choose the functions to print and do not change what their calls pass
  - the arguments passed on the stack come after the registers, the last one from the lowest outgoing slot (`[x15]`). They are printed when, on every path since the last call, the slots from that one up were all stored
  - a store that only served the call is not printed. It stays, as `sp[-0x38] = ...;`, when the slot is read after the call, when a later store to the slot replaced it, or when it is in an earlier block
  - a call that is given the address of its slots, as a native call is, prints no stack arguments and keeps the stores
- the signature: a function declares the registers it is inferred to take, the same ones that a call to it passes:
  - `slotN` came in the register at position N of `x1`, `x2`, `x3`, `x5`, `x6` and `x7`, and `dslotN` in `dN`; a stub that takes another register declares it by name, as in `throw_stub(dynamic reg0)`
  - `stackN` came on the stack, N slots above the last argument. The body shows it by reading the slot from the frame, or from the stack pointer in a function without one; a slot the body does not read is declared when every direct call stores it
  - a function whose calls can pass different numbers of arguments finds them through the arguments descriptor in `x4`. Their places are followed through that arithmetic: the count less a constant is the argument at position N (`paramN`), the count less the position of a name is a named argument, declared in braces with the name from the object pool, and the number of slots gives `typeArguments`
  - such a function declares only what its body reads, and a parameter it finds in any other way stays an address in the body (`((sp - 0x10) + ...)`)
  - a register that the body ignores, or only hands on to a callee that is not known, is missing unless the body reads a later one or every direct call sets it

2. post processing passes:
- unwrapping synthetic single-iteration `while (true)` wrappers with no `continue` and no `break;` leaving the loop except a trailing top-level one, which is dropped with the loop
- hoisting `else` blocks after terminating `if` branches
- collapsing redundant guarded returns with identical fallthrough returns
- collapsing nested/trailing guarded-return stacks that always end in the same return value
- merging nested single-guard `if` blocks
- merging consecutive `continue` guards into combined conditions
- rewriting return/continue comparator pairs into bounded continue ranges
- rewriting multi-continue infinite loops into retry-flag loops
- arithmetic simplification
- normalizing negated comparisons (`!(a != b)` -> `(a == b)`)
- removing redundant outer parentheses in `if` conditions after expression rewrites
- naming and type hinting
- compacting empty or redundant control flow patterns

Important pass ordering:

1. emit base pseudocode: structured regions, or the flat listing when the structurer declines
2. compact empty or redundant patterns (structured bodies only; iterative, up to 16 passes)
3. clean expressions
4. apply naming and type hints

Why this ordering matters:

- compaction reads nesting, so it runs on structured bodies only; its tail pruning would delete every block after the first return of a flat listing
- naming should run near the end so it sees near-final text

Recent readability features include:

- semantic indirect targets:
  - `dispatchTarget`, `cachedTarget`, `indirectTargetN`
- semantic register aliases:
  - `returnAddress`, `framePointer`
- stack slot notation:
  - an address reads `(sp - 0x10)`; `sp[-0x10]` is the value stored in that slot
  - stack-derived base expressions collapse to indexed slots (`((sp - 0x30)).f0` to `sp[-0x30]`)
- arithmetic simplification:
  - `(null + 0x20)` to `0x20`
  - `((sp - 0x20) + 0x10)` to `(sp - 0x10)`
- empty branch folding:
  - `if (cond) { } else { body }` to `if (!(cond)) { body }`
- identical branch return folding:
  - `if (cond) { return x; } else { return x; }` to `return x;`
- redundant guarded return folding:
  - `if (cond) { return x; } return x;` to `return x;`
- nested/trailing same-return guard folding:
  - `if (g1) { return null; } if (g2) { return null; } return null;` to `return null;`
- terminating-branch else hoisting:
  - `if (cond) { return x; } else { body }` to `if (cond) { return x; } body`
- nested guard merge:
  - `if (a) { if (b) { body } }` to `if ((a) && (b)) { body }`, unless the outer `if` has an `else`
- continue-guard merge:
  - `if (c1) { continue; } if (c2) { continue; }` to `if ((c1) || (c2)) { continue; }`
- comparator range compaction:
  - `if (x > K) { return r; } if (x >= L) { continue; }` to bounded continue range plus upper-tail return
- retry-loop rewrite:
  - `while (true)` loops with many `continue` edges become `while (retryLoopN)` using a retry flag initialized to true
  - dead fall-through updates that appear after a guaranteed `return` are pruned as unreachable
- terminal tail pruning:
  - statements after `return`, `continue`, or `break` in the same block are removed until block close
- negated comparison normalization:
  - `!(a != b)` to `(a == b)`, `!(a == b)` to `(a != b)`, and `!(unsignedLess(a, b))` to `unsignedGreaterOrEqual(a, b)` and the like, and `!(!(a > b))` to `(a > b)`, only when the comparison is the whole negated expression
  - `!(a < b)` stays: for doubles it also holds when one of them is a NaN, and `a >= b` does not
- condition wrapper cleanup:
  - `if (((x == y))) {` to `if (x == y) {`
- early loop structuring:
  - detect loop headers from backward CFG edges
  - emit `while (true)` with `continue` for back-edge paths
- end of a path:
  - a block with no successor (it stops at a `brk`, or at a call that never returns) ends with `// no successor: control does not continue below`: neither the code after the enclosing `if` nor another loop iteration follows it
  - the call such a block ends with, alone or before its `brk`, is written without a result name (`fn_0x…(t3);`), since nothing receives one
- loop wrapper cleanup:
  - remove `while (true)` wrappers with no `continue` when the body already terminates at top level and no `break;` other than the trailing top-level one leaves the loop; that `break;` goes with the wrapper

Fallback for functions the structurer declines (irreducible control flow, or a shared region too large to repeat):

- the body opens with `// unstructured control flow: blocks in address order`
- every reachable block is listed once, in address order; a block not reached by falling through from the previous one is labelled `L<block id>:`
- branches render as `if (cond) goto L<n>;`, jumps and back edges as `goto L<n>;` - this is not Dart source
- a block with several predecessors (or reached only by a later back edge) starts from the reserved registers, the stack pointer, and each argument register no block that can reach it writes; a register some path writes is a local that each path assigns before its `goto` or before falling through, as in a structured body
- a block with no successor ends with `// no successor: control does not continue below` when another block is listed after it
- the call such a block ends with has no result name here either, also in the last block listed

Exception handlers (`catch` and `finally` code):

- no branch leads to a handler, so it is recognised by its shape: a block with no predecessor that sets the stack pointer from the frame pointer (`sub x15, x29, #N`) in its first three instructions
- one that comes after another function's frame push belongs to that function and is left out
- each opens with `// exception handler at 0x<address>: starts with exception and stackTrace`, the names of the two values the runtime passes it; the reserved registers and the frame pointer are known too, and any other register reads as regN until the handler writes it; blocks inside the handler code get locals like those of the flat listing
- after a structured body they follow `// exception handlers: blocks in address order`, in the format of the flat listing; code they share with the body is listed again there, as the handlers reach it and with no label for the body's jumps to it, and counted in `repeated_blocks`
- in a flat listing they are blocks like any other
- which code a handler guards is not shown

Key functions:

- `emit_pseudocode`
- `emit_flat`
- `emit_call`
- `compact_lines`
- `apply_name_and_type_hints`

## 6) Quality engine

`quality.json` is computed from generated pseudocode and disassembly coverage.

Current metrics include:

- `disassembly_ratio`
- `placeholder_ifs`
- `unresolved_cf`: branch targets that resolve to no address, and `br` jumps unless the register was loaded from a fixed field, which is a tail call. Switch tables count here.
- `indirect_call_ratio`
- `semantic_direct_calls`
- `semantic_indirect_calls`
- `dispatch_selector_calls` (always 0; the selector fallback was removed, field kept for schema)
- `target_va_symbol_calls`
- `block_helper_refs`
- `raw_arg_name_refs`
- `raw_register_name_refs`
- `placeholder_cond_markers`
- `omitted_path_markers`
- `loop_backedge_markers`

The run fails when it violates a limit set on the command line.

`report.json` also includes a `semantic_rewrite` aggregate section with direct/indirect/fallback/target-va-symbol counts and ratios.
`report.json` also includes a `semantic_intent` aggregate section with framework/stdlib/runtime/native counts, selector-tagged count, and constructor-call count.
`report.json` also includes `selector_fallback` diagnostics with total/unique unresolved selector fallback counts (always 0 since the selector fallback was removed), top selector names, and sample call lines.
`report.json` also includes `call_fallback` diagnostics for `dynamicCall(...)`, `dispatchTarget(...)` calls whose target the lifter never recorded (reported under the unchanged `dispatch_invoke` key), `dispatchTarget` non-dispatch fallback call forms (`<target>(...)`), and generic `indirectTargetN(...)` fallback forms.
`report.json` also includes `bootflow_discovery` diagnostics with deterministic categorized candidates (`main`, `runapp`, `deeplink`, `activity`, `bootstrap`) sourced from adapter metadata and selector evidence.
Activity/bootstrap candidate synthesis is context-aware (owner/library gating), and overlapping category hits with the same target/selector are deduplicated.
`report.json` also includes `android_manifest` diagnostics (APK inputs): parse mode (`binary_axml` or heuristic fallback), per-signal confidence (`high`/`medium`/`low`), launcher/deeplink flags, manifest activity candidates, deeplink entries, parse errors, and the number of manifest-derived synthetic bootflow hints injected into the model.

Metric formulas:

- `disassembly_ratio = disassembled_function_count / functions handed to the decoder`: every function in scope (every `--focus` match when a focus is set), or under `--max-functions` the functions tried while filling the cap, so one that fails to decode still counts against the ratio when the next-ranked function takes its slot
- `indirect_call_ratio = indirect_calls / total_calls`

Gate mapping to CLI options:

- `--max-placeholder-ifs` -> max allowed `placeholder_ifs`
- `--max-unresolved-cf` -> max allowed `unresolved_cf`
- `--max-indirect-call-ratio` -> max allowed `indirect_call_ratio`
- `--min-disassembly-ratio` -> min allowed `disassembly_ratio`

No gate is set by default. `mode` is `strict` when the run set at least one and `report-only` when it set none.

Interpretation guidance:

- `block_helper_refs`, `omitted_path_markers` and `loop_backedge_markers` count markers of the removed depth-first fallback; current output emits none, so a non-zero value is a regression
- high `raw_register_name_refs` means naming pass regressed

## Output layout

`decompile -o out_dir` writes a project-shaped tree, one file per library by default:

- `out_dir/lib/**/*.dart` for the root package
- `out_dir/packages/<package>/lib/**/*.dart` for dependency packages
- `out_dir/sdk/**/*.dart` for Dart SDK libraries
- `out_dir/build/**/*.dart` for Flutter build-path libraries
- `out_dir/unattributed/*.dart` for functions with no library, one file per function
- `out_dir/index.json` mapping every function to its file, library, class, entry address, and provenance, with `line_start` and `line_end` on composed declarations. `name_provenance` is about `model_name`; `function_provenance` is about the code range, so it says nothing about the name
- `flutterdec functions` and `flutterdec show` read `index.json` back; `show` checks the header comment above a composed declaration and refuses a file that no longer matches the index
- owner-qualified declarations such as `HomePage_build`; pass `--layout project` for one file per function
- `out_dir/pubspec.yaml` and `out_dir/README.md`
- `out_dir/artifacts/asm/**/*.s` (when `--emit-asm`)
- asm lines include raw opcode words when `--emit-asm-opcodes` is set
- `out_dir/ghidra_apply_symbols.py` (when `--emit-ghidra-script`)
- `out_dir/ida_apply_symbols.py` (when `--emit-ida-script`)
- `out_dir/artifacts/ir/**/*.json` (when `--emit-ir`)
- `out_dir/quality.json`
- `out_dir/report.json`
- `out_dir/dispatch_table.json` (when the adapter reports the snapshot's dispatch table; removed otherwise)

File naming convention:

- library source (default): `<library path>.dart`, one file per library; declarations are owner-qualified functions such as `<Class>_<function>`
- a function whose class is exactly `::` (the library top level) has no owner part in its declaration or file stem (`main`, not `___main`); the header comment and `index.json` keep `class: ::`, and name collisions are disambiguated as for any other function
- a function whose name the producer composed (`derived` provenance, such as the allocation stub `allocate_Foo`) has no owner part either, because it is not a member of the class; the header comment and `index.json` keep the class
- `--layout project` source: `<directory>/<Class>.<function>.dart`; constructors use `new`; an unnamed function uses `fn_0x<entry_va>.dart`
- a case-insensitive path collision appends `__<function_id>` to the stem, and a numeric suffix if that is also taken
- asm: `<per-function source path>.s` under `artifacts/asm/`, using the function's own projected path, not the composed library path
- ir: `<per-function source path>.json` under `artifacts/ir/`, named the same way

`report.json` includes:

- input metadata
- counts for libraries, classes, functions, pool entries
- `model.function_name_provenance` (exact/derived/heuristic/unnamed)
- `adapter_selection` trace (requested backend, resolved backend, adapter exec, manifest mapping, snapshot hash match, strict hash-match enforcement flag, and the `containment` report naming every execution control as applied or unavailable)
- `compatibility` summary (adapter schema support, manifest-entry presence, snapshot hash alignment, and warning list)
- embedded `quality` object
- `name_resolution` aggregate (final name-quality mix and merge replacement diagnostics)
- `pool_value_hints`, `pool_semantic_hints`, and `pool_target_symbols` counts; `pool_semantic_hints` includes the `Field` and `Immediate` entries that carry only an annotation, and is zero with `--no-pool-semantic-hints` even when value hints still print those annotations
- `shared_stub_naming`: stub and write-barrier-wrapper names derived from bytes; a name the model already gave is never replaced (`model_named` counts them); `write_barrier_wrappers_named` counts the wrappers; `analysis_only_scanned` counts the functions outside the selection, and the code direct calls reach that no record of the model covers, disassembled only for their names and the registers calls pass (never emitted or counted in `function_count`)
- `semantic_rewrite` aggregate
- `semantic_intent` aggregate
- `selector_fallback` aggregate
- `call_fallback` aggregate
- `ghidra_script` output metadata (`enabled`, path, symbol count, and pool-comment count)
- `ida_script` output metadata (`enabled`, path, symbol count, and pool-comment count)
- `engine_fingerprint_context` (best-effort `libflutter.so` fingerprint metadata and errors when unavailable)
- `bootflow_discovery` aggregate (source-tagged entries from adapter, manifest, and APK-startup evidence; startup-derived entries can be targetless when no Dart VA is available yet)
- `android_manifest` aggregate
- `android_startup` aggregate (APK bytecode startup evidence from `classes*.dex`, including embedding calls, JNI/bootstrap stages, parse errors, and recovered `DartEntrypoint` callsites when present)
- recovered `android_startup.dart_entrypoints` records can include literal `function_name`, `library_uri`, and `app_bundle_path` values when constructor/execute arguments are directly backed by `const-string`, simple register propagation, or simple app-helper return propagation
- `android_startup.bootstrap_chain` aggregate (best observed startup-chain completeness plus per-source ordered stages, owner kind, missing-step diagnostics, and correlated `paths` when APK bytecode exposes app-defined method edges between activity/engine/bootstrap code; each path also records whether it was anchored to a manifest launcher activity, deeplink activity, application class, FlutterActivity subclass, or only a heuristic/stage terminal)
- `function_scope.priority_package_hints` (effective package boosts used by capped prioritization)
- `prioritization.selected_package_counts_top` and `prioritization.selected_unknown_library_count` (selected top-N ownership mix)
- `prioritization.selected_scope_mix` and `prioritization.selected_app_like_ratio` (selected top-N scope quality)
- `prioritization.selected_preferred_app_count`, `selected_other_app_count`, and `selected_preferred_app_ratio` (selected app-package precision against preferred hints)
- `prioritization.selected_component_totals_top` (which score components dominated capped selection)
- capped prioritization now applies extra context scoring to startup-frontier functions so app-owned bootstrap-adjacent code outranks framework/bootstrap noise when both are visible
- `prioritization.selected_bootflow_coverage` (how much discovered main/runApp/deeplink/activity/bootstrap bootflow is represented in selected top-N)
- `prioritization.selected_bootflow_hits_top` (top selected functions that matched bootflow targets)

## How `info` differs from `decompile`

`info`:

- always runs loader
- installs the authorized adapter when the store lacks it
- runs it to populate counts
- does not create output directories

`decompile`:

- runs full pipeline
- always writes output artifacts
- enforces the quality gates the run set, at the end

## Mental model for extension

If you want to improve results, treat each stage independently:

1. loader correctness
2. adapter model fidelity
3. disassembler annotation quality
4. CFG quality
5. pseudocode readability
6. quality gates and thresholds

This split is intentional. It lets you improve one stage without destabilizing the whole system.

## Adding support for a new snapshot hash

1. add a compatibility record for the hash in `adapters/registry.json`: header identity, target,
   canonical feature tuple and fingerprint, profile path and digest, and one artifact variant per
   supported host with the artifact's size and SHA-256
2. ensure the producer speaks protocol major 1 and emits ProgramModel v5
3. run:

```bash
flutterdec decompile app.apk -o out
flutterdec adapter list
```

4. inspect:

- `out/quality.json`
- `out/index.json` and `out/lib/**/*.dart`

5. iterate on adapter and decompiler passes

## Debugging checklist

If output quality is poor:

1. confirm loader found correct symbols and instruction bases
2. verify adapter returned realistic function starts and sizes
3. compare disassembly output with expected control flow
4. inspect IR blocks and successors for bad splits
5. inspect pseudocode counters in quality report
6. add focused regression tests in decompiler or IR crate

## Debugging by symptom

Symptom: `info` reports `adapter installed: false`

- read `provider.core_fallback_detail` in `info --json`, which says why the automatic install failed
- run `flutterdec adapter install --dart-hash <hash>` after fixing it
- verify with `flutterdec adapter list`; the row must read `state=verified`
- `state=missing` or `state=corrupt` means the store holds an install it cannot back, and
  `adapter list` exits 4; reinstall
- `state=incompatible` means no artifact variant in the record serves this host

Symptom: `no packaged data directory holds adapters/registry.json`

- the binary is not in a prefix that carries `share/flutterdec`; set `FLUTTERDEC_DATA_DIR`

Symptom: quality gate fails with low disassembly ratio

- check adapter function boundaries
- inspect emitted asm for many fallback `word` instructions

Symptom: capped `--max-functions` output is dominated by runtime helper paths

- keep `--function-scope app-unknown` (default) or tighten with `--function-scope app`
- inspect `report.json` -> `prioritization.selected[*]` for ranking reasons (`components`) and package/library ownership (`library_uri`)
- if needed, set explicit `--app-package <name>`; otherwise decompile derives package hints from `AndroidManifest.xml` when available (including normalized suffix variants such as `_app`/`_flutter`)
- when package hints are present, non-preferred third-party packages are also downranked, so app package functions should dominate capped selections
- note: scorer downranks explicit `no isolate` markers and `dart:isolate*` library paths by default
- capped mode also seeds one function per discovered bootflow category (`main`, `runapp`, `deeplink`, `activity`, `bootstrap`) before normal diversity selection

Symptom: many functions come out as flat `goto` listings

- these are functions the structurer declined (irreducible control flow, or a shared region too large to repeat)
- inspect their CFG in IR output (`--emit-ir`)

Symptom: function names are too synthetic

- improve adapter metadata extraction first
- then run `map-symbols` on the stripped/unstripped `libapp.so` pair and either feed `symbol_target_summary.json` into `decompile --extra-symbol-map-target ...` or register it into the local cache with `--register-local-cache`

Symptom: control flow is valid but hard to read

- focus on compaction and naming passes in decompiler
- add regression tests with small synthetic CFGs before real APK testing

## Testing strategy

Current project testing style:

- focused unit tests in each crate
- many behavior tests in `flutterdec-decompiler`
- golden snapshot tests in `crates/flutterdec-decompiler/testdata/golden/` for readability-sensitive output
- optional real-binary golden checks via `scripts/real-golden.sh` (single profile) or `scripts/real-golden-matrix.sh` (multi profile) with baselines in `testdata/real-golden/`
- real-binary baselines now also compare `report_metrics.json`, which extracts startup, bootflow, entrypoint, and engine-symbol-ingestion metrics from `report.json`
- regular real-binary smoke validation for output quality

Recommended loop when changing internals:

1. add or update unit test for the exact behavior
2. run crate-local tests
3. run workspace tests
4. run real APK sample with relaxed thresholds
5. compare `quality.json`, `report_metrics.json`, and representative pseudocode files

When readability output changes intentionally, refresh golden snapshots:

```bash
FLUTTERDEC_UPDATE_GOLDEN=1 cargo test -p flutterdec-decompiler golden_
```

For end-to-end real-binary checks against a recorded baseline:

```bash
scripts/real-golden.sh check --input /path/to/sample.apk --baseline testdata/real-golden/profiles/sample --max-functions 120 --min-disassembly-ratio 0.0
```

For multi-profile checks driven by `profile.env` files:

```bash
scripts/real-golden-matrix.sh check
scripts/real-golden-matrix.sh check --strict
```

## Known limits

- ARM64 only
- no full Dart syntax reconstruction yet
- functions the structurer declines are emitted as a flat `goto` listing, not nested Dart
- exception handlers are listed with `goto`s after the body, without the `try` they belong to
- naming is heuristic when metadata is obfuscated

## Suggested reading order

If you still want to inspect code after this guide:

1. `crates/flutterdec-core/src/lib.rs` and `crates/flutterdec-core/src/pipeline/*.rs`
2. `crates/flutterdec-loader/src/lib.rs`
3. `crates/flutterdec-adapter/src/lib.rs`
4. `crates/flutterdec-disasm-arm64/src/lib.rs`
5. `crates/flutterdec-ir/src/lib.rs`
6. `crates/flutterdec-decompiler/src/lib.rs`

Recommended newcomer route:

1. read this file once top to bottom
2. run one `info` command and one `decompile` command
3. inspect one function across asm, ir, and pseudocode outputs
4. then open the code files in the reading order above

Decompiler source layout:

- `crates/flutterdec-decompiler/src/lib.rs`: top-level orchestration and artifact assembly
- `crates/flutterdec-decompiler/src/control_flow.rs`: CFG flow entrypoint
- `crates/flutterdec-decompiler/src/control_flow/expression_lift.rs`: instruction lifting and operand reconstruction
- `crates/flutterdec-decompiler/src/control_flow/graph.rs`: branch conditions, target resolution, and the flat block listing for functions the structurer declines
- `crates/flutterdec-decompiler/src/control_flow/emit.rs`: call emission
- `crates/flutterdec-decompiler/src/passes.rs`: readability pass entrypoint
- `crates/flutterdec-decompiler/src/passes/compaction.rs`: loop/guard compaction and structural simplification
- `crates/flutterdec-decompiler/src/passes/structural_helpers.rs`: structural helper entrypoint
- `crates/flutterdec-decompiler/src/passes/structural_helpers/block_and_conditions.rs`: block parsing and branch condition helpers
- `crates/flutterdec-decompiler/src/passes/structural_helpers/guard_and_flow.rs`: guarded-return, null-check, and top-level flow helpers
- `crates/flutterdec-decompiler/src/passes/structural_helpers/naming_support.rs`: identifier replacement/stats and alias-support helpers
- `crates/flutterdec-decompiler/src/passes/naming.rs`: variable naming, alias extraction, and type hints
- `crates/flutterdec-decompiler/src/passes/expr_cleanup.rs`: expression cleanup and comparison rewrites
- `crates/flutterdec-decompiler/src/helpers.rs`: helper utility entrypoint
- `crates/flutterdec-decompiler/src/helpers/registers.rs`: register canonicalization and zero-register helpers
- `crates/flutterdec-decompiler/src/helpers/expr.rs`: integer parsing and expression simplification helpers
- `crates/flutterdec-decompiler/src/helpers/instruction_parse.rs`: instruction and operand parsing helpers
- `crates/flutterdec-decompiler/src/helpers/naming.rs`: local and target naming helpers
- `crates/flutterdec-decompiler/src/helpers/state_and_flow.rs`: lift-state initialization, stack-offset collection, and cmp-to-branch condition helpers
- `crates/flutterdec-decompiler/src/tests.rs`: decompiler regression test entrypoint
- `crates/flutterdec-decompiler/src/tests/*.rs`: grouped decompiler regression suites and shared fixtures
