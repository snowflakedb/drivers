#!/usr/bin/env bash
# Regenerates testdata/golden, the core modules coregen writes for a release
# built from placeholder libraries. TestGolden in golden_test.go does the work
# through the same code path as the coregen command.
#
# Usage: update-golden.sh           rewrite testdata/golden
#        update-golden.sh --check   only compare, as CI does
set -euo pipefail

cd "$(dirname "$0")"

case "${1:-}" in
  "")
    go test -count=1 -run '^TestGolden$' . -update
    git status --short -- testdata/golden
    ;;
  --check)
    go test -count=1 -run '^TestGolden$' .
    ;;
  *)
    echo "usage: $0 [--check]" >&2
    exit 2
    ;;
esac
