"""Import the connector, fork, and have each child grow its heap and connect to a local HTTP listener.

Usage: fork_stress_local_listener.py <listener port>

The parent never calls into the connector after import. Each child prints one
JSON line with its PID and whether ``connect()`` raised. The parent prints a
final JSON line with its PID and the child exit codes once it has outlived the
children.

A parent that built the core runtime before forking makes these children hang
in ``connect()``, and the parent can die with SIGSEGV on a core thread.
"""

from __future__ import annotations

import faulthandler
import json
import os
import signal
import sys
import time
import traceback

import snowflake.connector


CHILD_COUNT = 2
CHILD_TIMEOUT_SECONDS = 30
HEAP_GROWTH_OBJECTS = 300_000
PARENT_GRACE_SECONDS = 3


def run_child(port: int) -> int:
    # A parent that crashes cannot kill its children, and a hung child keeps the output pipes open.
    signal.alarm(CHILD_TIMEOUT_SECONDS + 5)
    try:
        junk = [bytes(1000) for _ in range(HEAP_GROWTH_OBJECTS)]
        try:
            snowflake.connector.connect(
                account="xy12345",
                user="nobody",
                password="x",
                login_timeout=5,
                host="127.0.0.1",
                port=port,
                protocol="http",
            )
            outcome = "connected"
        except Exception:
            outcome = "raised"
        print(json.dumps({"pid": os.getpid(), "outcome": outcome, "heap_objects": len(junk)}), flush=True)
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
    faulthandler.enable()
    port = int(sys.argv[1])

    pids = []
    for _ in range(CHILD_COUNT):
        pid = os.fork()
        if pid == 0:
            os._exit(run_child(port))
        pids.append(pid)

    exit_codes = wait_for_children(pids)
    time.sleep(PARENT_GRACE_SECONDS)
    print(json.dumps({"parent": os.getpid(), "exit_codes": exit_codes}), flush=True)
    return 0 if all(code == 0 for code in exit_codes) else 1


if __name__ == "__main__":
    sys.exit(main())
