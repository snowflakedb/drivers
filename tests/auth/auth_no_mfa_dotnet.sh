#!/bin/bash
# .NET requires_no_mfa tests (parameters_aws_local.json).

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
source "${SCRIPT_DIR}/auth_no_mfa_common.sh"

TEST_CLASS="Snowflake.Data.Tests.E2E.UserPasswordTest"

echo ""
echo "=== Running .NET requires_no_mfa tests (new driver) ==="
"${WORKSPACE_ROOT}/scripts/test-dotnet.sh" e2e -- -class "${TEST_CLASS}"

echo ""
echo "=== Running .NET requires_no_mfa tests (old driver) ==="
# The first run built the solution; the old driver needs no sf_core.
"${WORKSPACE_ROOT}/scripts/test-dotnet.sh" e2e-old --skip-build -- -class "${TEST_CLASS}"
