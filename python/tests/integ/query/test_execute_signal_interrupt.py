"""An exception raised by a signal handler during ``cursor.execute()`` reaches the caller.

WireMock acknowledges the login and holds the query response for minutes, so the
statement is still in flight when the signal arrives. A helper thread sends the
signal only after WireMock has received the query request, so ``execute()`` is
known to be blocked inside the core.
"""

from __future__ import annotations

import os
import signal
import sys
import threading
import time

from contextlib import closing

import pytest


if sys.platform == "win32":
    pytest.skip("POSIX signals", allow_module_level=True)

_INTERRUPT_DEADLINE_SECONDS = 10.0


class SoftTimeLimit(Exception):
    pass


def _raise_soft_time_limit(signum, frame):
    raise SoftTimeLimit()


_SIGNAL_CASES = [
    pytest.param(signal.SIGALRM, _raise_soft_time_limit, SoftTimeLimit, id="raising-sigalrm-handler"),
    pytest.param(signal.SIGINT, signal.default_int_handler, KeyboardInterrupt, id="sigint-keyboard-interrupt"),
]


def _signal_once_query_is_in_flight(wiremock, signum: int) -> threading.Thread:
    def send() -> None:
        wiremock.wait_for_requests("/queries/v1/query-request.*", min_count=1, timeout=15.0)
        os.kill(os.getpid(), signum)

    sender = threading.Thread(target=send, daemon=True)
    sender.start()
    return sender


@pytest.mark.skip_reference(reason="Reference driver waits in Python and needs no core-side signal polling")
@pytest.mark.parametrize("signum,handler,expected", _SIGNAL_CASES)
def test_signal_handler_exception_interrupts_execute_and_aborts_query(
    int_test_connection_factory, wiremock, signum, handler, expected
):
    """The handler's exception is raised promptly and the running query is aborted server-side."""
    wiremock.add_mapping("auth/login_success_jwt.json")
    wiremock.add_mapping("query/query_hanging.json")
    wiremock.add_mapping("query/abort_request_success.json")

    previous_handler = signal.signal(signum, handler)
    try:
        # closing() rather than the connection's own context manager, whose
        # exit runs COMMIT and would hang on the held query response.
        with closing(int_test_connection_factory(server_url=wiremock.http_url())) as conn, conn.cursor() as cursor:
            sender = _signal_once_query_is_in_flight(wiremock, signum)
            started = time.monotonic()
            with pytest.raises(expected):
                cursor.execute("SELECT SYSTEM$WAIT(300)")
            elapsed = time.monotonic() - started
            sender.join(timeout=5.0)
            assert not sender.is_alive()
            assert elapsed < _INTERRUPT_DEADLINE_SECONDS
            assert len(wiremock.wait_for_requests("/queries/v1/abort-request", min_count=1, timeout=5.0)) >= 1
    finally:
        signal.signal(signum, previous_handler)


@pytest.mark.skip_reference(reason="Reference driver waits in Python and needs no core-side signal polling")
def test_signal_handler_may_call_the_connector(int_test_connection_factory, wiremock):
    """A handler that re-enters the driver runs outside the core's runtime context."""
    wiremock.add_mapping("auth/login_success_jwt.json")
    wiremock.add_mapping("query/query_hanging.json")
    wiremock.add_mapping("query/abort_request_success.json")
    wiremock.add_mapping("session/logout_success.json")

    with closing(int_test_connection_factory(server_url=wiremock.http_url())) as conn, conn.cursor() as cursor:

        def close_connection(signum, frame):
            conn.close()
            raise SoftTimeLimit()

        previous_handler = signal.signal(signal.SIGALRM, close_connection)
        try:
            sender = _signal_once_query_is_in_flight(wiremock, signal.SIGALRM)
            with pytest.raises(SoftTimeLimit):
                cursor.execute("SELECT SYSTEM$WAIT(300)")
            sender.join(timeout=5.0)
        finally:
            signal.signal(signal.SIGALRM, previous_handler)
