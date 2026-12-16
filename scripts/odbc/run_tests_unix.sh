#!/bin/bash
# Run ODBC tests on Unix (Linux/macOS)
# Required env vars: DRIVER_PATH, PARAMETER_PATH, DRIVER_TYPE
# Optional env vars:
#   DRIVER_MANAGER  one of `unixodbc` (default) | `iodbc`. When `iodbc`, the
#                   harness builds against libiodbc's `<sql.h>` (where
#                   `SQLWCHAR == wchar_t == 4 bytes`) and writes a temporary
#                   `sf.odbc.ini` with `DriverManagerEncoding=UTF-32` so the
#                   universal driver matches.
#   SNOWFLAKE_TEST_ODBC_BUILD_JOBS / SNOWFLAKE_TEST_ODBC_JOBS  override parallel builds / CTest jobs.
#   FETCHCONTENT_SOURCE_DIR_CATCH2 / FETCHCONTENT_SOURCE_DIR_PICOJSON
#                   pre-staged sources instead of fetching them during CMake.
#   ODBC_LIBRARY, ODBC_INCLUDE_DIR
#                   When both are set, cmake uses these instead of brew/apt paths.
#   SNOWFLAKE_TEST_ODBC_CMAKE_EXTRA_ARGS
#                   Extra cmake configure flags (word-split).
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
cd "$SCRIPT_DIR/../../odbc_tests"

DRIVER_MANAGER="${DRIVER_MANAGER:-unixodbc}"

# Detect ODBC paths for the chosen driver manager. The C++ test harness binds
# `SQLWCHAR` size at compile time from the DM's `<sql.h>`, so picking the
# right include dir here is what flips the test side between UTF-16 and UTF-32.
# When both ODBC_LIBRARY and ODBC_INCLUDE_DIR are already set, this keeps those
# paths (nix/Releng hosts that have no Homebrew).
if [[ "$(uname)" == "Darwin" ]]; then
    if [[ -z "${ODBC_LIBRARY:-}" || -z "${ODBC_INCLUDE_DIR:-}" ]]; then
        if [[ "$DRIVER_MANAGER" == "iodbc" ]]; then
            # macOS ships /usr/lib/libiodbc.dylib but its headers aren't in the
            # public SDK; use Homebrew's libiodbc which provides both.
            DM_PREFIX=$(brew --prefix libiodbc)
            ODBC_LIBRARY="${DM_PREFIX}/lib/libiodbc.dylib"
            ODBC_INCLUDE_DIR="${DM_PREFIX}/include"
        else
            DM_PREFIX=$(brew --prefix unixodbc)
            ODBC_LIBRARY="${DM_PREFIX}/lib/libodbc.dylib"
            ODBC_INCLUDE_DIR="${DM_PREFIX}/include"
        fi
    fi
    NPROC=$(sysctl -n hw.ncpu)
