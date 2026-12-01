#!/bin/bash -e
#
# Builds a .NET tree that can run the WIF e2e tests in a public .NET runtime
# image on a WIF cloud VM. The VMs have no Rust or .NET SDK, so the test
# assembly and libsf_core.so are built here and shipped.
# Output: tests/auth/wif/artifacts/dotnet_wif.tar.gz
#
# Layout inside the tarball:
#   dotnet-e2e/            build output of Snowflake.Data.Tests.E2E (net10.0), including libsf_core.so
#   sf_core/               empty marker directory; ITFixture walks up from the working directory to find it
#   target/debug/          holds libsf_core.so, the location ITFixture exports as SF_CORE_LIB_PATH

set -o pipefail

THIS_DIR="$( cd "$( dirname "${BASH_SOURCE[0]}" )" && pwd )"
REPO_ROOT="$( cd "$THIS_DIR/../.." && pwd )"
ARTIFACT_DIR="$THIS_DIR/wif/artifacts"
ARTIFACT="$ARTIFACT_DIR/dotnet_wif.tar.gz"
PROJECT=tests/Snowflake.Data.Tests.E2E/Snowflake.Data.Tests.E2E.csproj
FRAMEWORK=net10.0
BUILD_PROPS=("-p:TargetFrameworks=$FRAMEWORK" "-p:TreatWarningsAsErrors=false")
OUTPUT_DIR="$REPO_ROOT/dotnet/tests/Snowflake.Data.Tests.E2E/bin/Debug/$FRAMEWORK"

log() {
  printf '[wif-artifact][%s] %s\n' "$(date -u +'%H:%M:%S')" "$*"
}

if ! dotnet --list-sdks | grep -q '^10\.'; then
  echo "ERROR: the .NET 10 SDK is required to build the WIF artifact" >&2
  exit 1
fi

mkdir -p "$ARTIFACT_DIR"
rm -f "$ARTIFACT"
cd "$REPO_ROOT/dotnet"

log "dotnet restore"
dotnet restore "$PROJECT" "${BUILD_PROPS[@]}"
log "Regenerating the protobuf sources"
dotnet msbuild -t:RegenerateProto -v:q -nologo "${BUILD_PROPS[@]}" src/Snowflake.Data.Proto/
log "Building the E2E project and the native core (cargo, several minutes cold)"
dotnet build "$PROJECT" -f "$FRAMEWORK" "${BUILD_PROPS[@]}" --no-restore

if [[ ! -f "$OUTPUT_DIR/libsf_core.so" ]]; then
  echo "ERROR: $OUTPUT_DIR/libsf_core.so was not built" >&2
  exit 1
fi

STAGE="$(mktemp -d)"
trap 'rm -rf "$STAGE"' EXIT
mkdir -p "$STAGE/dotnet-e2e" "$STAGE/sf_core" "$STAGE/target/debug"
cp -R "$OUTPUT_DIR/." "$STAGE/dotnet-e2e/"
cp "$OUTPUT_DIR/libsf_core.so" "$STAGE/target/debug/"

log "Packing $(du -sh "$STAGE" | cut -f1) into the artifact"
tar -czf "$ARTIFACT" -C "$STAGE" dotnet-e2e sf_core target

echo "Staged $ARTIFACT"
ls -la "$ARTIFACT"
