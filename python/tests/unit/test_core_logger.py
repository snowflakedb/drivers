"""Tests for round-trip logging via CoreLogger."""

from __future__ import annotations

import inspect
import logging
import threading

from collections.abc import Callable, Iterator
from contextlib import contextmanager
from unittest.mock import patch

import pytest

from snowflake.connector._core import sf_core_python
from snowflake.connector._internal.api_client.client_api import core_driver
from snowflake.connector._internal.logging import get_logger
from snowflake.connector._internal.logging.config import LoggingConfiguration
from snowflake.connector._internal.logging.core_logger import CoreLogger
from snowflake.connector._internal.protobuf_gen.database_driver_v1_pb2 import WrapperIdentity
from snowflake.connector.errors import ProgrammingError


_SEND = "snowflake.connector._internal.logging.core_logger.sf_core_python.log_event"


class TestCoreLogger:
    def test_get_logger_returns_core_logger(self) -> None:
        logger = get_logger("snowflake.connector.test_module")
        assert isinstance(logger, CoreLogger)
        assert logger.name == "snowflake.connector.test_module"

    def test_send_log_event_when_core_available(self) -> None:
        logger = get_logger("snowflake.connector.test_round_trip")
        with patch(_SEND, return_value=0) as send_mock:
            logger.info("round trip %s", "payload")
        send_mock.assert_called_once()
        kwargs = send_mock.call_args.kwargs
        assert kwargs["level"] == 2  # INFO in FFI callback encoding
        assert kwargs["message"] == "round trip payload"
        assert kwargs["logger_name"] == "snowflake.connector.test_round_trip"
        assert kwargs["function"] == "test_send_log_event_when_core_available"

    def test_falls_back_to_stdlib_when_core_unavailable(self, caplog: pytest.LogCaptureFixture) -> None:
        """When the FFI reports the pipeline is down, the record is emitted on
        the stdlib logger and points at the caller — not at CoreLogger internals.
        """
        logger = get_logger("snowflake.connector.test_fallback")
        with caplog.at_level(logging.INFO, logger="snowflake.connector.test_fallback"):
            with patch(_SEND, return_value=1):
                expected_line = inspect.currentframe().f_lineno + 1
                logger.info("early import message")

        matching = [r for r in caplog.records if r.message == "early import message"]
        assert len(matching) == 1
        record = matching[0]
        assert record.filename == "test_core_logger.py"
        assert record.funcName == "test_falls_back_to_stdlib_when_core_unavailable"
        assert record.lineno == expected_line

    def test_respects_python_log_level_before_ffi(self) -> None:
        logger = get_logger("snowflake.connector.test_level_gate")
        py_logger = logging.getLogger("snowflake.connector.test_level_gate")
        py_logger.setLevel(logging.WARNING)
        try:
            with patch(_SEND, return_value=0) as send_mock:
                logger.debug("filtered out")
            send_mock.assert_not_called()
        finally:
            py_logger.setLevel(logging.NOTSET)

    def test_bypasses_pre_filter_when_troubleshooting_enabled(self) -> None:
        """DEBUG is delivered when troubleshooting bypasses the stdlib level gate."""
        logger = get_logger("snowflake.connector.test_troubleshooting_bypass")
        py_logger = logging.getLogger("snowflake.connector.test_troubleshooting_bypass")
        py_logger.setLevel(logging.WARNING)
        prev_instance = LoggingConfiguration._instance
        try:
            LoggingConfiguration._instance = LoggingConfiguration(troubleshooting_enabled=True)
            with patch(_SEND, return_value=0) as send_mock:
                logger.debug("troubleshooting captures this %s", "event")
            send_mock.assert_called_once()
            kwargs = send_mock.call_args.kwargs
            assert kwargs["level"] == 3  # DEBUG in FFI callback encoding
            assert kwargs["message"] == "troubleshooting captures this event"
        finally:
            LoggingConfiguration._instance = prev_instance
            py_logger.setLevel(logging.NOTSET)

    def test_fallback_respects_stdlib_level_when_troubleshooting_enabled(
        self, caplog: pytest.LogCaptureFixture, monkeypatch: pytest.MonkeyPatch
    ) -> None:
        logger_name = "snowflake.connector.test_troubleshooting_fallback_level"
        monkeypatch.setattr(LoggingConfiguration, "_instance", LoggingConfiguration(troubleshooting_enabled=True))
        with caplog.at_level(logging.DEBUG, logger=logger_name), patch(_SEND, return_value=1):
            logging.getLogger(logger_name).setLevel(logging.WARNING)
            logger = get_logger(logger_name)
            logger.debug("suppressed debug fallback")
            logger.warning("delivered warning fallback")
        assert [r.message for r in caplog.records if r.name == logger_name] == ["delivered warning fallback"]

    def test_ffi_failure_does_not_raise(self, caplog: pytest.LogCaptureFixture) -> None:
        logger = get_logger("snowflake.connector.test_ffi_failure")
        with caplog.at_level(logging.INFO, logger="snowflake.connector.test_ffi_failure"):
            with patch(_SEND, side_effect=RuntimeError("ffi down")):
                logger.info("should not raise")
        assert any(r.message == "should not raise" for r in caplog.records)

    def test_bad_format_string_does_not_raise(self) -> None:
        """A mismatched format string / args is a caller bug and must not raise
        into user code; the record is still emitted with the raw args attached.
        """
        logger = get_logger("snowflake.connector.test_bad_format")
        with patch(_SEND, return_value=0) as send_mock:
            logger.info("no placeholder here", "unexpected", 42)
        send_mock.assert_called_once()
        assert send_mock.call_args.kwargs["message"] == "no placeholder here ('unexpected', 42)"


