#!/usr/bin/env bash
# Runs the gosnowflake core distribution scenarios against a GOPROXY directory
# written by tools/coregen.
#
# Usage: run.sh <proxy-dir> [<devel-dirs>]
#        run.sh --check-binary <binary> <os>-<arch>
#
#   <proxy-dir>   coregen -out for v0.1.0-poc and v0.2.0-poc
#   <devel-dirs>  coregen -version devel -dirs, used by the go.work scenario
#
# Each scenario copies an application from testdata/apps, whose go.mod requires
# the driver and a core module the way a customer's would, then runs
# `go mod tidy`, builds, and runs it with an empty module cache.
#
# --check-binary runs a binary that scenario 3 built on another machine and
# checks that it loads the dynamic core for <os>-<arch>.
#
# The scenarios set SNOWFLAKE_CORE_DIR to <work-dir>/core-dir, so they stay out
# of the user's cache and can check what the loader leaves behind.
# --check-binary leaves it unset and uses the default directories.
#
# Environment:
#   SCENARIOS   scenario numbers to run (default "1 2 3 4 5 6 7 8")
#   PLATFORMS   cross-build targets for scenario 3 (default: the six dynamic platforms)
#   WORK_DIR    scratch directory (default: a new temporary directory)
set -euo pipefail

FAILED=0
TIMEFORMAT='load and run: %3R s real, %3U s user'

log() { printf '\n=== %s\n' "$*"; }

fail() {
  echo "FAIL: $*" >&2
  FAILED=1
}

expect_contains() {
  local what=$1 got=$2 want=$3
  if [[ "$got" == *"$want"* ]]; then
    echo "ok: $what contains \"$want\""
  else
    fail "$what does not contain \"$want\": $got"
  fi
}

# abspath <dir>: absolute path in the form the go command accepts. Git Bash on
# Windows reports /d/a/... from pwd; Go needs D:/a/....
abspath() {
  (
    cd "$1"
    if [[ ${OSTYPE:-} == msys* || ${OSTYPE:-} == cygwin* ]]; then
      pwd -W
    else
      pwd
    fi
  )
}

# exe_name <base> <goos>: the executable name go build writes for goos.
exe_name() {
  if [[ $2 == windows ]]; then
    echo "$1.exe"
  else
    echo "$1"
  fi
}

# missing_exports <os>-<arch>: whether the core for the platform lacks
# sf_core_get_version and sf_core_free_string. The Windows sf_core.dll does:
# sf_core compiles them only on unix. The loader places, verifies and loads the
# DLL before it looks them up, so the app fails with exactly that lookup error.
missing_exports() { [[ $1 == windows-* ]]; }

# expect_dynamic <os>-<arch> <command...>: runs an app linked with the dynamic
# core for the platform and checks its output, which it leaves in APP_OUT.
expect_dynamic() {
  local platform=$1
  shift
  if missing_exports "$platform"; then
    if APP_OUT=$("$@" 2>&1); then
      fail "the $platform core loaded, so it exports sf_core_get_version now; drop missing_exports: $APP_OUT"
    else
      echo "$APP_OUT"
      expect_contains "error" "$APP_OUT" "load cache directory "
      expect_contains "error" "$APP_OUT" "sf_core_get_version: The specified procedure could not be found."
    fi
    return
  fi
  APP_OUT=$("$@")
  echo "$APP_OUT"
  expect_contains "output" "$APP_OUT" "($platform, dynamic)"
}

# check_core_dir <os>-<arch>: checks what the loader left in SNOWFLAKE_CORE_DIR.
# Linux and macOS remove the file once it is loaded; Windows keeps one DLL named
# after its hash for later processes.
check_core_dir() {
  [[ -n ${SNOWFLAKE_CORE_DIR:-} ]] || return 0
  local names=""
  if [[ -d $SNOWFLAKE_CORE_DIR ]]; then
    names=$(ls -A "$SNOWFLAKE_CORE_DIR")
  fi
  if [[ $1 == windows-* ]]; then
    if [[ $names == libsf_core-*.dll && $names != *$'\n'* ]]; then
      echo "ok: $SNOWFLAKE_CORE_DIR holds only $names"
    else
      fail "$SNOWFLAKE_CORE_DIR does not hold exactly one libsf_core-<sha256>.dll: ${names:-empty}"
    fi
  elif [[ -n $names ]]; then
    fail "$SNOWFLAKE_CORE_DIR is not empty: $names"
  else
    echo "ok: $SNOWFLAKE_CORE_DIR is empty"
  fi
}

# check_dynamic <binary> <os>-<arch>: runs a binary linked with a dynamic core
# twice and checks the platform, where the library was loaded from, and what
# was left on disk.
check_dynamic() {
  local bin=$1 platform=$2
  expect_dynamic "$platform" "$bin"
  if missing_exports "$platform"; then
    expect_dynamic "$platform" "$bin" >/dev/null
  else
    if [[ $platform == linux-* ]]; then
      expect_contains "output" "$APP_OUT" "loaded from memory"
    else
      expect_contains "output" "$APP_OUT" "loaded from cache directory"
    fi
    time "$bin" >/dev/null
  fi
  check_core_dir "$platform"
}

