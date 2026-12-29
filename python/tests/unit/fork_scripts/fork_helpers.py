"""Helpers shared by the scripts in this directory.

Importing this module does not import ``snowflake.connector``, so a script can
measure import-time state.
"""

from __future__ import annotations

import logging
import os
import signal
import sys
import threading
import time
import traceback

from collections.abc import Callable


def named_threads(name: str) -> int:
    count = 0
    for tid in os.listdir("/proc/self/task"):
        try:
            with open(f"/proc/self/task/{tid}/comm") as comm:
                if comm.read().strip() == name:
                    count += 1
        except FileNotFoundError:
            pass
    return count


def tokio_workers() -> int:
    return named_threads("tokio-rt-worker")


def assert_no_threads(*names: str) -> None:
    if os.path.isdir("/proc/self/task"):
        for name in names:
            count = named_threads(name)
            assert count == 0, f"unexpected {name} threads: {count}"


def capture_logs(logger_name: str) -> tuple[list[tuple[int, str, int]], logging.Handler]:
    records: list[tuple[int, str, int]] = []
    handler = logging.Handler()
    handler.emit = lambda record: records.append((record.levelno, record.getMessage(), threading.get_ident()))  # type: ignore[method-assign]
    py_logger = logging.getLogger(logger_name)
    py_logger.setLevel(logging.INFO)
    py_logger.addHandler(handler)
    return records, handler


def assert_info_log(logger_name: str, message: str, *, on_caller_thread: bool, flush: bool = True) -> None:
    from snowflake.connector._core import sf_core_python
    from snowflake.connector._internal.logging import get_logger

    records, handler = capture_logs(logger_name)
    try:
        get_logger(logger_name).info(message)
        if flush and not on_caller_thread:
            assert sf_core_python.flush_logs(5000) is True
        assert [(level, msg) for level, msg, _ in records] == [(logging.INFO, message)], records
        assert (records[0][2] == threading.get_ident()) is on_caller_thread, records
        if flush and on_caller_thread:
            assert sf_core_python.flush_logs(5000) is True
    finally:
        logging.getLogger(logger_name).removeHandler(handler)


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


def fork_and_run(child_main: Callable[[], None], timeout: float = 30, *, run_atexit: bool = False) -> int:
    pid = os.fork()
    if pid == 0:
        try:
            child_main()
        except BaseException:
            traceback.print_exc()
            os._exit(1)
        if run_atexit:
            sys.exit(0)
        os._exit(0)
    return wait_for_child(pid, timeout)