class TestNativeExtensionLogger:
    def test_get_native_extension_logger_wraps_core_logger(self) -> None:
        from snowflake.connector._internal.logging.native_extension_logger import (
            NativeExtensionLogger,
            get_native_extension_logger,
        )

        logger = get_native_extension_logger("snowflake.connector.nanoarrow.test")
        assert isinstance(logger, NativeExtensionLogger)
        assert isinstance(logger._logger, CoreLogger)
        assert logger._logger.name == "snowflake.connector.nanoarrow.test"

    def test_routes_through_core_with_cpp_location(self) -> None:
        from snowflake.connector._internal.logging.native_extension_logger import (
            get_native_extension_logger,
        )

        logger = get_native_extension_logger("snowflake.connector.nanoarrow.round_trip")
        with patch(_SEND, return_value=0) as send_mock:
            logger.log(
                logging.INFO,
                "native %s",
                "payload",
                path_name="arrow_reader.cpp",
                func_name="read_batch",
                line_num=128,
            )
        send_mock.assert_called_once()
        kwargs = send_mock.call_args.kwargs
        assert kwargs["level"] == 2
        assert kwargs["message"] == "native payload"
        assert kwargs["file"] == "arrow_reader.cpp"
        assert kwargs["line"] == 128
        assert kwargs["function"] == "read_batch"
        assert kwargs["logger_name"] == "snowflake.connector.nanoarrow.round_trip"

    def test_falls_back_to_stdlib_with_cpp_location(self, caplog: pytest.LogCaptureFixture) -> None:
        from snowflake.connector._internal.logging.native_extension_logger import (
            get_native_extension_logger,
        )

        logger = get_native_extension_logger("snowflake.connector.nanoarrow.fallback")
        with caplog.at_level(logging.INFO, logger="snowflake.connector.nanoarrow.fallback"):
            with patch(_SEND, return_value=1):
                logger.log(
                    logging.INFO,
                    "early native message",
                    path_name="arrow_reader.cpp",
                    func_name="init",
                    line_num=10,
                )
        matching = [r for r in caplog.records if r.message == "early native message"]
        assert len(matching) == 1
        assert matching[0].filename == "arrow_reader.cpp"
        assert matching[0].funcName == "init"
        assert matching[0].lineno == 10

    def test_respects_python_log_level_before_ffi(self) -> None:
        from snowflake.connector._internal.logging.native_extension_logger import (
            get_native_extension_logger,
        )

        logger = get_native_extension_logger("snowflake.connector.nanoarrow.level_gate")
        py_logger = logging.getLogger("snowflake.connector.nanoarrow.level_gate")
        py_logger.setLevel(logging.WARNING)
        try:
            with patch(_SEND, return_value=0) as send_mock:
                logger.log(
                    logging.DEBUG,
                    "filtered out",
                    path_name="arrow_reader.cpp",
                    func_name="debug_fn",
                    line_num=1,
                )
            send_mock.assert_not_called()
        finally:
            py_logger.setLevel(logging.NOTSET)


