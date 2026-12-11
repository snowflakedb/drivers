"""Print whether the first core call starts tokio workers."""

from __future__ import annotations

import time

from fork_helpers import tokio_workers

import snowflake.connector  # noqa: F401

from snowflake.connector._internal.api_client.client_api import core_driver


core_driver.driver_get_fips_status()
deadline = time.monotonic() + 10
while tokio_workers() == 0 and time.monotonic() < deadline:
    time.sleep(0.05)
print(tokio_workers() > 0)