else
    if [[ -z "${ODBC_LIBRARY:-}" || -z "${ODBC_INCLUDE_DIR:-}" ]]; then
        if [[ "$DRIVER_MANAGER" == "iodbc" ]]; then
            ODBC_LIBRARY="/usr/lib/x86_64-linux-gnu/libiodbc.so.2"
            ODBC_INCLUDE_DIR="/usr/include/iodbc"
        else
            ODBC_LIBRARY=$(cc -print-file-name=libodbc.so)
            if [[ "$ODBC_LIBRARY" != /* || ! -f "$ODBC_LIBRARY" ]]; then
                echo "run_tests: cc could not find libodbc.so for the native architecture. Install unixODBC development files." >&2
                exit 1
            fi
            ODBC_INCLUDE_DIR="/usr/include"
        fi
    fi
    NPROC=$(nproc)
fi
echo "run_tests: ODBC_LIBRARY=${ODBC_LIBRARY} ODBC_INCLUDE_DIR=${ODBC_INCLUDE_DIR}"

BUILD_JOBS="${SNOWFLAKE_TEST_ODBC_BUILD_JOBS:-$((NPROC * 2))}"
TEST_JOBS="${SNOWFLAKE_TEST_ODBC_JOBS:-$((NPROC * 4))}"
if [[ ! "$BUILD_JOBS" =~ ^[1-9][0-9]*$ || ! "$TEST_JOBS" =~ ^[1-9][0-9]*$ ]]; then
    echo "run_tests: SNOWFLAKE_TEST_ODBC_BUILD_JOBS and SNOWFLAKE_TEST_ODBC_JOBS must be positive integers" >&2
    exit 1
fi

# When testing under iODBC the universal driver must be configured for the
# matching 4-byte SQLWCHAR encoding. Materialise a per-job sf.odbc.ini and
# point SF_ODBC_INI at it; the driver loads this once, on first wide-string
# call, and caches the value for the remainder of the process. We keep the
# file under the test build dir (auto-cleaned with the workspace) and chmod
# it to 0600 so the driver's permission check accepts it.
if [[ "$DRIVER_MANAGER" == "iodbc" ]]; then
    SF_ODBC_INI_FILE="$(pwd)/cmake-build/sf.odbc.ini"
    mkdir -p "$(dirname "$SF_ODBC_INI_FILE")"
    cat > "$SF_ODBC_INI_FILE" <<'EOF'
DriverManagerEncoding=UTF-32
EOF
    chmod 600 "$SF_ODBC_INI_FILE"
    export SF_ODBC_INI="$SF_ODBC_INI_FILE"
    export SF_RUNNING_IODBC_TEST_SUITE=1
    echo "run_tests: configured SF_ODBC_INI=$SF_ODBC_INI_FILE for iODBC (UTF-32)"
    echo "run_tests: exported SF_RUNNING_IODBC_TEST_SUITE=1 for iODBC test gating"
else
    unset SF_RUNNING_IODBC_TEST_SUITE
fi

CCACHE_ARGS=()
if command -v ccache &>/dev/null; then
    CCACHE_ARGS=(-DCMAKE_CXX_COMPILER_LAUNCHER=ccache -DCMAKE_C_COMPILER_LAUNCHER=ccache)
fi

# Prefer Ninja over the default Unix Makefiles generator: file-level parallelism and
# faster dependency scanning typically save 20-40s on the C++ test-harness build.
# Ninja is pre-installed on both ubuntu-latest and macos-latest GHA runners; local devs
# may not have it, so gracefully fall back to the default generator if unavailable.
GENERATOR_ARGS=()
if command -v ninja &>/dev/null; then
    GENERATOR_ARGS=(-G Ninja -DCMAKE_BUILD_TYPE=Debug)
fi

FETCHCONTENT_ARGS=()
if [[ -n "${FETCHCONTENT_SOURCE_DIR_CATCH2:-}" ]]; then
    FETCHCONTENT_ARGS+=("-DFETCHCONTENT_SOURCE_DIR_CATCH2=$FETCHCONTENT_SOURCE_DIR_CATCH2")
fi
if [[ -n "${FETCHCONTENT_SOURCE_DIR_PICOJSON:-}" ]]; then
    FETCHCONTENT_ARGS+=("-DFETCHCONTENT_SOURCE_DIR_PICOJSON=$FETCHCONTENT_SOURCE_DIR_PICOJSON")
fi

mkdir -p cmake-build
# SNOWFLAKE_TEST_ODBC_CMAKE_EXTRA_ARGS is extra configure flags (word-split), for example
# FETCHCONTENT_SOURCE_DIR_* when Catch2/picojson are already on disk.
# shellcheck disable=SC2086
cmake -B cmake-build \
    ${GENERATOR_ARGS[@]+"${GENERATOR_ARGS[@]}"} \
    ${FETCHCONTENT_ARGS[@]+"${FETCHCONTENT_ARGS[@]}"} \
    -D ODBC_LIBRARY="${ODBC_LIBRARY}" \
    -D ODBC_INCLUDE_DIR="${ODBC_INCLUDE_DIR}" \
    -D DRIVER_TYPE="${DRIVER_TYPE}" \
    ${CCACHE_ARGS[@]+"${CCACHE_ARGS[@]}"} \
    ${SNOWFLAKE_TEST_ODBC_CMAKE_EXTRA_ARGS-} \
    .

if command -v ccache &>/dev/null; then
    echo "=== ccache stats BEFORE build ==="
    ccache --show-stats
fi

cmake --build cmake-build -- -j "$BUILD_JOBS"

if command -v ccache &>/dev/null; then
    echo "=== ccache stats AFTER build ==="
    ccache --show-stats
fi

# --- Schema lifecycle: pre-create a shared schema for all test processes ----------
SCHEMA_TOOL="./cmake-build/tools/schema_tool"
# The native lane runs the schema tool from the writable build directory.
run_schema_tool() {
    if [[ -n "${SNOWFLAKE_TEST_ODBC_EXEC:-}" ]]; then
        (cd cmake-build && "$SNOWFLAKE_TEST_ODBC_EXEC" ./tools/schema_tool "$@")
    else
        "$SCHEMA_TOOL" "$@"
    fi
}
SCHEMA_NAME=""
# shellcheck disable=SC2329 # The EXIT trap invokes this function.
cleanup_schema() {
    trap ':' HUP INT TERM
    if [[ "$SCHEMA_NAME" =~ ^TEMP_TEST_SCHEMA_[0-9]+$ ]]; then
        run_schema_tool drop "$SCHEMA_NAME" 2>/dev/null || true
    fi
}
trap cleanup_schema EXIT
trap 'exit 129' HUP
trap 'exit 130' INT
trap 'exit 143' TERM
if SCHEMA_NAME=$(run_schema_tool create); then
    if [[ ! "$SCHEMA_NAME" =~ ^TEMP_TEST_SCHEMA_[0-9]+$ ]]; then
        echo "run_tests: schema_tool returned an invalid name, falling back to per-process"
    else
        export ODBC_TEST_SCHEMA="$SCHEMA_NAME"
        echo "run_tests: using shared schema $SCHEMA_NAME"
    fi
else
    SCHEMA_NAME=""
    echo "run_tests: schema pre-creation failed, falling back to per-process"
fi

CTEST_ARGS=()
if [[ -n "${CTEST_FILTER:-}" ]]; then
    CTEST_ARGS+=(-L "$CTEST_FILTER" --no-tests=error)
fi

JUNIT_FILE=""
passthrough=("$@")
for ((i = 0; i < ${#passthrough[@]}; i++)); do
    case "${passthrough[$i]}" in
        --output-junit)
            JUNIT_FILE="${passthrough[$((i + 1))]:-}"
            ;;
        --output-junit=*)
            JUNIT_FILE="${passthrough[$i]#*=}"
            ;;
    esac
done
CTEST_LOG=""
if [[ -n "$JUNIT_FILE" ]]; then
    CTEST_LOG="${JUNIT_FILE%.xml}.ctest.log"
    CTEST_ARGS+=(--output-log "$CTEST_LOG")
fi

set +e
${SNOWFLAKE_TEST_ODBC_EXEC:+"$SNOWFLAKE_TEST_ODBC_EXEC"} ctest -j "$TEST_JOBS" -C Debug --test-dir cmake-build \
    --output-on-failure ${CTEST_ARGS[@]+"${CTEST_ARGS[@]}"} "$@"
ctest_status=$?
set -e

if [[ -n "$JUNIT_FILE" && -f "$JUNIT_FILE" && -n "$CTEST_LOG" && -f "$CTEST_LOG" ]]; then
    ${SNOWFLAKE_TEST_ODBC_EXEC:+"$SNOWFLAKE_TEST_ODBC_EXEC"} python3 "$SCRIPT_DIR/annotate_ctest_junit_retries.py" \
        --junit "$JUNIT_FILE" --log "$CTEST_LOG" \
        || echo "run_tests: warning: failed to annotate JUnit retries in $JUNIT_FILE" >&2
fi
exit "$ctest_status"
