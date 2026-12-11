"""Use the core in the parent, fork, and try a sync call, an async call, and ``connect()`` in the child.

The child prints one line per call. The parent makes another core call after
the child exits and prints ``parent ok <pid>``.
"""

from __future__ import annotations

import asyncio
import os

from fork_helpers import fork_and_run

import snowflake.connector

from snowflake.connector._internal.api_client.client_api import async_core_driver, core_driver
from snowflake.connector.errors import ProgrammingError


core_driver.driver_get_fips_status()
parent_pid = os.getpid()


def sync_call() -> None:
    core_driver.driver_get_fips_status()


def async_call() -> None:
    asyncio.run(async_core_driver.database_new())


def connect() -> None:
    snowflake.connector.connect(account="a", user="u", password="p")


def child_main() -> None:
    for name, call in (("sync", sync_call), ("async", async_call), ("connect", connect)):
        try:
            call()
        except ProgrammingError as exc:
            print(name, "ProgrammingError", os.getpid() != parent_pid, str(exc), flush=True)
        except BaseException as exc:
            print(name, "unexpected", repr(exc), flush=True)


assert fork_and_run(child_main) == 0
core_driver.driver_get_fips_status()
print("parent ok", parent_pid, flush=True)
