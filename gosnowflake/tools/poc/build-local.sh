#!/usr/bin/env bash
# Builds sf_core for this machine, generates its core modules into a fresh
# proxy directory, and runs run.sh against them. Only the current platform is
# built; CI covers the others.
#
# Usage: build-local.sh [--no-static]
#
#   --no-static  skip the static core (always skipped on Windows)
#
# Environment:
#   OUT         output directory (default <repo>/target/gosnowflake-poc)
#   SCENARIOS   passed to run.sh
#
# Needs the Rust toolchain from rust-toolchain.toml and Go 1.26 first on PATH.
set -euo pipefail

static=true
case "${1:-}" in
  "") ;;
  --no-static) static=false ;;
  *)
    echo "usage: $0 [--no-static]" >&2
    exit 2
    ;;
esac

POC=$(cd "$(dirname "$0")" && pwd)
OUT=${OUT:-$(cd "$POC/../../.." && pwd)/target/gosnowflake-poc}
if [[ $(go env GOOS) == windows ]]; then
  static=false
fi

rm -rf "$OUT/cores"
if [[ $static == true ]]; then
  "$POC/build-core.sh" --static "$OUT/cores"
else
  "$POC/build-core.sh" "$OUT/cores"
fi
"$POC/generate-modules.sh" "$OUT/cores" "$OUT"
# The go command caches an index of each module cache directory and assumes a
# module version never changes, so a regenerated release in a reused module
# cache path would build from the old file list. Each run gets a new work dir.
rm -rf "$OUT/work" "$OUT"/work.*
WORK_DIR=$(mktemp -d "$OUT/work.XXXXXX") "$POC/run.sh" "$OUT/proxy" "$OUT/devel"
