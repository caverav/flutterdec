<p align="center">
  <img src="docs/assets/flutterdec_logo.png" alt="flutterdec, a Flutter analyzer and decompiler" width="420">
</p>

# flutterdec

[![CI](https://github.com/caverav/flutterdec/actions/workflows/ci.yml/badge.svg)](https://github.com/caverav/flutterdec/actions/workflows/ci.yml)
[![Release](https://github.com/caverav/flutterdec/actions/workflows/release.yml/badge.svg)](https://github.com/caverav/flutterdec/actions/workflows/release.yml)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)

A static decompiler for Flutter Android apps. Give it a release APK and it writes Dart-like
pseudocode, laid out like the original project. It runs offline and never executes the app.

<p align="center">
  <img src="docs/assets/demo.gif" alt="flutterdec decompiles the LocalSend APK, lists the recovered files, finds the convertBmpToPng function and prints its pseudocode" width="900">
</p>

[Example](#example) ·
[Install](#install) ·
[Usage](#usage) ·
[Compare two releases](#compare-two-releases) ·
[Supported apps](#supported-apps) ·
[Limits](#limits) ·
[Documentation](#documentation)

## Example

[LocalSend](https://github.com/localsend/localsend) is open source, so its release APK can be
compared with the code it was built from. This is `convertBmpToPng` in
[`image_converter.dart`](https://github.com/localsend/localsend/blob/v1.17.0/app/lib/util/image_converter.dart):

```dart
Future<Uint8List> convertBmpToPng(Uint8List bmp) async {
  final pngImage = await (Command()
        ..decodeBmp(bmp)
        ..encodePng())
      .getBytesThread();

  if (pngImage == null) {
    throw Exception('Failed to convert BMP to PNG');
  }

  return pngImage;
}
```

And this is what `flutterdec show` prints for the same function, from the APK alone:

```dart
// id:191937 va:0xd44118
// name: convertBmpToPng (exact)
// class: :: (exact)
// library: package:localsend_app/util/image_converter.dart (exact)
// source: lib/util/image_converter.dart:6-31
dynamic convertBmpToPng(dynamic slot0) {
  dynamic resultTmp1;
  dynamic resultTmp2;
  dynamic tmp3;

  tmp3 = null;
  resultTmp2 = slot0;
  final t1 = fn_0x6c0488(pool[642]);
  final t2 = allocate_Command();
  resultTmp1 = t2;
  t2.f20 = true;
  final t3 = decodeBmp(t2, resultTmp2);
  final t4 = encodePng(resultTmp1);
  final t5 = getBytesThread(resultTmp1);
  resultTmp2 = t5;
  final t6 = fn_0x6c0248(t5);
  if (t6 == null) {
    final t7 = allocate__Exception_0150898();
    t7.f8 = "Failed to convert BMP to PNG" /* pool[21166] */;
    throw_stub(t7);
    // no successor: control does not continue below
  }
  else {
    return tailCall_0x674d00(t6);
  }
}
```

The function, class and library names come from the snapshot inside the APK. The names of local
variables are not in there, so you get `t1` and `resultTmp1`. `slot0` is the first argument, `t2.f20`
is a field known only by its offset, and `fn_0x6c0248`, a call whose target has no name, is where
the source has `await`.

In LocalSend 1.17.0, 171 of the 184 handwritten Dart files under `app/lib` come back at their original
path.

## Install

With [Nix](https://nixos.org/download), there is nothing to install:

```bash
nix run github:caverav/flutterdec -- decompile app.apk -o out
```

`nix profile install github:caverav/flutterdec` installs it permanently.

Without Nix, use a prebuilt binary. On Linux x86_64, set `PLATFORM=Linux-X64` instead of the macOS value:

```bash
VERSION=v0.1.0-alpha.7
PLATFORM=macOS-ARM64
curl -fLO "https://github.com/caverav/flutterdec/releases/download/$VERSION/flutterdec-$VERSION-$PLATFORM.tar.gz" &&
  mkdir "flutterdec-$VERSION" &&
  tar -xzf "flutterdec-$VERSION-$PLATFORM.tar.gz" -C "flutterdec-$VERSION" &&
  sudo cp -R "flutterdec-$VERSION/bin" "flutterdec-$VERSION/share" /usr/local/
```

Keep `bin` and `share` under the same prefix, because the binary finds its data relative to its own path. To
build from source, see the [user guide](docs/user-guide.md#other-ways-to-run-it).

## Usage

```bash
flutterdec info app.apk
flutterdec decompile app.apk -o out
flutterdec functions out --name login
flutterdec show out id:42
```

`info` says whether flutterdec can parse the app's Dart snapshot, `decompile` writes the pseudocode,
`functions` searches it and `show` prints one function.

The input can be an APK or the `libapp.so` inside it. If the app ships as split APKs, use the
`arm64-v8a` one.

| In `out/` | |
| --- | --- |
| `lib/` | The app's own code, one `.dart` file per library. Start here. |
| `packages/` | Its dependencies |
| `index.json` | Every function, with its file, lines and address |
| `report.json`, `quality.json` | What was recovered and how much of it is unresolved |

Some other things it can do:

| To | Run |
| --- | --- |
| Get the ARM64 assembly and the IR too | `flutterdec decompile app.apk -o out --emit-asm --emit-ir` |
| Decompile one function | `flutterdec decompile app.apk -o out --target id:42` |
| Include Flutter and Dart internals | `flutterdec decompile app.apk -o out --function-scope all` |
| Name functions in Ghidra or IDA | `flutterdec decompile app.apk -o out --emit-ghidra-script` (or `--emit-ida-script`) |

The [CLI reference](docs/cli-reference.md) has every command and flag.

### With a coding agent

Any agent that can run shell commands can use the CLI. The [flutterdec skill](skills/flutterdec/SKILL.md)
teaches it the workflow:

```bash
npx skills add caverav/flutterdec
```

## Compare two releases

`diff` counts the functions that were added and removed between two builds, and lists the first 200 of
each in `diff_report.json`:

```console
$ flutterdec diff --old LocalSend-1.16.1.apk --new LocalSend-1.17.0.apk -o changes
...
functions: old=29274 new=33581 common=28964 added=4617 removed=310
...
top added packages:
  + localsend_app (3415)
  + image (725)
  + flutter_localizations (140)
...
```

1.16.1 has no functions from the `image` package, and no `convertBmpToPng`, the function shown above. The
[changelog](https://github.com/localsend/localsend/blob/v1.17.0/app/assets/CHANGELOG.md) says why: "when
pasting an image, automatically convert it to PNG". Most of the 3415 functions added to `localsend_app`
are generated translations.

`diff` compares names, so it does not report a function whose body changed and whose name did not.

## Supported apps

flutterdec reads release builds for Android ARM64. What you get depends on the Dart version the app was
built with:

| Dart version | Result |
| --- | --- |
| 3.5.0, 3.11.1, 3.13.0 to 3.13.7, 3.14.0 to 3.14.5 | Names, classes and strings, with the parser flutterdec ships |
| 3.12.1 | Names, if you install [r2flutter](https://github.com/radareorg/r2flutter) or [Blutter](https://github.com/worawit/blutter) |
| Any other | Code only: functions have no names, classes or strings |

Run `flutterdec info app.apk` to check yours: `registry record present: true` means it is one of the
versions above. The [user guide](docs/user-guide.md#analysis-engine-profiles) compares the parsers.

Debug builds, iOS, x86 and 32-bit ARM are not supported.

## Limits

flutterdec is alpha software, and its output is pseudocode to read, not source to compile.

- Most values are `dynamic`, and some calls have no name (`fn_0x...`, `sel...()`).
- A signature lists the arguments passed in registers, as inferred from the code: one can be missing, and
  rarely there is one too many. The ones passed on the stack, such as those of a closure, are always missing.
- `async`, `await` and `try` are not written back. An `await` appears as a call to `await_stub` in apps built with
  Dart 3.13 or later and as a call with no name in older ones. Exception handlers are listed without the `try` they
  belong to.
- Some functions with complex control flow come out as a list of `goto`s.
- Commands and output can change between prereleases.

If a conclusion matters, check it against the assembly (`--emit-asm`).

## How it works

A Flutter release build compiles Dart to ARM64 machine code and stores it in `libapp.so` with a snapshot
of the program's objects: libraries, classes, functions and strings. flutterdec parses the snapshot to
recover those names, disassembles the code, rebuilds its control flow and writes it back as Dart-like
pseudocode. [How flutterdec works](docs/how-it-works.md) explains each stage.

## Documentation

- [User guide](docs/user-guide.md): installation, options, how to read the output, troubleshooting
- [CLI reference](docs/cli-reference.md): commands, flags, exit statuses, error categories
- [How flutterdec works](docs/how-it-works.md) and [architecture](docs/architecture.md)
- [Development guide](docs/development.md) and [research decisions](docs/research-decisions.md)

## Contributing

Read [CONTRIBUTING.md](CONTRIBUTING.md) first. You can
[report a bug](https://github.com/caverav/flutterdec/issues/new?template=bug_report.md),
[ask for a feature](https://github.com/caverav/flutterdec/issues/new?template=feature_request.md) or
[share a research finding](https://github.com/caverav/flutterdec/issues/new?template=research_finding.md).
For security problems, follow [SECURITY.md](SECURITY.md).

## Credits and license

Serwalker, the parser flutterdec ships, and the Dart snapshot layouts it uses are this project's own
research. flutterdec can also run [r2flutter](https://github.com/radareorg/r2flutter) and
[Blutter](https://github.com/worawit/blutter) as external tools, and bundles neither.

The layout table in `data/dart-profiles.json`, which Serwalker does not use, comes from r2flutter (MIT).

flutterdec is released under the [MIT License](LICENSE).
