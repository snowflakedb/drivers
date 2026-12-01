"""Make the first core calls from 16 threads at once, half sync and half async."""

from __future__ import annotations

import asyncio
import threading

from fork_helpers import async_core_call

from snowflake.connector._internal.api_client.client_api import core_driver


THREAD_COUNT = 16

barrier = threading.Barrier(THREAD_COUNT)
errors: list[str] = []


def worker(index: int) -> None:
    try:
        barrier.wait()
        if index % 2 == 0:
            core_driver.driver_get_fips_status()
        else:
            asyncio.run(async_core_call())
    except BaseException as exc:
        errors.append(repr(exc))


threads = [threading.Thread(target=worker, args=(i,)) for i in range(THREAD_COUNT)]
for thread in threads:
    thread.start()
for thread in threads:
    thread.join(timeout=30)
assert not any(thread.is_alive() for thread in threads), "concurrent first core calls deadlocked"
assert not errors, errors
print("ok")
