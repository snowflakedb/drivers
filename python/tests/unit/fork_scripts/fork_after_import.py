"""Fork after importing the connector and make an async core call in the child."""

from __future__ import annotations

import asyncio
import os
import traceback

from fork_helpers import async_core_call, wait_for_child

import snowflake.connector  # noqa: F401


pid = os.fork()
if pid == 0:
    try:
        asyncio.run(async_core_call())
        os._exit(0)
    except BaseException:
        traceback.print_exc()
        os._exit(1)
raise SystemExit(wait_for_child(pid))
