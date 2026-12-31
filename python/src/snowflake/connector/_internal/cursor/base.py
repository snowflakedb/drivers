"""Shared cursor base mixin for sync and async cursor implementations."""

from __future__ import annotations

import abc
import ctypes
import math
import re
import sys
import uuid
import warnings

from collections.abc import Sequence
from types import FrameType
from typing import TYPE_CHECKING, Any, NoReturn, cast

from ..._common.extras import check_dependency, pandas, pyarrow
from ...constants import SessionParameterName, StatementParameterName
from ...errors import (
    Error,
    ErrorDetails,
    InterfaceError,
    NotSupportedError,
    OperationalError,
    ProgrammingError,
    StructuredErrorHandler,
)
from ..api_client.client_api import core_driver
from ..arrow_context import serialize_parameters
from ..binding_converters import (
    BindingConverterBase,
    ClientSideBindingConverter,
    CsvBindingConverter,
    JsonBindingConverter,
    ParamStyle,
    parse_stage_binding_threshold,
)
from ..config_utils import create_config_setting
from ..decorators import api_telemetry, backward_compatibility, pep249, snowpark_compat
from ..error_kinds import is_stage_binding_disabled
from ..errorcode import ER_CURSOR_IS_CLOSED, ER_FAILED_TO_REWRITE_MULTI_ROW_INSERT, ER_INVALID_VALUE
from ..errorhandler import ErrorHandlerMixin
from ..fork_safety import ForkInvalidatable
from ..protobuf_gen.database_driver_v1_pb2 import BinaryDataPtr, ConfigSetting, QueryBindings, StatementHandle
from ..text_utils import extract_values_clause
from .decorators import requires_open
from .query_result import MultiStatementQueryResultState, QueryResult
from .result_metadata import QueryResultStats, ResultMetadata


if TYPE_CHECKING:
    from ...aio.connection import Connection as AsyncConnection
    from ...connection import Connection
    from .result_metadata import ResultMetadataV2


_UINT32_MAX = 2**32 - 1
_CONNECTOR_PACKAGE = "snowflake.connector"


def _external_caller_stacklevel() -> int:
    """``warnings.warn`` stacklevel of the first frame outside ``snowflake.connector``.

    The number of driver frames between a public method and the user's call varies
    with the decorators wrapped around it, so the level is found by walking the stack.
    """
    level = 1
    frame: FrameType | None = sys._getframe(1)
    while frame is not None:
        module = frame.f_globals.get("__name__") or ""
        if module != _CONNECTOR_PACKAGE and not module.startswith(_CONNECTOR_PACKAGE + "."):
            break
        frame = frame.f_back
        level += 1
    return level


