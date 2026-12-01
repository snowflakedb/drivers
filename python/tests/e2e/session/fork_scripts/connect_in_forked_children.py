"""Import the connector, fork twice, and run a query on a new connection in each child.

Usage: connect_in_forked_children.py <connection parameters JSON file>

The parent never connects, so it never uses the connector before forking.
Each child prints one JSON line with its PID and the query result. The parent
prints a final JSON line with its PID and the child exit codes.
"""

from __future__ import annotations

import json
import os
import signal
import sys
import time
import traceback

import snowflake.connector


QUERY = r"SELECT 'I\'m a fork'"
CHILD_COUNT = 2
CHILD_TIMEOUT_SECONDS = 180


def run_child(parameters: dict) -> int:
    # A parent that crashes cannot kill its children, and a hung child keeps the output pipes open.
    signal.alarm(CHILD_TIMEOUT_SECONDS + 5)
    try:
        with snowflake.connector.connect(**parameters) as connection, connection.cursor() as cursor:
            value = cursor.execute(QUERY).fetchone()[0]
        print(json.dumps({"pid": os.getpid(), "value": value}), flush=True)
    except BaseException:
        traceback.print_exc()
        return 1
    return 0


def wait_for_children(pids: list[int]) -> list[int]:
    deadline = time.monotonic() + CHILD_TIMEOUT_SECONDS
    exit_codes: dict[int, int] = {}
    while len(exit_codes) < len(pids) and time.monotonic() < deadline:
        for pid in pids:
            if pid in exit_codes:
                continue
            done, status = os.waitpid(pid, os.WNOHANG)
            if done:
                exit_codes[pid] = os.waitstatus_to_exitcode(status)
        time.sleep(0.05)
    for pid in pids:
        if pid not in exit_codes:
            os.kill(pid, signal.SIGKILL)
            os.waitpid(pid, 0)
            exit_codes[pid] = -signal.SIGKILL
    return [exit_codes[pid] for pid in pids]


def main() -> int:
    with open(sys.argv[1]) as parameters_file:
        parameters = json.load(parameters_file)

    pids = []
    for _ in range(CHILD_COUNT):
        pid = os.fork()
        if pid == 0:
            os._exit(run_child(parameters))
        pids.append(pid)

    exit_codes = wait_for_children(pids)
    print(json.dumps({"parent": os.getpid(), "exit_codes": exit_codes}), flush=True)
    return 0 if all(code == 0 for code in exit_codes) else 1


if __name__ == "__main__":
    sys.exit(main())
