"""Read ``config.toml``, check no tokio workers started, fork, and make an async core call in the child.

Usage: fork_after_config_read.py <SNOWFLAKE_HOME directory containing config.toml>
"""

from __future__ import annotations

import asyncio
import os
import sys
import traceback

from fork_helpers import async_core_call, tokio_workers, wait_for_child


os.environ["SNOWFLAKE_HOME"] = sys.argv[1]

import snowflake.connector  # noqa: F401

from snowflake.connector.config_manager import CONFIG_MANAGER


assert CONFIG_MANAGER["default_connection_name"] == "from_config"
assert tokio_workers() == 0, tokio_workers()

pid = os.fork()
if pid == 0:
    try:
        asyncio.run(async_core_call())
        os._exit(0)
    except BaseException:
        traceback.print_exc()
        os._exit(1)
raise SystemExit(wait_for_child(pid))