class CursorBaseMixin(ErrorHandlerMixin, ForkInvalidatable):
    """Zero-I/O cursor members shared by sync and async base cursor classes."""

    _BARE_DESC_SQL_RE = re.compile(r"desc(?:ribe)?\s+([\w_]+)\s*;?\s*$", re.IGNORECASE)
    _INSERT_SQL_RE = re.compile(r"^insert\s+into", re.IGNORECASE)
    _COMMENT_SQL_RE = re.compile(r"/\*.*\*/")

    # Set by subclass ``__init__`` before ``super().__init__()``.
    _connection: Connection | AsyncConnection
    _closed: bool
    _messages: list[tuple[type[Error], ErrorDetails]]
    _errorhandler: StructuredErrorHandler
    _arraysize: int
    _query_result: QueryResult
    _rownumber: int
    _multi_statement: MultiStatementQueryResultState | None
    _statement_parameters: dict[str, Any]
    _binding_data: None | bytes

    def __init__(self) -> None:
        self._closed = False
        self._register_for_fork()
        self._messages = []
        self._errorhandler = Error.default_errorhandler

        # -- PEP 249 cursor configuration (persists for cursor lifetime) --
        self._arraysize = 1

        # -- Query result state (replaced on execute, mutated on reset/consume) --
        self._query_result = QueryResult()

        # Cursor navigation position — mutable to avoid allocation per fetchone
        self._rownumber = -1

        # -- Multi-statement navigation (set by _handle_multi_statement_response, cleared on reset) --
        self._multi_statement = None

        # -- Statement parameters (persists until explicitly changed) --
        self._statement_parameters = {}

        # Keep binding data reference to prevent garbage collection while Rust uses it
        self._binding_data = None

    def _invalidate_after_fork(self) -> None:
        self._closed = True
        rs = getattr(self, "_result_set", None)
        if rs is not None:
            rs._handle = None

    def _raise_closed(self) -> NoReturn:
        """Raise the fork error for a cursor inherited through ``fork()``, otherwise the closed error."""
        self._raise_if_inherited_through_fork()
        raise InterfaceError(msg="Cursor is closed.", errno=ER_CURSOR_IS_CLOSED)

    # ------------------------------------------------------------------
    # PEP 249 attributes
    # ------------------------------------------------------------------

    @property
    @pep249
    @api_telemetry
    def description(self) -> list[ResultMetadata] | None:
        """
        Read-only attribute describing the result columns of a query.

        Returns a sequence of 7-item tuples, each containing:
        - name: Column name (str)
        - type_code: Integer type code (int)
        - display_size: Display size in characters (int | None)
        - internal_size: Internal size in characters (int | None)
        - precision: Precision for numeric types (int | None)
        - scale: Scale for numeric types (int | None)
        - null_ok: True if column can contain NULLs (bool | None)

        Returns None if no query has been executed or if the query didn't produce a result set.
        """
        return self._query_result.description

    @property
    @snowpark_compat
    @backward_compatibility
    def _description_internal(self) -> list[ResultMetadataV2] | None:
        """New-format column metadata for the last executed statement.

        Snowpark probes for this attribute and falls back to :attr:`description`
        when it is absent, which loses ``fields`` and ``vector_dimension``.
        """
        return self._query_result.description_v2

    @property
    @snowpark_compat
    def _query_result_format(self) -> str | None:
        """``"arrow"`` or ``"json"`` for the last statement, or None before one
        produced a result set. A format-less response reads as ``"json"``, as it
        does on the legacy connector.

        Snowpark reads this to decide whether results can be fetched as pandas.
        """
        return self._query_result.query_result_format

    @property
    @pep249
    @api_telemetry
    def rowcount(self) -> int | None:
        """
        Read-only attribute specifying the number of rows that the last
        .execute*() produced or affected.

        Returns:
            int: Number of rows affected, or None if not determined
        """
        return self._query_result.rowcount

    @property
    @pep249
    @api_telemetry
    def arraysize(self) -> int:
        """Number of rows to fetch at a time with .fetchmany(). Defaults to 1."""
        return self._arraysize

    @arraysize.setter
    @api_telemetry
    def arraysize(self, value: int) -> None:
        self._arraysize = int(value)

    @property
    @pep249
    @api_telemetry
    def messages(self) -> list[tuple[type[Error], ErrorDetails]]:
        """List of (exception class, exception value) tuples received from the database."""
        return self._messages

    @messages.setter
    @api_telemetry
    def messages(self, value: list[tuple[type[Error], ErrorDetails]]) -> None:
        self._messages = value

    # ------------------------------------------------------------------
    # Execution metadata
    # ------------------------------------------------------------------

    @property
    @api_telemetry
    def query(self) -> str | None:
        """
        Read-only attribute containing the SQL text of the last executed or described query.

        Returns:
            str | None: The SQL query string, or None if no query has been executed or described
        """
        return self._query_result.query

    @property
    @api_telemetry
    def sfqid(self) -> str | None:
        """
        Read-only attribute containing the Snowflake Query ID for the last executed or described query.

        Returns:
            str | None: Snowflake Query ID (UUID format), or None if no query has been executed or described
        """
        return self._query_result.sfqid

    @property
    @api_telemetry
    def request_id(self) -> uuid.UUID | None:
        """
        Read-only attribute containing the client-generated ``requestId`` of the last query submission.

        Returns:
            uuid.UUID | None: Client request id, or None when unavailable.
        """
        value = self._query_result.request_id
        if not value:
            return None
        return uuid.UUID(value)

    @property
    @snowpark_compat
    @backward_compatibility(recommendation="Use the public `request_id` property instead.")
    def _request_id(self) -> uuid.UUID | None:
        return self.request_id

    @property
    @api_telemetry
    def stats(self) -> QueryResultStats:
        """Returns detailed row-level statistics for DML operations."""
        return self._query_result.stats

    @property
    @pep249
    @api_telemetry
    def rownumber(self) -> int | None:
        """The current 0-based index of the cursor in the result set, or ``None`` if indeterminate."""
        return self._rownumber if self._rownumber >= 0 else None

    @property
    @api_telemetry
    def sqlstate(self) -> str | None:
        """The SQLSTATE code of the last executed operation."""
        return self._query_result.sqlstate

    @property
    @api_telemetry
    def multi_statement_parent_sfqid(self) -> str | None:
        """
        Read-only attribute containing the parent Snowflake Query ID for multi-statement queries.

        Returns:
            str | None: Parent query ID for multi-statement, or None for single statements.
        """
        return self._multi_statement.parent_qid if self._multi_statement else None

    @property
    @api_telemetry
    def multi_statement_savedIds(self) -> list[str]:
        """
        Read-only attribute containing child query IDs for multi-statement queries.

        Returns:
            list[str]: List of child query IDs (empty list for single statements).
        """
        return self._multi_statement.child_query_ids if self._multi_statement else []

    @property
    @api_telemetry
    def is_file_transfer(self) -> bool:
        """Whether the last executed command was a PUT or GET file transfer."""
        return self._query_result.is_file_transfer

    def _stage_binding_threshold(self) -> int:
        raw = self._connection._session_parameters[SessionParameterName.CLIENT_STAGE_ARRAY_BINDING_THRESHOLD]
        return parse_stage_binding_threshold(raw)

    def _should_use_csv_binding(self, parameters: Sequence[Any], threshold: int, query: str = "") -> bool:
        """Return whether array bindings should be uploaded as CSV to a stage.

        Stage binding applies only to INSERT statements with multi-row (array)
        bindings whose cell count meets ``CLIENT_STAGE_ARRAY_BINDING_THRESHOLD``.
        The server rejects CSV stage bindings for non-INSERT queries, matching
        the legacy connector's behavior of gating on INSERT.
        Scalar binds always use inline JSON regardless of threshold.

        """
        if not query.lstrip().upper().startswith("INSERT"):
            return False
        if not any(isinstance(value, list) for value in parameters):
            return False
        effective_cells = BindingConverterBase.effective_binding_cells(parameters)
        if effective_cells == 0 or threshold <= 0:
            return False
        return effective_cells >= threshold

    def _build_query_bindings(
        self, parameters: Sequence[Any], query: str = "", *, force_json: bool = False
    ) -> QueryBindings | None:
        """Serialize parameters and build a QueryBindings protobuf message.

        Converts Python parameter values to JSON or CSV, then wraps the result
        in a zero-copy BinaryDataPtr so the Rust core can read the bytes
        directly from Python memory.

        The encoded bytes are stored on ``self._binding_data`` to prevent
        garbage collection while Rust holds the pointer.

        ``force_json`` bypasses stage-binding selection to rebuild inline JSON
        bindings for a retry after the ``SYSTEM$BIND`` stage was rejected.

        Returns:
            QueryBindings with the serialized JSON or CSV, or None if parameters
            serialize to nothing (e.g. empty list).
        """
        threshold = self._stage_binding_threshold()
        use_csv = False if force_json else self._should_use_csv_binding(parameters, threshold, query)

        if use_csv:
            binding_bytes = CsvBindingConverter.serialize_parameters_to_csv(parameters)
            if binding_bytes is None:
                return None
        else:
            json_str, _ = JsonBindingConverter.serialize_parameters(parameters)
            if json_str is None:
                return None
            binding_bytes = json_str.encode("utf-8")

        self._binding_data = binding_bytes
        length = len(binding_bytes)

        ptr_value = ctypes.cast(ctypes.c_char_p(self._binding_data), ctypes.c_void_p).value
        if ptr_value is None:
            raise RuntimeError("Failed to obtain memory pointer for binding data")

        ptr_bytes = ptr_value.to_bytes(8, byteorder="little", signed=False)
        binary_data_ptr = BinaryDataPtr(value=ptr_bytes, length=length)
        if use_csv:
            return QueryBindings(csv=binary_data_ptr)
        return QueryBindings(json=binary_data_ptr)

    def _should_retry_with_inline_json(self, bindings: QueryBindings | None, exc: OperationalError) -> bool:
        """Return whether *exc* should trigger a retry with inline JSON bindings.

        Only a CSV (stage) attempt can hit a stage-binding-disabled error --
        that upload only happens when ``bindings`` selected CSV, so a JSON
        attempt is excluded even though ``is_stage_binding_disabled`` would
        report True for it.
        """
        return bindings is not None and bindings.HasField("csv") and is_stage_binding_disabled(exc)

    def _prepare_query(
        self,
        operation: str,
        parameters: Sequence[Any] | dict[str, Any] | None,
        _force_qmark_paramstyle: bool = False,
    ) -> tuple[str, Sequence[Any] | None]:
        """Prepare query and server-side binding parameters based on paramstyle.

        Args:
            operation: SQL statement
            parameters: Parameters to bind (sequence or dict)
            _force_qmark_paramstyle: If True, treat the call as qmark
                regardless of the connection's configured paramstyle. Used by
                callers (e.g. snowflake.core) that emit ``?`` placeholders
                while connections may default to pyformat.

        Returns:
            Tuple of (query string, server-side binding parameters or None)

        Raises:
            ProgrammingError: If dict parameters used with server-side binding
        """
        match = self._BARE_DESC_SQL_RE.match(operation)
        if match:
            warnings.warn(
                "Bare 'DESC <table>' and 'DESCRIBE <table>' statements are deprecated "
                "and will be removed in a future release; use 'DESC TABLE <table>' instead.",
                DeprecationWarning,
                stacklevel=4,
            )
            operation = f"describe table {match.group(1)}"

        if parameters is None:
            return operation, None

        parameters = serialize_parameters(self._connection, parameters)
        paramstyle = ParamStyle.QMARK if _force_qmark_paramstyle else self._connection.paramstyle

        if paramstyle.is_client_side():
            # format paramstyle only supports positional params (%s), not named params
            if paramstyle == ParamStyle.FORMAT and isinstance(parameters, dict):
                raise ProgrammingError(
                    msg="Dict parameters not supported with format paramstyle. "
                    "Use pyformat paramstyle for named parameters, or use a sequence.",
                    errno=ER_INVALID_VALUE,
                )
            # Client-side binding: interpolate parameters into SQL string
            query = ClientSideBindingConverter.interpolate_query(
                operation,
                parameters,
                interpolate_empty_sequences=self._connection._interpolate_empty_sequences,
            )
            return query, None
        else:
            # Server-side binding: qmark or numeric
            if isinstance(parameters, dict):
                raise ProgrammingError(
                    msg="Named parameters (dict) not supported with qmark/numeric paramstyle. "
                    "Use pyformat paramstyle for named parameters.",
                    errno=ER_INVALID_VALUE,
                )
            return operation, parameters

    def _format_query_for_log(self, query: str) -> str:
        return self._connection._format_query_for_log(query)

    def _prepare_call_proc_statement(self, procname: str, args: Any = None) -> tuple[str, Sequence[Any]]:
        """Validate ``callproc`` arguments and build the CALL statement."""
        if args is None:
            args = ()
        if isinstance(args, (str, bytes)):
            raise TypeError(f"callproc args must be a sequence (e.g. list or tuple), not {type(args).__name__}")
        if not isinstance(args, Sequence):
            raise TypeError(f"callproc args must be a sequence (e.g. list or tuple), not {type(args).__name__}")
        command = f"CALL {procname}({self._connection.paramstyle.placeholders(len(args))})"
        return command, args

    def _set_statement_parameter(self, key: str, value: Any) -> None:
        """Store a statement-level parameter for the next execute."""
        self._statement_parameters[key] = value

    @api_telemetry
    @requires_open
    def set_statement_parameter(self, key: str, value: Any) -> None:
        """Set a sticky statement-level parameter (e.g., MULTI_STATEMENT_COUNT).

        Persists across `execute()` calls on this cursor until explicitly
        changed. For one execute, pass `statement_parameters=` instead.

        This must be called before execute() to take effect.

        Args:
            key: Parameter name (e.g., "MULTI_STATEMENT_COUNT").
            value: Parameter value.

        Raises:
            InterfaceError: If cursor is closed.

        Example:
            cursor.set_statement_parameter("MULTI_STATEMENT_COUNT", 3)
            cursor.execute("SELECT 1; SELECT 2; SELECT 3")
        """
        self._set_statement_parameter(key, value)

    def _build_array_binding_params(
        self,
        operation: str,
        seq_of_parameters: Sequence[Sequence[Any] | dict[str, Any]],
        first_params: Sequence[Any] | dict[str, Any],
    ) -> list[list[Any]]:
        """Validate uniform row widths and transpose rows to column-major bind arrays.

        Used by ``executemany`` server-side array binding (sequence params only;
        dict params are handled by the caller before reaching here).
        """
        # Dict params were handled by the caller; only sequences reach here.
        rows = cast("Sequence[Sequence[Any]]", seq_of_parameters)

        # Error code 251007 (ER_INVALID_VALUE) matches reference driver behavior
        first_len = len(first_params)
        for params in rows:
            if len(params) != first_len:
                raise InterfaceError(
                    msg=f"Bulk data size don't match. expected: {first_len}, got: {len(params)}, command: {operation}",
                    errno=ER_INVALID_VALUE,
                )

        # Transpose from row-major to column-major format
        # Input:  [(row1_col1, row1_col2), (row2_col1, row2_col2), ...]
        # Output: [[row1_col1, row2_col1, ...], [row1_col2, row2_col2, ...]]
        return [[row[col_idx] for row in rows] for col_idx in range(first_len)]

    def _rewrite_multirow_insert(
        self,
        operation: str,
        seq_of_parameters: Sequence[Sequence[Any] | dict[str, Any]],
    ) -> str | None:
        """Rewrite a client-side-bound INSERT into a single multi-row INSERT.

        Used by ``executemany`` for pyformat/format paramstyles so bulk
        inserts issue one HTTP request instead of one per row, mirroring the
        reference connector's rewrite. Returns ``None`` when ``operation`` is
        not a rewritable ``INSERT INTO ... VALUES (...)`` statement (e.g.
        UPDATE, DELETE, MERGE) — callers fall back to per-row execution.
        """
        stripped = operation.strip(" \t\n\r")
        if not self._INSERT_SQL_RE.match(stripped):
            return None

        command_wo_comments = self._COMMENT_SQL_RE.sub("", stripped)
        fmt = extract_values_clause(command_wo_comments)
        if fmt is None:
            raise ProgrammingError(
                msg=(
                    "executemany() failed to rewrite INSERT as multi-row: no VALUES clause found."
                    " Ensure the statement has the form 'INSERT INTO ... VALUES (...)'."
                ),
                errno=ER_FAILED_TO_REWRITE_MULTI_ROW_INSERT,
            )

        values = [
            ClientSideBindingConverter.interpolate_query(fmt, serialize_parameters(self._connection, params))
            for params in seq_of_parameters
        ]
        return stripped.replace(fmt, ",".join(values), 1)

    def _collect_statement_params(
        self,
        *,
        skip_upload_on_content_match: bool,
        num_statements: int | None = None,
        statement_params: dict[str, Any] | None = None,
    ) -> dict[str, Any]:
        """Collect per-call statement parameters for a single execute().

        Merges the caller-supplied ``statement_parameters`` bag (opaque passthrough,
        e.g. ``DATE_INPUT_FORMAT``) with the driver's known per-call fold-ins
        (``num_statements`` → MULTI_STATEMENT_COUNT, ``skip_upload_on_content_match``
        → SKIP_UPLOAD_ON_CONTENT_MATCH). Scoped to one call and never written to
        the cursor's sticky `_statement_parameters`.
        """
        # Seed from the caller's bag, then apply the driver fold-ins on top so
        # they win on a key collision — matches legacy, which spreads
        # ``{**_statement_params, "MULTI_STATEMENT_COUNT": num_statements}``.
        params: dict[str, Any] = dict(statement_params or {})
        if skip_upload_on_content_match:
            params[StatementParameterName.SKIP_UPLOAD_ON_CONTENT_MATCH] = True
        if num_statements is not None:
            params[StatementParameterName.MULTI_STATEMENT_COUNT] = num_statements
        return params

    @staticmethod
    def _query_timeout_seconds(timeout: float | None) -> int | None:
        """Map execute(timeout=...) to the core's per-query timeout.

        ``None``, NaN and values <= 0 send no override. Values at or above the
        protocol maximum, including ``inf``, are clamped to it.
        """
        if timeout is None or not timeout > 0:
            return None
        if timeout >= _UINT32_MAX:
            return _UINT32_MAX
        return math.ceil(timeout)

    @staticmethod
    def _warn_ignored_execute_kwargs(kwargs: dict[str, Any]) -> None:
        # Underscore-prefixed legacy kwargs (e.g. Snowpark's `_dataframe_ast`) arrive on
        # every call from integrations, so only public names warn.
        ignored = sorted(name for name in kwargs if not name.startswith("_"))
        if ignored:
            warnings.warn(
                f"execute() ignored unsupported keyword arguments {ignored}; they have no effect. "
                "Remove them from the call.",
                UserWarning,
                stacklevel=_external_caller_stacklevel(),
            )

    def _build_statement_parameters_options(
        self, statement_parameters: dict[str, Any] | None = None
    ) -> dict[str, ConfigSetting]:
        """Build SetOptions from the cursor's sticky `_statement_parameters`
        merged with per-call `statement_parameters`. Per-call wins on key
        collision and is never persisted on the cursor.
        """
        merged_statement_params = {**self._statement_parameters, **(statement_parameters or {})}
        options: dict[str, ConfigSetting] = {}
        for key, value in merged_statement_params.items():
            try:
                setting = create_config_setting(value)
            except TypeError as err:
                raise ProgrammingError(msg=f"Cannot set parameter '{key}': {err}") from err
            if setting is not None:
                options[key] = setting
        return options

    def _apply_statement_parameters(
        self,
        stmt_handle: StatementHandle,
        statement_parameters: dict[str, Any] | None = None,
    ) -> None:
        """Apply sticky `_statement_parameters` merged with per-call
        `statement_parameters` via SetOptions RPC. Per-call wins on key
        collision and is never persisted on the cursor.
        """
        options = self._build_statement_parameters_options(statement_parameters)
        if not options:
            return
        core_driver.statement_set_options(stmt_handle=stmt_handle, options=options)

    # ------------------------------------------------------------------
    # Cursor state / navigation
    # ------------------------------------------------------------------

    @abc.abstractmethod
    def reset(self, closing: bool = False) -> None:
        """Release result-set resources; implemented by ``SnowflakeCursorBase``."""
        ...

    @api_telemetry
    def is_closed(self) -> bool:
        """
        Check if the cursor is closed.

        Returns:
            bool: True if closed, False otherwise
        """
        return self._closed or self._connection.is_closed()

    @pep249
    @api_telemetry
    def close(self) -> bool | None:
        """Close the cursor now.

        Returns whether the cursor was closed during this call.
        """
        try:
            if self._closed:
                return False
            self.reset(closing=True)
            self._closed = True
            del self._messages[:]
            return True
        except Exception:
            return None

    @pep249
    @api_telemetry
    def scroll(self, value: int, mode: str = "relative") -> None:
        """Scroll the cursor in the result set."""
        raise NotSupportedError("scroll is not supported")

    @pep249
    @api_telemetry
    def setinputsizes(self, sizes: Sequence[Any]) -> None:
        """Not supported."""
        return None

    @pep249
    @api_telemetry
    def setoutputsize(self, size: int, column: int | None = None) -> None:
        """Not supported."""
        return None

    @property
    @pep249
    @api_telemetry
    def lastrowid(self) -> None:
        """Snowflake does not support lastrowid; returns None per PEP 249."""
        return None

    # ------------------------------------------------------------------
    # Session parameter accessors
    # ------------------------------------------------------------------

    @property
    @api_telemetry
    def timestamp_output_format(self) -> str | None:
        """The session's ``TIMESTAMP_OUTPUT_FORMAT`` parameter value."""
        return self._connection._session_parameters._get_string("TIMESTAMP_OUTPUT_FORMAT")

    @property
    @api_telemetry
    def timestamp_ltz_output_format(self) -> str | None:
        """The session's ``TIMESTAMP_LTZ_OUTPUT_FORMAT`` parameter value.

        Falls back to :pyattr:`timestamp_output_format` when not set explicitly.
        """
        return (
            self._connection._session_parameters._get_string("TIMESTAMP_LTZ_OUTPUT_FORMAT")
            or self.timestamp_output_format
        )

    @property
    @api_telemetry
    def timestamp_tz_output_format(self) -> str | None:
        """The session's ``TIMESTAMP_TZ_OUTPUT_FORMAT`` parameter value.

        Falls back to :pyattr:`timestamp_output_format` when not set explicitly.
        """
        return (
            self._connection._session_parameters._get_string("TIMESTAMP_TZ_OUTPUT_FORMAT")
            or self.timestamp_output_format
        )

    @property
    @api_telemetry
    def timestamp_ntz_output_format(self) -> str | None:
        """The session's ``TIMESTAMP_NTZ_OUTPUT_FORMAT`` parameter value.

        Falls back to :pyattr:`timestamp_output_format` when not set explicitly.
        """
        return (
            self._connection._session_parameters._get_string("TIMESTAMP_NTZ_OUTPUT_FORMAT")
            or self.timestamp_output_format
        )

    @property
    @api_telemetry
    def date_output_format(self) -> str | None:
        """The session's ``DATE_OUTPUT_FORMAT`` parameter value."""
        return self._connection._session_parameters._get_string("DATE_OUTPUT_FORMAT")

    @property
    @api_telemetry
    def time_output_format(self) -> str | None:
        """The session's ``TIME_OUTPUT_FORMAT`` parameter value."""
        return self._connection._session_parameters._get_string("TIME_OUTPUT_FORMAT")

    @property
    @api_telemetry
    def timezone(self) -> str | None:
        """The session's ``TIMEZONE`` parameter value."""
        return self._connection._session_parameters._get_string("TIMEZONE")

    @property
    @api_telemetry
    def binary_output_format(self) -> str | None:
        """The session's ``BINARY_OUTPUT_FORMAT`` parameter value (``HEX`` or ``BASE64``)."""
        return self._connection._session_parameters._get_string("BINARY_OUTPUT_FORMAT")

    # ------------------------------------------------------------------
    # Error handling
    # ------------------------------------------------------------------

    @property
    @pep249
    @api_telemetry
    def errorhandler(self) -> StructuredErrorHandler:
        """PEP 249 error handler for this cursor."""
        return self._errorhandler

    @errorhandler.setter
    @api_telemetry
    def errorhandler(self, value: StructuredErrorHandler | None) -> None:
        if value is None:
            raise ProgrammingError("Invalid errorhandler is specified")
        self._errorhandler = value

    def _resolve_force_microsecond_precision(self, override: bool | None) -> bool:
        if override is None:
            return bool(self._connection.force_microsecond_precision)
        return bool(override)

    # ------------------------------------------------------------------
    # Optional dependency checks
    # ------------------------------------------------------------------

    @api_telemetry
    def check_can_use_arrow_resultset(self) -> None:
        check_dependency(pyarrow)

    @api_telemetry
    def check_can_use_pandas(self) -> None:
        check_dependency(pandas)
