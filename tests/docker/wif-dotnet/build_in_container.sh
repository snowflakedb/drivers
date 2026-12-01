#!/bin/bash
#
# Builds the .NET WIF artifact inside the linux/amd64 container that
# tests/auth/run_wif_local.sh starts. Reads the repo from /source (read-only)
# and leaves dotnet_wif.tar.gz in /artifacts.
# All necessary dependencies come from tests/docker/wif-dotnet/Dockerfile.

set -euo pipefail

WORKSPACE=/workspace

log() {
  printf '[wif-build][%s] %s\n' "$(date -u +'%H:%M:%S')" "$*"
}

log "Copying the repository into $WORKSPACE"
# /source is read-only. dotnet and cargo need a writable tree. Build outputs of
# a macOS host hold Darwin binaries, so they are left behind.
mkdir -p "$WORKSPACE"
tar -C /source \
  --exclude=.git \
  --exclude=target \
  --exclude=nodejs/node_modules \
  --exclude=nodejs/_build \
  --exclude='dotnet/**/bin' \
  --exclude='dotnet/**/obj' \
  --exclude=tests/auth/wif/artifacts \
  -cf - . | tar -C "$WORKSPACE" -xf -

cd "$WORKSPACE"
rustup show

export CARGO_TARGET_DIR=/cargo-target
./tests/auth/build_wif_dotnet_artifacts.sh
cp "$WORKSPACE/tests/auth/wif/artifacts/dotnet_wif.tar.gz" /artifacts/dotnet_wif.tar.gz
log "Artifact ready: $(du -h /artifacts/dotnet_wif.tar.gz | cut -f1)"
