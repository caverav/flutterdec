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
| `80a49c7111088100a233b2ae788e1f48` | Dart 3.5.0 | `profile_80a49c71_compr_arm64.json` | the LocalSend 1.17.0 fixture and its real-snapshot tests |

Neither has been compared against an SDK-matched reference yet, which is why both
stay experimental.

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

A `libapp.so` holds two data snapshots, the VM snapshot (`vm_data`) and the isolate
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

The VM snapshot is required. The run fails, with an error that names the check and
what was expected and found, when any of these is not true: the region is present,
it parses, its allocation count matches its header, its roots lie in the object
range and end exactly at the clustered size, its version hash and features equal
the isolate snapshot's, and the isolate snapshot's `num_base_objects` equals the
VM snapshot's `num_objects`. There is no model without it: with the base
references unresolved, thousands of classes and functions on the fixture would
have no name.

## Code bodies without a Function

The root unit's Code cluster holds bodies that no `Function` object owns, and calls
into them would print as bare addresses. Serwalker reports two kinds, because only
these have a name in the snapshot. Each one is a `Code` record plus one `Function`
record that points at it:

- ObjectStore stubs. A Code object that a field of the isolate ObjectStore
  references (74 on the fixture) gets the name of that field, as the profile
  spells it, with `derived` provenance and no owner. The fields are chosen by what
  they reference, not by their name. If two fields reference the same Code, the
  record has no name, and `serwalker.function.<id>` lists the fields.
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
