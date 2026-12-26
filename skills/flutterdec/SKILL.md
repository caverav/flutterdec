---
name: flutterdec
description: How to use the flutterdec CLI to recover Dart pseudocode from a Flutter Android app and to search the result. Read this first, before opening any other file, when asked to decompile, reverse engineer or analyze a Flutter APK or libapp.so, or when asked about pseudocode that flutterdec wrote (a directory with index.json and quality.json).
---

# flutterdec

If the output directory already exists, start at step 3.

## 1. Check the input

```bash
flutterdec info app.apk --json
```

This reports the Dart snapshot hash and installs the adapter for it if flutterdec ships one. If
`provider.core_fallback_reason` is not null, no adapter parsed the snapshot: flutterdec recovers machine code only,
most names are missing, and `provider.core_fallback_detail` says why.

## 2. Decompile

```bash
flutterdec decompile app.apk -o out
```

| Exit status | Meaning |
|---|---|
| 0 | Success |
| 1 | Failure. `error category:` on stderr names the cause |
| 2 | Invalid arguments |
| 3 | A quality gate set on the command line failed, but the output was written and can be read. Report which gate failed. No gate is set by default, so do not add limits unless the user asks for them |

The default scope leaves out Flutter and Dart internals. Add `--function-scope all` only if they matter.

## 3. Find and read functions

`out/index.json` can be tens of megabytes and a library file over a megabyte, so do not read them whole.

| To find | Use |
|---|---|
| A function by name, class, library or package | `flutterdec functions out --name <TEXT> --class <TEXT> --library <TEXT> --package <NAME>` |
| The source of one function | `flutterdec show out id:<N>` or `flutterdec show out 0x<ADDR>` |
| A string, URL, storage key or call site | `rg -n '<TEXT>' out/lib`, then read the `// function_id: N` header above the match |
| What a virtual call `x.selN(...)` runs | `out/dispatch_table.json`: the slot is N plus the class id of `x` (`classes` has the ids). Find the run `[first_slot, slot_count, code_id]` that contains the slot, then read `codes[code_id]`. Use only classes that `x` can have, because other slots belong to other selectors |
| Counts, sizes or other fields | `jq` over `.entries[]` in `out/index.json` |

- `--name`, `--class` and `--library` match literal text, ignoring case. `a\|b` is not an alternation: run one search
  per word.
- `functions` prints 20 rows by default, and its first line gives the total. Raise `--limit` or narrow the search.
- `functions` searches names, not source text. If a name search finds nothing, search for a string with `rg`.
- The app's own code is in `out/lib`, and its dependencies are in `out/packages`. If there is no `out/lib`, look for
  the app's package in `out/packages`.

## 4. Report what was recovered

- The output is pseudocode, and expressions such as `reg0`, `sp[...]`, `fn_0x...` and `sel...()`
  mark values or calls that were not resolved. Do not guess what they are.
- `name_provenance` in `index.json` says where a name came from. `exact` was read from the snapshot, `derived` was
  composed from other recovered data, and `heuristic` is a guess that needs other evidence.
- One entry address can belong to several functions, because the compiler merges identical code.
- Cite the function id, its address and its file, so that the user can check the claim.
