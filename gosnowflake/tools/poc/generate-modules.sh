#!/usr/bin/env bash
# Generates gosnowflake core modules from the libraries build-core.sh wrote to
# <cores-dir>: versions v0.1.0-poc and v0.2.0-poc into <out-dir>/proxy, a
# GOPROXY directory, and devel modules into <out-dir>/devel for go.work.
#
# Usage: generate-modules.sh <cores-dir> <out-dir>
set -euo pipefail

if [[ $# -ne 2 ]]; then
  echo "usage: $0 <cores-dir> <out-dir>" >&2
  exit 2
fi

ROOT=$(cd "$(dirname "$0")/../../.." && pwd)
cores_dir=$(cd "$1" && pwd)
mkdir -p "$2"
out=$(cd "$2" && pwd)

args=(-driver-src "$ROOT/gosnowflake" -license "$ROOT/LICENSE")
for dir in "$cores_dir"/*/; do
  dir=${dir%/}
  name=$(basename "$dir")
  shared=""
  for lib in libsf_core.so libsf_core.dylib sf_core.dll; do
    if [[ -f $dir/$lib ]]; then
      shared=$dir/$lib
    fi
  done
  if [[ -z $shared ]]; then
    echo "$dir has no shared library" >&2
    exit 1
  fi
  args+=(-dynamic "$name=$shared")
  if [[ -f $dir/libsf_core.a ]]; then
    args+=(-static "$name=$dir/libsf_core.a" -static-ldflags "$name=$(cat "$dir/native-static-libs.txt")")
  fi
done

rm -rf "$out/proxy" "$out/devel"
for version in v0.1.0-poc v0.2.0-poc; do
  go -C "$ROOT/gosnowflake/tools/coregen" run . -version "$version" -out "$out/proxy" "${args[@]}"
done
go -C "$ROOT/gosnowflake/tools/coregen" run . -version devel -dirs "$out/devel" "${args[@]}"
