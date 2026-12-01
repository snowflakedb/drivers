#!/bin/bash -e
#
# Runs inside a public .NET runtime container on a WIF cloud VM.
# Expects /tests/dotnet_wif.tar.gz, /tests/parameters.json, and
# /tests/dotnet_test_args (NUL-separated extra xUnit arguments from
# run_wif.sh, empty when none are given).
# WIF_SUITE selects e2e (universal) or e2e-old-driver (reference).

set -euo pipefail

TESTS_DIR="$( cd "$( dirname "${BASH_SOURCE[0]}" )" && pwd )"
WORK_DIR=/tmp/dotnet_wif

log() {
  printf '[wif-vm][%s] %s\n' "$(date -u +'%H:%M:%S')" "$*"
}

log "dotnet $(dotnet --list-runtimes | head -n 1) on $(uname -m)"

log "Unpacking dotnet_wif.tar.gz ($(du -h "$TESTS_DIR/dotnet_wif.tar.gz" | cut -f1))"
unpack_started=$SECONDS
mkdir -p "$WORK_DIR"
tar -xzf "$TESTS_DIR/dotnet_wif.tar.gz" -C "$WORK_DIR"
log "Unpacked in $((SECONDS - unpack_started))s"

ldd_out=$(ldd "$WORK_DIR/dotnet-e2e/libsf_core.so")
if grep -q 'not found' <<<"$ldd_out"; then
  echo "ERROR: libsf_core.so has unresolved shared libraries:" >&2
  grep 'not found' <<<"$ldd_out" >&2
  exit 1
fi

if ! grep -q '"SNOWFLAKE_TEST_WIF_PROVIDER"' "$TESTS_DIR/parameters.json"; then
  echo "ERROR: parameters.json has no SNOWFLAKE_TEST_WIF_PROVIDER; the live WIF tests would be skipped" >&2
  exit 1
fi

if [[ ! -f "$TESTS_DIR/dotnet_test_args" ]]; then
  echo "ERROR: missing $TESTS_DIR/dotnet_test_args (xUnit arguments from run_wif.sh)" >&2
  exit 1
fi
mapfile -d '' -t xunit_args < "$TESTS_DIR/dotnet_test_args"

export PARAMETER_PATH="$TESTS_DIR/parameters.json"
export SF_CORE_LIB_PATH="$WORK_DIR/dotnet-e2e"
export DOTNET_NOLOGO=1
export DOTNET_CLI_TELEMETRY_OPTOUT=1
if [[ "${WIF_SUITE:-e2e}" == e2e-old-driver ]]; then
  export SNOWFLAKE_DOTNET_USE_OLD_DRIVER=1
fi

cd "$WORK_DIR/dotnet-e2e"
log "Starting dotnet Snowflake.Data.Tests.E2E.dll -class Snowflake.Data.Tests.E2E.WorkloadIdentityTest ${xunit_args[*]:-} (suite ${WIF_SUITE:-e2e})"
dotnet Snowflake.Data.Tests.E2E.dll -class Snowflake.Data.Tests.E2E.WorkloadIdentityTest "${xunit_args[@]}"
