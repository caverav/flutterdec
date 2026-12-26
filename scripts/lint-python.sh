#!/usr/bin/env bash
set -euo pipefail

script_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
repo_root="$(cd "${script_dir}/.." && pwd)"
cd "$repo_root"

mapfile -d '' -t files < <(find . -path ./.git -prune -o -type f -name "*.py" -print0 | sort -z)
if [[ ${#files[@]} -eq 0 ]]; then
  echo "[lint-python] no Python files found"
  exit 0
fi

cache_dir="$(mktemp -d)"
trap 'rm -rf "$cache_dir"' EXIT

echo "[lint-python] compiling ${#files[@]} Python file(s)"
PYTHONPYCACHEPREFIX="$cache_dir" python3 -m py_compile "${files[@]}"

echo "[lint-python] ok"
