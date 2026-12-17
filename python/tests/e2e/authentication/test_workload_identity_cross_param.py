import pytest

from ...compatibility import IS_UNIVERSAL_DRIVER
from .auth_helpers import verify_simple_query_execution


pytestmark = pytest.mark.skipif(not IS_UNIVERSAL_DRIVER, reason="Requires universal driver")


@pytest.mark.parametrize(
    "wif_param,value",
    [
        ("workload_identity_provider", "AWS"),
        ("workload_identity_entra_resource", "api://00000000-0000-0000-0000-000000000001"),
        ("workload_identity_impersonation_path", "arn:aws:iam::123456789012:role/A"),
    ],
)
def test_should_ignore_wif_param_under_non_wif_authenticator(connection_factory, wif_param, value):
    # When Trying to Connect with the default authenticator plus a WIF-only param
    connection = connection_factory(**{wif_param: value})

    # Then the WIF-only param is ignored and a simple query can be executed
    with connection:
        verify_simple_query_execution(connection)
