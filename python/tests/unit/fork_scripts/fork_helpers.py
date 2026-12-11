"""Helpers shared by the scripts in this directory.

Importing this module does not import ``snowflake.connector``, so a script can
measure import-time state.
"""

from __future__ import annotations

import os
import signal
import time

from collections.abc import Callable


def tokio_workers() -> int:
    count = 0
    for tid in os.listdir("/proc/self/task"):
        try:
            with open(f"/proc/self/task/{tid}/comm") as comm:
                if comm.read().strip() == "tokio-rt-worker":
                    count += 1
        except FileNotFoundError:
            pass
    return count


def settled_tokio_workers(timeout: float = 10, stable_for: float = 0.5) -> int:
    deadline = time.monotonic() + timeout
    last, since = tokio_workers(), time.monotonic()
    while time.monotonic() < deadline:
        time.sleep(0.05)
        current = tokio_workers()
        if current != last:
            last, since = current, time.monotonic()
        elif last > 0 and time.monotonic() - since >= stable_for:
            break
    return last


async def async_core_call() -> None:
    from snowflake.connector._internal.api_client.client_api import async_core_driver

    response = await async_core_driver.database_new()
    await async_core_driver.database_release(response.db_handle)


def wait_for_child(pid: int, timeout: float = 30) -> int:
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        done, status = os.waitpid(pid, os.WNOHANG)
        if done:
            return os.waitstatus_to_exitcode(status)
        time.sleep(0.1)
    os.kill(pid, signal.SIGKILL)
    os.waitpid(pid, 0)
    raise SystemExit("child hung")


def fork_and_run(child_main: Callable[[], None], timeout: float = 30) -> int:
    pid = os.fork()
    if pid == 0:
        try:
            child_main()
        finally:
            os._exit(0)
    return wait_for_child(pid, timeout)
