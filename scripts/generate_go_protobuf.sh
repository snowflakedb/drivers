#!/usr/bin/env bash
#
# Regenerate gosnowflake/internal/corepb from protobuf/database_driver_v1.proto.
#
# The Go code is committed rather than generated at build time: the go command
# runs no build scripts, so an application that imports the driver module gets
# only the files in it.
#
# protoc-gen-go is built from the driver module, at the version the `tool`
# directive in gosnowflake/go.mod pins. Pass --check to verify the committed
# code is current without rewriting it (for CI). Hand-written *_test.go files
# in the package are neither compared nor removed.
#
# Usage:
#   scripts/generate_go_protobuf.sh [--check]

set -euo pipefail

case "${1:-}" in
    "") check=false ;;
    --check) check=true ;;
    *)
        echo "usage: scripts/generate_go_protobuf.sh [--check]" >&2
        exit 2
        ;;
esac

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
OUTPUT="${REPO_ROOT}/gosnowflake/internal/corepb"

work="$(mktemp -d)"
trap 'rm -rf "${work}"' EXIT

(cd "${REPO_ROOT}/gosnowflake" && go build -o "${work}/protoc-gen-go" google.golang.org/protobuf/cmd/protoc-gen-go)
gofmt="$(cd "${REPO_ROOT}/gosnowflake" && go env GOROOT)/bin/gofmt"

(cd "${REPO_ROOT}" && cargo run --locked -q -p proto_generator --bin proto_generator -- \
    --generator go \
    --input protobuf/database_driver_v1.proto \
    --output "${work}/corepb" \
    --option "protoc_gen_go=${work}/protoc-gen-go" >/dev/null)

"${gofmt}" -w "${work}/corepb"

if [[ "${check}" == true ]]; then
    if ! diff -ru -x '*_test.go' "${OUTPUT}" "${work}/corepb"; then
        echo >&2
        echo "error: ${OUTPUT#"${REPO_ROOT}/"} is out of date." >&2
        echo "       Run scripts/generate_go_protobuf.sh and commit the result." >&2
        exit 1
    fi
    echo "gosnowflake/internal/corepb is up to date."
    exit 0
fi

mkdir -p "${OUTPUT}"
find "${OUTPUT}" -maxdepth 1 -type f -name '*.go' ! -name '*_test.go' -delete
cp "${work}/corepb/"*.go "${OUTPUT}/"
echo "wrote ${OUTPUT#"${REPO_ROOT}/"}"