finish() {
  if [[ $FAILED -ne 0 ]]; then
    echo
    echo "Some checks failed." >&2
    exit 1
  fi
  echo
  echo "All checks passed."
}

if [[ ${1:-} == --check-binary ]]; then
  if [[ $# -ne 3 ]]; then
    echo "usage: $0 --check-binary <binary> <os>-<arch>" >&2
    exit 2
  fi
  unset SNOWFLAKE_CORE_LOAD_MODE SNOWFLAKE_CORE_DIR
  chmod +x "$2"
  log "Cross-built binary $(basename "$2") on $(uname -s) $(uname -m)"
  check_dynamic "$2" "$3"
  finish
  exit 0
fi

if [[ $# -lt 1 ]]; then
  echo "usage: $0 <proxy-dir> [<devel-dirs>]" >&2
  exit 2
fi

PROXY=$(abspath "$1")
DEVEL_DIRS=${2:+$(abspath "$2")}
DRIVER_SRC=$(abspath "$(dirname "$0")/../..")
APPS=$(abspath "$(dirname "$0")/testdata/apps")
WORK_DIR=${WORK_DIR:-$(mktemp -d)}
mkdir -p "$WORK_DIR"
WORK_DIR=$(abspath "$WORK_DIR")
SCENARIOS=${SCENARIOS:-"1 2 3 4 5 6 7 8"}
PLATFORMS=${PLATFORMS:-"darwin-amd64 darwin-arm64 linux-amd64 linux-arm64 windows-amd64 windows-arm64"}

DRIVER=go.snowflake.com/drivers/gosnowflake
CORE=$DRIVER/core
V1=v0.1.0-poc
V2=v0.2.0-poc
HOST_OS=$(go env GOOS)
HOST="$HOST_OS-$(go env GOARCH)"
APP=$(exe_name app "$HOST_OS")

if [[ $PROXY == /* ]]; then
  export GOPROXY="file://$PROXY,https://proxy.golang.org"
else
  export GOPROXY="file:///$PROXY,https://proxy.golang.org"
fi
export GONOSUMDB=go.snowflake.com
export GOWORK=off
export GOTOOLCHAIN=local
export GOFLAGS=-modcacherw
unset SNOWFLAKE_CORE_LOAD_MODE
export SNOWFLAKE_CORE_DIR="$WORK_DIR/core-dir"
rm -rf "$SNOWFLAKE_CORE_DIR"

has_module() { [[ -d "$PROXY/$1/@v" ]]; }

# new_scenario <n> <app>: fresh module cache for scenario n, and a copy of
# testdata/apps/<app> as the working directory.
new_scenario() {
  SDIR="$WORK_DIR/s$1"
  rm -rf "$SDIR"
  mkdir -p "$SDIR/app"
  export GOMODCACHE="$SDIR/modcache"
  cp -R "$APPS/$2/." "$SDIR/app/"
  cd "$SDIR/app"
}

report_downloads() {
  local dl="$GOMODCACHE/cache/download"
  local sf=0
  [[ -d "$dl/go.snowflake.com" ]] && sf=$(du -sk "$dl/go.snowflake.com" | cut -f1)
  echo "downloads: $(du -sk "$dl" | cut -f1) KiB total, $sf KiB from go.snowflake.com"
  if [[ -d "$dl/go.snowflake.com" ]]; then
    find "$dl/go.snowflake.com" -name '*.zip' | sort | while read -r z; do
      printf '  %8d KiB  %s\n' $(($(wc -c <"$z") / 1024)) "${z#"$dl"/}"
    done
  fi
}

report_binary() {
  printf 'binary %s: %d KiB\n' "$(basename "$1")" $(($(wc -c <"$1") / 1024))
}

scenario_1() {
  log "1. One platform, dynamic, CGO_ENABLED=0 (testdata/apps/dynamic-$HOST)"
  if ! has_module "$CORE/$HOST"; then
    fail "no core module for $HOST in the proxy"
    return
  fi
  new_scenario 1 "dynamic-$HOST"
  go mod tidy
  CGO_ENABLED=0 go build -o "$APP" .
  report_downloads
  report_binary "$APP"
  check_dynamic "./$APP" "$HOST"
}

scenario_2() {
  log "2. Disk fallback (SNOWFLAKE_CORE_LOAD_MODE=disk)"
  if [[ $HOST != linux-* ]]; then
    echo "skipped: only Linux loads from memory; other platforms always use the disk (scenario 1)"
    return
  fi
  if [[ ! -x "$WORK_DIR/s1/app/$APP" ]]; then
    echo "skipped: needs the scenario 1 binary"
    return
  fi
  local out
  out=$(SNOWFLAKE_CORE_LOAD_MODE=disk "$WORK_DIR/s1/app/$APP")
  echo "$out"
  expect_contains "output" "$out" "loaded from cache directory"
  check_core_dir "$HOST"
}

scenario_3() {
  log "3. Several platforms (testdata/apps/all), cross-built with CGO_ENABLED=0"
  new_scenario 3 all
  go mod tidy
  local p goos goarch bin
  for p in $PLATFORMS; do
    if ! has_module "$CORE/$p"; then
      echo "no core module for $p; not building it"
      continue
    fi
    goos=${p%-*}
    goarch=${p#*-}
    bin=$(exe_name "app-$p" "$goos")
    CGO_ENABLED=0 GOOS=$goos GOARCH=$goarch go build -o "$bin" .
    report_binary "$bin"
  done
  report_downloads
  bin=$(exe_name "app-$HOST" "$HOST_OS")
  if [[ -x "$bin" ]]; then
    check_dynamic "./$bin" "$HOST"
  else
    fail "no native binary $bin"
  fi
}

scenario_4() {
  log "4. Static (testdata/apps/static-$HOST), CGO_ENABLED=1"
  if [[ ! -d "$APPS/static-$HOST" ]]; then
    echo "skipped: no static app for $HOST"
    return
  fi
  if ! has_module "$CORE/$HOST-static"; then
    fail "testdata/apps/static-$HOST exists, but the proxy has no $CORE/$HOST-static"
    return
  fi
  new_scenario 4 "static-$HOST"
  go mod tidy
  CGO_ENABLED=1 go build -o "$APP" .
  report_downloads
  report_binary "$APP"
  local out
  out=$("./$APP")
  echo "$out"
  expect_contains "output" "$out" "($HOST, static)"

  local err
  if err=$(CGO_ENABLED=0 go build -o app-nocgo . 2>&1); then
    fail "static core built with CGO_ENABLED=0"
  else
    expect_contains "CGO_ENABLED=0 build error" "$err" "undefined: staticCoreRequiresCGOEnabled"
  fi

  log "4b. A dependency imports core/all (testdata/apps/lib-all): the static core is used"
  cp -R "$APPS/lib-all" "$SDIR/lib-all"
  go mod edit -require=example.com/liball@v0.0.0 -replace=example.com/liball=../lib-all
  printf 'package main\n\nimport _ "example.com/liball"\n' >liball.go
  go mod tidy
  CGO_ENABLED=1 go build -o "$APP" .
  out=$("./$APP")
  echo "$out"
  expect_contains "output" "$out" "($HOST, static)"
}

scenario_5() {
  log "5. No core module (testdata/apps/no-core)"
  new_scenario 5 no-core
  go mod tidy
  CGO_ENABLED=0 go build -o "$APP" .
  report_downloads
  local err
  if err=$("./$APP" 2>&1); then
    fail "app without a core succeeded: $err"
  else
    echo "$err"
    expect_contains "error" "$err" "import $CORE/$HOST, or $CORE/all"
  fi
}

scenario_6() {
  log "6. Vendoring (testdata/apps/all), then building with GOPROXY=off"
  new_scenario 6 all
  go mod tidy
  go mod vendor
  local p
  for p in $PLATFORMS; do
    has_module "$CORE/$p" || continue
    if compgen -G "vendor/$CORE/$p/libsf_core.*.gz" >/dev/null; then
      echo "ok: vendor/ has the $p library"
    else
      fail "vendor/ lacks the $p library"
    fi
  done
  echo "vendor/: $(du -sk vendor | cut -f1) KiB"
  GOPROXY=off GOFLAGS="-modcacherw -mod=vendor" GOMODCACHE="$SDIR/empty-modcache" CGO_ENABLED=0 go build -o "$APP" .
  expect_dynamic "$HOST" "./$APP"
}

scenario_7() {
  log "7. Version alignment: upgrading the driver upgrades the core"
  new_scenario 7 "dynamic-$HOST"
  go mod tidy
  go get "$DRIVER@$V2"
  go mod tidy
  local line
  line=$(go list -m "$CORE/$HOST")
  expect_contains "go list -m $CORE/$HOST" "$line" "$V2"
  expect_dynamic "$HOST" env CGO_ENABLED=0 go run .

  log "7b. A replace that pins the driver back to $V1 fails to compile"
  go mod edit -replace="$DRIVER=$DRIVER@$V1"
  go mod tidy
  local err
  if err=$(CGO_ENABLED=0 go build -o "$APP" . 2>&1); then
    fail "core $V2 built against driver $V1"
  else
    expect_contains "build error" "$err" "undefined: coreabi.DriverV0_2_0_poc"
  fi
}

scenario_8() {
  log "8. Driver developer: go.work with the driver source and a devel core"
  if [[ -z "$DEVEL_DIRS" ]]; then
    echo "skipped: no devel module directories given"
    return
  fi
  new_scenario 8 "dynamic-$HOST"
  cd "$SDIR"
  go work init ./app "$DRIVER_SRC" "$DEVEL_DIRS/core/$HOST"
  expect_dynamic "$HOST" env GOWORK="$SDIR/go.work" CGO_ENABLED=0 go run ./app
}

echo "host: $HOST, proxy: $PROXY, work: $WORK_DIR, $(go version)"
for n in $SCENARIOS; do
  "scenario_$n"
done
finish
