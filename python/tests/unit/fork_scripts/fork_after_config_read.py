"""Read a 0644 ``config.toml``, check warnings arrive without starting background threads, then fork.

Usage: fork_after_config_read.py <SNOWFLAKE_HOME directory containing 0644 config.toml>
"""

from __future__ import annotations

import asyncio
import logging
import os
import sys
import threading
import traceback

from fork_helpers import assert_no_threads, async_core_call, capture_logs, wait_for_child


os.environ["SNOWFLAKE_HOME"] = sys.argv[1]
os.environ.pop("SF_SKIP_WARNING_FOR_READ_PERMISSIONS_ON_CONFIG_FILE", None)
core_records, _ = capture_logs("snowflake.connector._core")

import snowflake.connector  # noqa: E402, F401

from snowflake.connector.config_manager import CONFIG_MANAGER  # noqa: E402


assert CONFIG_MANAGER["default_connection_name"] == "from_config"
assert any(
    level == logging.WARNING and "readable by group or others" in msg and tid == threading.get_ident()
    for level, msg, tid in core_records
), core_records
assert_no_threads("tokio-rt-worker", "sf-log-drain")

pid = os.fork()
if pid == 0:
    try:
        asyncio.run(async_core_call())
        os._exit(0)
    except BaseException:
        traceback.print_exc()
        os._exit(1)
raise SystemExit(wait_for_child(pid))
