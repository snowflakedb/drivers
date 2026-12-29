"""Fork after importing the connector and logging, then verify the child builds its own runtime and async drain."""

from __future__ import annotations

import asyncio
import logging
import os
import traceback

from fork_helpers import assert_info_log, assert_no_threads, async_core_call, wait_for_child


logging.basicConfig(level=logging.DEBUG)

import snowflake.connector  # noqa: E402
import snowflake.connector.config_manager  # noqa: E402, F401


assert_info_log("snowflake.connector.test_pre_fork_sync", "parent-pre-fork-log", on_caller_thread=True)
assert_no_threads("tokio-rt-worker", "sf-log-drain")

pid = os.fork()
if pid == 0:
    try:
        asyncio.run(async_core_call())
        assert_info_log("snowflake.connector.test_fork_import_drain", "child-import-log", on_caller_thread=False)
        os._exit(0)
    except BaseException:
        traceback.print_exc()
        os._exit(1)
raise SystemExit(wait_for_child(pid))
