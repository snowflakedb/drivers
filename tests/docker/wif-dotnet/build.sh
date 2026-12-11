#!/bin/bash
#
# Build the local .NET WIF artifact image (linux/amd64).
#
# Usage:
#   ./tests/docker/wif-dotnet/build.sh
#
# Optional environment variables:
#   PLATFORM   - docker build platform (default: linux/amd64)
#   IMAGE_TAG  - full image tag (default: ud-wif-dotnet-local:latest)

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"

PLATFORM="${PLATFORM:-linux/amd64}"
IMAGE_TAG="${IMAGE_TAG:-ud-wif-dotnet-local:latest}"

docker build \
  --platform="$PLATFORM" \
  --tag "$IMAGE_TAG" \
  "$SCRIPT_DIR"

echo "Built: ${IMAGE_TAG}"
