"""Use the core and async logging in the parent, fork, and verify child calls raise and logging falls back."""

from __future__ import annotations

import asyncio
import os
import sys
import time

from fork_helpers import assert_info_log, assert_no_threads, fork_and_run

import snowflake.connector

from snowflake.connector._core import sf_core_python
from snowflake.connector._internal.api_client.client_api import async_core_driver, core_driver
from snowflake.connector.errors import ProgrammingError


os.environ.pop("SF_SKIP_WARNING_FOR_READ_PERMISSIONS_ON_CONFIG_FILE", None)
config_file = sys.argv[1]

core_driver.driver_get_fips_status()
parent_pid = os.getpid()


def early_child() -> None:
    sf_core_python.config_load_all_sections(config_file, None, False)
    assert_no_threads("sf-log-drain")


assert_no_threads("sf-log-drain")
assert fork_and_run(early_child, timeout=10) == 0

logger_name = "snowflake.connector.test_post_fork_log"
assert_info_log(logger_name, "parent-before-fork", on_caller_thread=False)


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

    assert sf_core_python.log_event(2, "raw-post-fork", __file__, 1, "child", logger_name) == 1
    sf_core_python.config_load_all_sections(config_file, None, False)
    assert_info_log(logger_name, "child-fallback-log", on_caller_thread=True, flush=False)

    t0 = time.monotonic()
    assert sf_core_python.flush_logs(5000) is False
    assert time.monotonic() - t0 < 1.0


assert fork_and_run(child_main, timeout=10, run_atexit=True) == 0
core_driver.driver_get_fips_status()
assert_info_log(logger_name, "parent-after-fork", on_caller_thread=False)
print("parent ok", parent_pid, flush=True)
