#!/bin/bash
#
# .NET authentication E2E tests using the shared preprod auth container.

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
source "${SCRIPT_DIR}/auth_browser_common.sh"

case "${AUTH_BROWSER_MODE:-universal}" in
    universal)
        SUITE=e2e
        ;;
    reference)
        SUITE=e2e-old
        ;;
    *)
        echo "ERROR: unknown AUTH_BROWSER_MODE '${AUTH_BROWSER_MODE:-}'" >&2
        exit 1
        ;;
esac

# The auth container image ships no .NET SDK. Restoring the solution needs the .NET 11 SDK
# because every test project also targets net11.0; scripts/test-dotnet.sh runs net10.0.
export DOTNET_ROOT="${HOME}/.dotnet"
export PATH="${DOTNET_ROOT}:${PATH}"
export DOTNET_CLI_TELEMETRY_OPTOUT=1
export DOTNET_NOLOGO=1
if ! dotnet --list-sdks 2>/dev/null | grep -q '^11\.'; then
    echo "=== Installing the .NET 10 and 11 SDKs into ${DOTNET_ROOT} ==="
    curl -sSL https://dot.net/v1/dotnet-install.sh -o /tmp/dotnet-install.sh
    for channel in 10.0 11.0; do
        bash /tmp/dotnet-install.sh --channel "${channel}" --quality ga --install-dir "${DOTNET_ROOT}"
    done
fi
if ! ldconfig -p | grep -q libicuuc; then
    echo "=== Installing ICU for .NET globalization ==="
    apt-get update -qq
    apt-get install -y -qq --no-install-recommends libicu-dev
fi

echo ""
echo "=== Running .NET authentication E2E tests (${SUITE}) ==="
"${WORKSPACE_ROOT}/scripts/test-dotnet.sh" "${SUITE}" -- -trait "Category=AuthBrowser"
