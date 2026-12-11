"""Connect in the parent, fork, and try to connect again in the child.

Usage: connect_after_fork.py <connection parameters JSON file>

The parent's connection is the first use of the connector, so the forked child
cannot use it. The child prints one JSON line with the exception it got from
``connect()``. The parent prints a final JSON line with its PID, the child exit
code, and the result of a query it runs after the child has exited.
"""

from __future__ import annotations

import json
import os
import signal
import sys
import time

import snowflake.connector


CHILD_TIMEOUT_SECONDS = 180


def run_child(parameters: dict) -> int:
    # A parent that crashes cannot kill its child, and a hung child keeps the output pipes open.
    signal.alarm(CHILD_TIMEOUT_SECONDS + 5)
    try:
        snowflake.connector.connect(**parameters)
    except Exception as error:
        print(
            json.dumps({"type": type(error).__name__, "module": type(error).__module__, "message": str(error)}),
            flush=True,
        )
        return 0
    print(json.dumps({"type": None}), flush=True)
    return 1


def wait_for_child(pid: int) -> int:
    deadline = time.monotonic() + CHILD_TIMEOUT_SECONDS
    while time.monotonic() < deadline:
        done, status = os.waitpid(pid, os.WNOHANG)
        if done:
            return os.waitstatus_to_exitcode(status)
        time.sleep(0.05)
    os.kill(pid, signal.SIGKILL)
    os.waitpid(pid, 0)
    return -signal.SIGKILL


def main() -> int:
    with open(sys.argv[1]) as parameters_file:
        parameters = json.load(parameters_file)

    with snowflake.connector.connect(**parameters) as connection, connection.cursor() as cursor:
        before = cursor.execute("SELECT 1").fetchone()[0]

        pid = os.fork()
        if pid == 0:
            os._exit(run_child(parameters))
        child_exit_code = wait_for_child(pid)

        after = cursor.execute("SELECT 2").fetchone()[0]

    print(
        json.dumps({"parent": os.getpid(), "child_exit_code": child_exit_code, "before": before, "after": after}),
        flush=True,
    )
    return 0 if child_exit_code == 0 else 1


if __name__ == "__main__":
    sys.exit(main())
