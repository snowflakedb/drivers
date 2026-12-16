#!/usr/bin/env bash
# Builds sf_core in release mode and copies what tools/coregen needs into
# <cores-dir>/<os>-<arch>/:
#
#   libsf_core.so, libsf_core.dylib or sf_core.dll   the shared library
#   libsf_core.a                                      with --static
#   native-static-libs.txt                            with --static: the link
#                                                     flags rustc printed
#
# Usage: build-core.sh [--target <rust-target>] [--static] <cores-dir>
#
#   --target  Rust target triple (default: the host)
#   --static  also build the static library (not supported for Windows targets)
#
# MACOSX_DEPLOYMENT_TARGET defaults to 11.0 for macOS targets.
set -euo pipefail

usage() {
  echo "usage: $0 [--target <rust-target>] [--static] <cores-dir>" >&2
  exit 2
}

target=""
static=false
while [[ $# -gt 0 ]]; do
  case $1 in
    --target)
      [[ $# -ge 2 ]] || usage
      target=$2
      shift 2
      ;;
    --static)
      static=true
      shift
      ;;
    -*) usage ;;
    *) break ;;
  esac
done
[[ $# -eq 1 ]] || usage

mkdir -p "$1"
cores_dir=$(cd "$1" && pwd)
cd "$(dirname "$0")/../../.."

target=${target:-$(rustc -vV | sed -n 's/^host: //p')}
case $target in
  x86_64-*) arch=amd64 ;;
  aarch64-*) arch=arm64 ;;
  *)
    echo "unsupported target $target" >&2
    exit 1
    ;;
esac
case $target in
  *-apple-darwin)
    os=darwin
    shared=libsf_core.dylib
    export MACOSX_DEPLOYMENT_TARGET=${MACOSX_DEPLOYMENT_TARGET:-11.0}
    ;;
  *-linux-*)
    os=linux
    shared=libsf_core.so
    ;;
  *-windows-*)
    os=windows
    shared=sf_core.dll
    ;;
  *)
    echo "unsupported target $target" >&2
    exit 1
    ;;
esac
if [[ $static == true && $os == windows ]]; then
  echo "--static is not supported for $target: a static Windows core needs a MinGW build of sf_core" >&2
  exit 1
fi

# cargo metadata escapes the backslashes of a Windows path.
target_dir=$(cargo metadata --format-version 1 --no-deps | sed -n 's/.*"target_directory":"\([^"]*\)".*/\1/p')
target_dir=${target_dir//\\\\//}
release="$target_dir/$target/release"
out="$cores_dir/$os-$arch"
rm -rf "$out"
mkdir -p "$out"

echo "=== Building sf_core for $target"
cargo build --locked -p sf_core --release --target "$target"
cp "$release/$shared" "$out/"

if [[ $static == true ]]; then
  echo "=== Building the static sf_core for $target"
  # rustc prints native-static-libs only when it compiles sf_core, so an
  # up-to-date staticlib from an earlier build must not be reused. Colored
  # output would put ANSI escapes into the link flags.
  touch sf_core/src/lib.rs
  cargo rustc --color never --locked -p sf_core --release --target "$target" --lib --crate-type staticlib \
    -- --print native-static-libs 2>"$out/rustc-static.log" || {
    cat "$out/rustc-static.log" >&2
    exit 1
  }
  flags=$(sed -n 's/.*native-static-libs: //p' "$out/rustc-static.log" | tail -n 1)
  if [[ -z $flags ]]; then
    cat "$out/rustc-static.log" >&2
    echo "rustc did not print native-static-libs" >&2
    exit 1
  fi
  rm "$out/rustc-static.log"
  # Since Go 1.26, cgo refuses to link an archive with embedded LLVM bitcode,
  # which Rust's precompiled compiler_builtins objects carry.
  host=$(rustc -vV | sed -n 's/^host: //p')
  objcopy="$(rustc --print sysroot)/lib/rustlib/$host/bin/llvm-objcopy"
  if [[ ! -x $objcopy ]]; then
    rustup component add llvm-tools
  fi
  if [[ $os == darwin ]]; then
    sections=(--remove-section=__LLVM,__bitcode --remove-section=__LLVM,__cmdline)
  else
    sections=(--remove-section=.llvmbc --remove-section=.llvmcmd)
  fi
  "$objcopy" "${sections[@]}" "$release/libsf_core.a" "$out/libsf_core.a"
  printf '%s\n' "$flags" >"$out/native-static-libs.txt"
  echo "native-static-libs: $flags"
fi
ls -l "$out"