class TestLoggerCallbackDispatch:
    def test_wrapper_logger_name_dispatched_to_module_logger(self, caplog: pytest.LogCaptureFixture) -> None:
        from snowflake.connector._internal.api_client import _logger_callback

        with caplog.at_level(logging.INFO):
            _logger_callback(
                2,
                "wrapper originated",
                "cursor.py",
                10,
                "execute",
                "snowflake.connector.cursor._base",
            )
        matching = [r for r in caplog.records if r.message == "wrapper originated"]
        assert len(matching) == 1
        assert matching[0].name == "snowflake.connector.cursor._base"
        assert matching[0].filename == "cursor.py"
        assert matching[0].funcName == "execute"

    def test_empty_logger_name_dispatched_to_sf_core_logger(self, caplog: pytest.LogCaptureFixture) -> None:
        from snowflake.connector._internal.api_client import _logger_callback

        with caplog.at_level(logging.DEBUG, logger="snowflake.connector._core"):
            _logger_callback(
                3,
                "core originated",
                "http_client.rs",
                42,
                "execute_request",
                "",
            )
        matching = [r for r in caplog.records if r.message == "core originated"]
        assert len(matching) == 1
        assert matching[0].name == "snowflake.connector._core"

    def test_level_finer_than_debug_is_delivered_as_debug(self, caplog: pytest.LogCaptureFixture) -> None:
        """Core wire levels 3+ (including legacy TRACE=4) map to stdlib DEBUG."""
        from snowflake.connector._internal.api_client import _logger_callback

        with caplog.at_level(logging.DEBUG, logger="snowflake.connector._core"):
            result = _logger_callback(4, "trace level event", "detail.rs", 1, "trace_fn", "")
        assert result == 0
        matching = [r for r in caplog.records if r.message == "trace level event"]
        assert len(matching) == 1
        assert matching[0].levelno == logging.DEBUG


@contextmanager
def _capture_handler(on_emit: Callable[[logging.LogRecord], None], *logger_names: str) -> Iterator[None]:
    errors: list[BaseException] = []

    def _safe_emit(record: logging.LogRecord) -> None:
        try:
            on_emit(record)
        except BaseException as exc:
            errors.append(exc)

    handler = logging.Handler()
    handler.emit = _safe_emit  # type: ignore[method-assign]
    saved = [(py_logger, py_logger.level) for py_logger in map(logging.getLogger, logger_names)]
    for py_logger, _ in saved:
        py_logger.setLevel(logging.INFO)
        py_logger.addHandler(handler)
    try:
        yield
        assert sf_core_python.flush_logs(5000) is True
        assert errors == []
    finally:
        for py_logger, orig_level in saved:
            py_logger.removeHandler(handler)
            py_logger.setLevel(orig_level)


class TestAsyncLogDelivery:
    @pytest.fixture(autouse=True, scope="class")
    def _ensure_runtime_started(self) -> None:
        core_driver.driver_get_fips_status()

    def test_async_log_delivery_and_flush_logs_preserves_fifo_order(self) -> None:
        logger_name = "snowflake.connector.test_async_fifo"
        seen: list[tuple[str, int]] = []
        with _capture_handler(lambda record: seen.append((record.getMessage(), threading.get_ident())), logger_name):
            for i in range(20):
                get_logger(logger_name).info("async-fifo-%d", i)
        assert [msg for msg, _ in seen] == [f"async-fifo-{i}" for i in range(20)]
        assert all(tid != threading.get_ident() for _, tid in seen)

    def test_recursive_handler_logging_through_core_logger_does_not_loop_or_panic(self) -> None:
        trigger_name = "snowflake.connector.test_repro_recursive_trigger"
        recursive_name = "snowflake.connector.test_repro_recursive_inner"
        received: list[str] = []

        def on_emit(record: logging.LogRecord) -> None:
            received.append(record.getMessage())
            if len(received) < 10:
                get_logger(recursive_name).info("recursive-inner-event")

        with _capture_handler(on_emit, trigger_name, recursive_name):
            get_logger(trigger_name).info("recursive-trigger-event")
        assert received == ["recursive-trigger-event"]

    def test_handler_invoking_call_proto_and_handle_release_does_not_panic(self) -> None:
        db_handle = core_driver.database_new().db_handle
        conn_handle = core_driver.connection_new().conn_handle
        released = False

        def on_emit(_record: logging.LogRecord) -> None:
            nonlocal released
            if not released:
                core_driver.database_release(db_handle)
                released = True

        try:
            with _capture_handler(on_emit, "snowflake.connector._core"):
                for _ in range(2):
                    with pytest.raises(ProgrammingError):
                        core_driver.connection_init(conn_handle, db_handle, WrapperIdentity(driver_name="test_reentry"))
        finally:
            core_driver.connection_release(conn_handle)
            if not released:
                core_driver.database_release(db_handle)
        assert released is True

    def test_reentrant_flush_logs_from_handler_returns_false_without_deadlocking(self) -> None:
        logger_name = "snowflake.connector.test_reentrant_flush"
        inner_flush_results: list[bool] = []
        with _capture_handler(lambda _record: inner_flush_results.append(sf_core_python.flush_logs(None)), logger_name):
            get_logger(logger_name).info("trigger-reentrant-flush")
        assert inner_flush_results == [False]
