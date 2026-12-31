#!/usr/bin/env bash
set -euo pipefail

# One pinned app for each Serwalker profile. A new profile needs a new line here.
# localsend-1.17.0 is not listed: scripts/fetch-real-snapshot.sh pins it.
readonly APPS="\
localsend-1.19.1 9e392521bab55d38a893b506da66700a5712b874fea63182932ed0b8aa8ccf2d https://github.com/localsend/localsend/releases/download/v1.19.1/LocalSend-1.19.1-android-arm64v8.apk
immich-3.4.2 bf8e9dd7248ffbdd3e063a9825720dccac6b2ed2a0fe34aeae2d019ba37d7667 https://github.com/immich-app/immich/releases/download/v3.4.2/app-arm64-v8a-release.apk
obtainium-1.7.5 dd80da62348d5ad57a8d53ef4247f90d4f58c396a4ab797218ca3eb6d3b96918 https://github.com/ImranR98/Obtainium/releases/download/v1.7.5/app-arm64-v8a-release.apk"

usage() {
  cat <<'USAGE'
Usage:
  nix develop -c scripts/real-names.sh check
  nix develop -c scripts/real-names.sh record

Decompiles one pinned app for each Serwalker profile with the default backend
and compares the names it recovers with testdata/names/<app>.json. `record`
rewrites those files instead.

names_sha256 covers the address, library, class and name of every function
written. To see which ones changed, run this on both commits and compare
target/real-names/<app>/names.tsv.
USAGE
}

mode="${1:-}"
case "$mode" in
  check | record) ;;
  -h | --help)
    usage
    exit 0
    ;;
  *)
    usage >&2
    exit 1
    ;;
esac

cd "$(dirname "${BASH_SOURCE[0]}")/.."
work="$PWD/target/real-names"
mkdir -p "$work"

cargo build -p flutterdec-cli -p flutterdec-serwalker --release --locked --bins --example bundle_registry
rm -rf "$work/prefix" "$work/store" "$work/symbols"
scripts/stage-release-prefix.sh target/release/flutterdec "$work/prefix"
export FLUTTERDEC_ADAPTER_STORE="$work/store" FLUTTERDEC_SYMBOL_CACHE="$work/symbols"

failed=0
compare() {
  local app="$1" apk="$2"
  local out="$work/$app/out" baseline="testdata/names/$app.json"

  rm -rf "$out"
  mkdir -p "$work/$app"
  "$work/prefix/bin/flutterdec" decompile "$apk" -o "$out" >/dev/null
  jq -r '.entries[] | [.entry_va, .library, .class, .model_name] | @tsv' "$out/index.json" |
    LC_ALL=C sort >"$work/$app/names.tsv"
  jq --arg digest "$(sha256sum <"$work/$app/names.tsv" | cut -d' ' -f1)" '{
    profile: .dart_profile.profile_id,
    functions: .counts.functions_total,
    function_names: .model.function_name_provenance,
    classes: .counts.classes,
    libraries: .counts.libraries,
    pool_values: .pool_value_hints,
    functions_written: .counts.functions,
    names_sha256: $digest
  }' "$out/report.json" >"$work/$app/names.json"

  if [[ "$mode" == record ]]; then
    cp "$work/$app/names.json" "$baseline"
  elif diff -u "$baseline" "$work/$app/names.json"; then
    echo "[real-names] $app: ok"
  else
    failed=1
  fi
}

libapp="$(scripts/fetch-real-snapshot.sh)"
compare localsend-1.17.0 "$(dirname "$libapp")/LocalSend-1.17.0-android-arm64v8.apk"
while read -r app sha256 url; do
  apk="$work/$app/app.apk"
  mkdir -p "$work/$app"
  if ! echo "$sha256  $apk" | sha256sum --check --status 2>/dev/null; then
    curl -fsSL --retry 3 --retry-delay 2 -o "$apk" "$url"
    echo "$sha256  $apk" | sha256sum --check --quiet
  fi
  compare "$app" "$apk"
done <<<"$APPS"
exit "$failed"
