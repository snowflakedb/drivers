#!/bin/bash
#
# Build the SPCS auth e2e probe image (linux/amd64).
#
# The build context is the repository root (the image compiles sf_core), so this
# script resolves the repo root regardless of where it is invoked from.
#
# Usage:
#   ./tests/docker/spcs/build.sh
#
# Optional environment variables:
#   PLATFORM   - docker build platform (default: linux/arm64; the SPCS pool uses
#                an ARM instance family, GEN_ARM_G1_2)
#   IMAGE_TAG  - full local tag override (default: <image-name>:<version>)
#
# Optional, for a host that reaches only an internal registry mirror. Each SNOWFLAKE_SPCS_* variable,
# when set, becomes the Dockerfile build argument of the name after the prefix; unset, the
# Dockerfile defaults (Docker Hub images, apt, crates.io) apply:
#   SNOWFLAKE_SPCS_RUST_IMAGE            - builder stage base image (RUST_IMAGE)
#   SNOWFLAKE_SPCS_RUNTIME_IMAGE         - runtime stage base image (RUNTIME_IMAGE)
#   SNOWFLAKE_SPCS_INSTALL_APT_PACKAGES  - "false" skips the apt installs (INSTALL_APT_PACKAGES)
#   SNOWFLAKE_SPCS_CARGO_MIRROR_INDEX    - crates index URL, sparse+https://... (CARGO_MIRROR_INDEX)
#   SNOWFLAKE_SPCS_RUSTUP_DIST_SERVER    - rustup dist server for the toolchain components (RUSTUP_DIST_SERVER)
#   SNOWFLAKE_SPCS_RUSTUP_UPDATE_ROOT    - rustup update root (RUSTUP_UPDATE_ROOT)
#   SNOWFLAKE_SPCS_PROTOC_FILE           - protoc binary inside the repository, relative path (PROTOC_FILE)
#   SNOWFLAKE_SPCS_DOCKERFILE_SYNTAX     - BuildKit Dockerfile frontend image (BUILDKIT_SYNTAX)
#   SNOWFLAKE_SPCS_BUILD_NETWORK         - docker build --network value, e.g. host
#
# To push to a Snowflake image repository, log in and retag/push:
#   snow spcs image-registry login
#   docker tag <local-tag> <org>-<account>.registry.snowflakecomputing.com/testing_setup/public/ud_test_image_repo/spcs_probe:<version>
#   docker push <org>-<account>.registry.snowflakecomputing.com/testing_setup/public/ud_test_image_repo/spcs_probe:<version>

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/../../.." && pwd)"

PLATFORM="${PLATFORM:-linux/arm64}"
IMAGE_NAME="snowflakedb/snowdrivers-test-spcs-universal-driver"
IMAGE_VERSION="1"
LOCAL_TAG="${IMAGE_TAG:-${IMAGE_NAME}:${IMAGE_VERSION}}"

EXTRA_ARGS=()
for NAME in RUST_IMAGE RUNTIME_IMAGE INSTALL_APT_PACKAGES CARGO_MIRROR_INDEX RUSTUP_DIST_SERVER RUSTUP_UPDATE_ROOT PROTOC_FILE; do
    VAR="SNOWFLAKE_SPCS_${NAME}"
    if [[ -n "${!VAR:-}" ]]; then
        EXTRA_ARGS+=(--build-arg "${NAME}=${!VAR}")
    fi
done
if [[ -n "${SNOWFLAKE_SPCS_DOCKERFILE_SYNTAX:-}" ]]; then
    EXTRA_ARGS+=(--build-arg "BUILDKIT_SYNTAX=${SNOWFLAKE_SPCS_DOCKERFILE_SYNTAX}")
fi
if [[ -n "${SNOWFLAKE_SPCS_BUILD_NETWORK:-}" ]]; then
    EXTRA_ARGS+=(--network "$SNOWFLAKE_SPCS_BUILD_NETWORK")
fi

docker build \
    --platform="$PLATFORM" \
    --file "$SCRIPT_DIR/Dockerfile" \
    --tag "$LOCAL_TAG" \
    ${EXTRA_ARGS[@]+"${EXTRA_ARGS[@]}"} \
    "$REPO_ROOT"

echo "Built: ${LOCAL_TAG}"
echo ""
echo "To push to a Snowflake image repository:"
echo "  snow spcs image-registry login"
echo "  docker tag ${LOCAL_TAG} <registry>/testing_setup/public/ud_test_image_repo/spcs_probe:${IMAGE_VERSION}"
echo "  docker push <registry>/testing_setup/public/ud_test_image_repo/spcs_probe:${IMAGE_VERSION}"
