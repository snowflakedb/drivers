"""Print the settled tokio worker count after a sync call and after a sync and an async call.

The pool is fixed at 8 workers so that a second runtime shows up as 8 more.
"""

from __future__ import annotations

import asyncio
import os


os.environ["TOKIO_WORKER_THREADS"] = "8"

from fork_helpers import async_core_call, settled_tokio_workers

import snowflake.connector  # noqa: F401

from snowflake.connector._internal.api_client.client_api import core_driver


core_driver.driver_get_fips_status()
after_sync = settled_tokio_workers()
asyncio.run(async_core_call())
core_driver.driver_get_fips_status()
print(after_sync, settled_tokio_workers())
