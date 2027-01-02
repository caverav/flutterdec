# Changelog

What changes for users in each stable release. Prereleases have their own notes in
[GitHub Releases](https://github.com/caverav/flutterdec/releases).

## 0.1.0 (unreleased)

First stable release. The [CLI reference](docs/cli-reference.md#stability-in-01x) says what does not change within
0.1.x.

- Decompiles the release build of a Flutter app for Android ARM64, from its APK or `libapp.so`, to Dart-like
  pseudocode with one file per library.
- Recovers function, class and library names, and strings, from apps built with the Dart versions in
  [Supported apps](README.md#supported-apps). From other versions it recovers only the code.
- Searches the result with `functions`, prints one function with `show` and compares two builds with `diff`.
- Runs on Linux x86_64 and macOS ARM64, from a prebuilt archive or with Nix.

### Upgrading from a prerelease

Each list adds to the ones above it: coming from alpha.4, read all three.

From alpha.6 or earlier:

- `adapter list --json` prints an object with `schema_version` and `adapters` instead of a bare array.
- `info --json` has each of these only inside `provider`: `resolved_backend`, `backend_fallback_reason`, `producer_id`,
  `producer_trust`, `containment` (was `adapter_containment`), `capabilities` (was `model_capabilities`) and `warnings`
  (was `compatibility_warnings`).
- `info --json` no longer has `dart_version`. `dart_aliases` is a list of the Dart and Flutter versions known for the
  snapshot, each with `ecosystem` (`dart` or `flutter`), `version` and `provenance`.
- An input that cannot be analyzed reports `input_malformed`, `input_no_libapp`, `input_unsupported_arch` or
  `input_no_snapshot` instead of `unclassified`.

From alpha.5 or earlier:

- `decompile` has no default quality limits, and without limits `quality.json` has `mode` `report-only`. To keep the
  old ones, pass
  `--max-placeholder-ifs 0 --max-unresolved-cf 0 --max-indirect-call-ratio 0.30 --min-disassembly-ratio 0.80`.
- `info`, `decompile` and `diff` install the packaged adapter a snapshot needs, so `adapter install` is optional.
- For Dart 3.12.1 apps, `auto` tries `r2flutter` and then `blutter`. If neither is installed it recovers only the code,
  and if one is installed but none succeeds the command fails. `--adapter-backend internal` recovers only the code,
  without running them.

From alpha.4 or earlier:

- The release archive has `bin` and `share` instead of a single binary. Install both under the same prefix.
- `decompile` writes one `.dart` file per library instead of `pseudocode/*.dartpseudo`, and `index.json` says where each
  function is. `asm/` and `ir/` are now in `artifacts/`.
- `decompile` prints a text summary instead of the JSON quality report. Pass `--json` to get the JSON.
- `decompile` exits 3 instead of 1 when it misses a quality limit, and still writes its output.
- `decompile --target` with an address that several functions share fails instead of taking all of them. Pass `id:<N>`.
- `--extra-symbol-elf` and `map-symbols` fail unless both binaries have the same GNU build ID.
  `--extra-symbol-map-target` fails if the map has a target that `libapp.so` does not call or branch to directly.
- `map-symbols --register-local-cache` writes to a symbol cache in your data directory. The old `symbols/` folder is not
  read, so register those maps again.
- `auto` runs the adapter registered for the exact snapshot hash instead of trying r2flutter and then Blutter.
  `--adapter-backend blutter` and `--adapter-backend r2-flutter` fail unless the registry record lists that backend.
- Adapters go into a store in your data directory. `adapters/manifest.json` and `adapters/installed/` are not used.
  `adapter list` exits 4 if an installed adapter is missing or corrupt.
- Custom adapters must speak adapter protocol v1 and return ProgramModel v5. They also need a record in
  `adapters/registry.json` with their digest, size and backends; see
  [`flutterdec adapter`](docs/cli-reference.md#flutterdec-adapter).
- `info --json` no longer has `adapter_kind`, `manifest_entry_present` and `adapter_snapshot_hash_match`. Use
  `registry_record_present` and `provider`.
- `diff --json` has `old_dart_aliases` and `new_dart_aliases`, lists like `dart_aliases`, instead of `old_dart_version`
  and `new_dart_version`.
