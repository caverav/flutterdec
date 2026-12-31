# Serwalker adapter

Serwalker is flutterdec's native snapshot parser and the default backend. It is a
separate protocol-v1 executable; core does not link its crate.
`--adapter-backend auto` runs it for every snapshot a Serwalker record covers.
`--adapter-backend internal` is exclusively machine-code-only recovery;
`--adapter-backend serwalker` pins Serwalker and never silently falls back.

An exact registry record must authorize the snapshot hash, kind, architecture and
normalized feature tuple, plus the parser family, profile and executable digests.
Merely placing a recipe in `data/serwalker_profiles` does not authorize parsing.
Each record also lists the backends it serves, and Serwalker records list only
`serwalker`, so `--adapter-backend blutter` or `r2-flutter` is refused for them before
anything runs.

## Shipped records and packaging

`adapters/registry.json` carries a Serwalker record, `trust_tier: experimental`, for
each exact identity below. Each pins its checked-in profile by digest:

| snapshot hash | SDK alias | profile | evidence |
| --- | --- | --- | --- |
| `78da37fed6bf1489361a312568249f3f` | Dart 3.11.1 | `profile_78da37fe_compr_arm64.json` | the 3.11.1 snapshot hash; a Flutter release arm64 build |
| the same, built with `--split-debug-info` | Dart 3.11.1 | the same | [compared with the symbols files of two builds](#builds-with-split-debug-info) |
| `0451907c2eaa8467e848c0067bfe8ed4` | Dart 3.13.0 to 3.13.7 | `profile_0451907c_compr_arm64.json` | three release apps; the names of one compared with its source |
| `6b959e9909a17b8e29b0663a6d99e646` | Dart 3.14.0 to 3.14.5 | `profile_6b959e99_compr_arm64.json` | seven release apps; the names of one compared with its source |
| `80a49c7111088100a233b2ae788e1f48` | Dart 3.5.0 | `profile_80a49c71_compr_arm64.json` | the LocalSend 1.17.0 fixture and its real-snapshot tests |

Only the second has been compared against a reference from the same SDK, and that
comparison does not cover the object pool or the fields. All of them stay experimental.

The checked-in records do not pin the executable: those bytes only exist once a
package is built, and they differ per host and toolchain. Packaging fills that in.
`scripts/stage-release-prefix.sh` (release archives) and the Nix package run the
`bundle_registry` example, which copies the built executable to
`share/flutterdec/artifacts/flutterdec-serwalker` and writes its size and SHA-256 as
the host variant of every Serwalker record in the staged registry. The first run that
needs it publishes that bundled file into the store:

```sh
flutterdec decompile /path/to/libapp.so -o out  # auto installs and runs Serwalker
```

A plain `cargo build` checkout has no bundled executable, so `adapter list` reports
its Serwalker records `incompatible` (no artifact variant for this host). To run
the bundled path from source, stage a prefix and use the CLI inside it:

```sh
cargo build -p flutterdec-cli -p flutterdec-serwalker --release --bins \
  --example bundle_registry
scripts/stage-release-prefix.sh target/release/flutterdec /tmp/flutterdec-prefix
/tmp/flutterdec-prefix/bin/flutterdec decompile /path/to/libapp.so -o out
```

Rebuilding the adapter changes its digest, so stage again after a rebuild.

Each release archive and each Nix rebuild ships a Serwalker build with a new digest. After an
upgrade, `adapter list` reports the installed build as `corrupt` (exit 4) until the next `info`,
`decompile` or `diff` of that snapshot replaces it.

## Local experimental setup

For a snapshot no shipped record covers, prepare a new isolated data directory for
an explicitly chosen real snapshot, profile and local adapter build. This does not
overwrite the production registry or claim SDK-reference validation; the generated
record is experimental.

```sh
cargo run -p flutterdec-serwalker --example prepare_adapter -- \
  --libapp /path/to/libapp.so \
  --profile /path/to/chosen-serwalker-profile.json \
  --artifact target/release/flutterdec-serwalker \
  --output /tmp/my-serwalker-data

export FLUTTERDEC_DATA_DIR=/tmp/my-serwalker-data
export FLUTTERDEC_ADAPTER_STORE=/tmp/my-serwalker-store
target/release/flutterdec adapter install --dart-hash FULL_HASH_PRINTED_ABOVE \
  --from target/release/flutterdec-serwalker
target/release/flutterdec info /path/to/libapp.so --adapter-backend serwalker --json
```

The Nix package installs the same preparation program as
`flutterdec-prepare-adapter`; its arguments are unchanged from the example command
above. Do not promote an experimental record without real-fixture and SDK-matched
reference comparisons. Multiple exact records can share an executable and profile.

## VM snapshot and base objects

Through Dart 3.12, a `libapp.so` holds two data snapshots, the VM snapshot (`vm_data`) and the isolate
snapshot (`isolate_data`). Every reference ID in the isolate snapshot up to its
`num_base_objects` points at the VM snapshot, which is numbered the same way. Names
shared by many records live there: on the LocalSend fixture the name of 1,447
top-level classes and the name of 3,081 anonymous closures are VM snapshot strings.

Serwalker parses `vm_data` with the same profile as a VM snapshot. Its String
cluster has no canonical-set layout (the Dart serializer drops it for a VM
snapshot, and for no other cluster), it has no class table, and its roots are only
references: the symbol table and the VM stub `Code` objects, and on newer Dart
versions one reference per predefined symbol before them. The roots are not used.
They are checked only for what holds in every version: each one is a reference in
the object range, there is at least one, and they end exactly at the clustered size.
The isolate snapshot then resolves every base reference above the VM snapshot's own
`num_base_objects` through it, in the same lookups it uses for its own objects. The
first references (null and the other objects the Dart runtime creates itself, 95 on
the fixture) are in no snapshot and stay unresolved. VM `Code` objects stay
unresolved too: the VM instructions are not read, so they have no address.

The VM snapshot is required in those versions. The run fails, with an error that names the check and
what was expected and found, when any of these is not true: the region is present,
it parses, its allocation count matches its header, its roots lie in the object
range and end exactly at the clustered size, its version hash and features equal
the isolate snapshot's, and the isolate snapshot's `num_base_objects` equals the
VM snapshot's `num_objects`. There is no model without it: with the base
references unresolved, thousands of classes and functions on the fixture would
have no name.

### The single image of Dart 3.13 and later

Since Dart 3.13 there is one data snapshot for both, so the host sends no VM regions
and Serwalker reads the isolate region as that image. Only seven base objects are left
outside it (null, the two booleans and four sentinels), and they stay unresolved. The
image also holds what was in the VM snapshot:

- Its roots start with the VM's own: the symbols, the stubs and the predefined
  classes. The profile's `unified_roots` recipe says how many there are and names the
  stubs in order. The Code cluster says by itself which objects are the LazyCompile and
  UnknownDartCode stubs, and the run fails if the recipe puts either one elsewhere:
  with a list out of step every stub would get the name of another one.
- The serializer writes a few shared objects first, so a class can have two clusters
  with the same flags. Objects are found in either one.

## Code bodies without a Function

The root unit's Code cluster holds bodies that no `Function` object owns, and calls
into them would print as bare addresses. Serwalker reports two kinds, because only
these have a name in the snapshot. Each one is a `Code` record plus one `Function`
record that points at it:

- ObjectStore stubs. A Code object that a field of the isolate ObjectStore
  references (74 on the fixture) gets the name of that field, as the profile
  spells it, with `derived` provenance and no owner. The fields are chosen by what
  they reference, not by their name. If two fields reference the same Code, the
  record has no name, and `serwalker.function.<id>` lists the fields. Since Dart 3.13
  most stubs are in the VM roots of the image instead, and the same rules apply to them.
- Allocation stubs. A Code object whose owner is a `Class` is that class's
  allocation stub (6,374 on the fixture). It is named `allocate_<class name>` with
  `derived` provenance, and the class is its owner. A class that the model does not
  have gives a record with no name and no owner.

A Code object that an ObjectStore field references and a `Class` owns has two
sources that disagree on what it is. The record has no name, and
`serwalker.function.<id>` lists the fields and the owner.

The `Function` record's id is the Code object's reference ID, which cannot be a Function
object's. Code that a Function record already reports is not reported twice, and
deferred Code has no instructions in this unit.

Builds with `--split-debug-info` have a third kind, described in the next section.

The other Code objects have no name in the snapshot and are not reported: 964 owned
by a `Type`, 5 owned by an object of class 50 (`record_type` in the profile), and
13 with a null owner that no ObjectStore field references.

A `String` object pool entry holds the text of the string, without quotes or
escapes. A string with an unpaired surrogate has no UTF-8 form, so its entry is
`undecoded` and its UTF-16 code units are in the extension
`serwalker.pool.<index>`, as `string_code_units`.

A `Field` object pool entry shows the field's name: `<class>.<field>`, or only the
field name for a top-level field (its class is named `::`) and when the owner does
not resolve to a named class. A field whose own name does not resolve is
`undecoded`.

## Builds with split debug info

`flutter build --split-debug-info` moves the debug symbols to a file outside the app.
The compiler then also drops the `Function` object of most functions, and the `Code`
object of most of those. Their machine code stays in `libapp.so`, and the instruction
table still has its address. Serwalker reports each one as a `Code` and a `Function`
record without a name or an owner:

- A body without a `Code` object is in the first part of the instruction table. Its size
  is the distance to the next entry. The `Function` record's id is the number of objects
  in the snapshot plus the code id, because the body has no reference ID.
- A body that kept its `Code`, for example because it has a `catch`, has the class id of
  `Function` as the owner. The record's id is the `Code` object's reference ID.

Serwalker does not read the symbols file. The registry has a separate record for these
builds, because their snapshot has the feature `dwarf_stack_traces_mode`. Only the
Dart 3.11.1 profile has that record. Dart 3.13 calls the feature `dwarf_stack_traces`,
and an app built that way gets code only.

The symbols file comes from the same compiler run, so it is a reference for the result.
Two apps built with Flutter 3.41.4 were compared with theirs, one of them also built
with `--obfuscate`:

| | not obfuscated | obfuscated |
| --- | --- | --- |
| functions in the symbols file | 11,631 | 11,492 |
| bodies Serwalker reports | 11,201 | 11,062 |
| of these, at an address that is not in the symbols file | 0 | 0 |
| type tests, not reported | 421 | 421 |
| runtime stubs without a name in the snapshot, not reported | 9 | 9 |

In the first app each size is equal to the symbol's, except the last body's, which also
counts 8 bytes of padding. The same app built without `--split-debug-info` has the same
23,553 filled dispatch table slots, and the function that each slot leads to has the
name of the symbol at the address that the split build gives.

## Dispatch table

The roots of the isolate snapshot end with the table that virtual calls go through.
Serwalker reports it in the extension `serwalker.dispatch_table`, as its `length` and its `runs`,
`[first slot, slot count, code id]` for each group of consecutive slots with the same
`Code`. Empty slots are in no run. Core joins the runs with the functions and classes
of the model and writes `dispatch_table.json`; see
[Finding The Target Of A Virtual Call](user-guide.md#finding-the-target-of-a-virtual-call).

On the LocalSend fixture the table has 118,395 slots, 89,474 of them filled, with 25,930
different targets. Each target is a function that the model names.

## Real snapshot regression tests

Six tests (one in `protocol_adapter` and the five `v5_real_snapshot_*` library
tests) parse a real FullAOT snapshot and stay `#[ignore]` in a normal
`cargo test` run because the fixture is an external app binary. Fetch the pinned
LocalSend 1.17.0 arm64 fixture and run them with:

```sh
libapp="$(./scripts/fetch-real-snapshot.sh)"
export SERWALKER_TEST_LIBAPP="$libapp"
export SERWALKER_TEST_PROFILE="$PWD/data/serwalker_profiles/profile_80a49c71_compr_arm64.json"

cargo test -p flutterdec-serwalker --test protocol_adapter -- --ignored
cargo test -p flutterdec-serwalker --lib v5_real_snapshot -- --ignored
```

The `Real Snapshot` CI job runs the same fixture on Linux. The download script
verifies both the APK and the extracted `libapp.so` digest, so a changed release
cannot silently stand in for the profile's snapshot.

## Invocation

The generic host stages the exact profile bytes it verified at `in/profile.json`
alongside the read-only snapshot handles. The profile is pinned by
`request.compatibility.profile_sha256`; the adapter does not choose another file
by hash prefix or environment variable. Legacy layout metadata remains available
for existing profiles; parser-specific JSON is validated by its parser, not decoded
as a legacy core layout.

The executable accepts `--request` and `--result`, plus the host's optional
`--input-path` and `--libapp-path` arguments. It verifies input sizes/digests and the
isolate header identity, checks the profile digest, and emits ProgramModel v5 with
the host's producer and compatibility binding. A successful result names
`resolved_backend: "serwalker"`; errors produce no heuristic model.

An explicit Serwalker request with an unsupported identity is rejected before
registry/profile lookup. `auto` may instead use honest machine-code recovery.
Once an authorized parser starts, parsing errors remain errors under both modes.
