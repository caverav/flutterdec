#!/usr/bin/env bash
# `cargo fmt` does not follow `include!`, so pass every file to rustfmt.
# Usage: scripts/fmt.sh [--check]
set -euo pipefail

cd "$(dirname "${BASH_SOURCE[0]}")/.."
find crates -type f -name "*.rs" -print0 | xargs -0 rustfmt --edition 2021 "$@"
