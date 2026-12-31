"""Write DataFrames to Snowflake table via Parquet stage upload pipeline.

This module is DataFrame-library agnostic. It contains WriteDataFrameConfig
(validated parameters) and WriteDataFrameOperation (pipeline execution).

Dataframe specific functionality is abstracted behind the
DataFrameProvider protocol. The public API lives in
snowflake.connector.pandas_tools.
"""

from __future__ import annotations

import contextlib
import re
import secrets
import string
import sys
import warnings

from collections.abc import Callable, Iterator, Sequence
from pathlib import Path
from tempfile import TemporaryDirectory
from typing import (
    TYPE_CHECKING,
    Any,
    Literal,
    NamedTuple,
    Protocol,
    cast,
    runtime_checkable,
)

from .._common.extras import pandas as pd
from .._common.extras import pyarrow as pa
from .._common.extras import pyarrow_parquet as pq
from ..cursor import SnowflakeCursor
from ..errors import ProgrammingError
from .logging import get_logger
from .snowpark_backcompat_helpers import in_stored_procedure
from .utils import _external_caller_stacklevel


if TYPE_CHECKING:
    from pandas import DataFrame

    if sys.version_info < (3, 13):
        from typing_extensions import CapsuleType
    else:
        from types import CapsuleType

    from ..aio.connection import Connection as AsyncConnection
    from ..connection import Connection

logger = get_logger(__name__)

# Maps user-facing compression name → Snowflake FILE_FORMAT COMPRESSION value.
# Parquet FILE_FORMAT doesn't accept "gzip" directly; "auto" handles it.
# https://docs.snowflake.com/en/sql-reference/sql/copy-into-table#type-parquet
VALID_COMPRESSIONS_MAP: dict[str, str] = {"gzip": "auto", "snappy": "snappy"}

VALID_TABLE_TYPES: set[str] = {"", "temp", "temporary", "transient"}

ALLOWED_ICEBERG_CONFIGS: set[str] = {
    "EXTERNAL_VOLUME",
    "CATALOG",
    "BASE_LOCATION",
    "CATALOG_SYNC",
    "STORAGE_SERIALIZATION_POLICY",
}


# ---------------------------------------------------------------------------
# Module-level utilities (stateless, pure functions)
# ---------------------------------------------------------------------------


def quote_identifier(name: str) -> str:
    """Double-quote a SQL identifier, escaping internal double quotes."""
    return '"' + name.replace('"', '""') + '"'


_UNQUOTED_IDENTIFIER_RE = re.compile(r"^[A-Za-z_][A-Za-z0-9_$]*$")


def sql_column_identifier(col: str, quote_identifiers: bool) -> str:
    """Return the SQL token for a column identifier.

    When quote_identifiers is True, the name is double-quoted with internal
    double quotes escaped. When False, the name must match the unquoted
    identifier grammar (first character a letter or underscore; remaining
    characters letters, digits, underscores, or dollar signs); any other name
    raises ProgrammingError.
    """
    if quote_identifiers:
        return quote_identifier(col)
    if not _UNQUOTED_IDENTIFIER_RE.fullmatch(col):
        raise ProgrammingError(
            msg=f"Column name {col!r} is not a valid unquoted identifier. "
            "Use quote_identifiers=True to allow other names."
        )
    return col


def qualify_name(
    database: str | None,
    schema: str | None,
    name: str,
    quote_identifiers: bool,
) -> str:
    """Build a fully-qualified object name, optionally quoting each part."""
    parts = [p for p in (database, schema, name) if p is not None]
    if quote_identifiers:
        parts = [quote_identifier(p) for p in parts]
    return ".".join(parts)


def escape_path_for_sql(path: str) -> str:
    """Escape backslashes and single quotes for use inside SQL string literals."""
    return path.replace("\\", "\\\\").replace("'", "\\'")


def generate_temp_name(prefix: str) -> str:
    """Generate a random temporary object name."""
    return f"__WRITE_DATAFRAME_{prefix}_{secrets.token_hex(8)}"


#: Session parameter Snowpark reads to decide on scoped temporary objects; on unless set false.
USE_SCOPED_TEMP_OBJECTS_PARAMETER = "PYTHON_SNOWPARK_USE_SCOPED_TEMP_OBJECTS"

_SCOPED_TEMP_NAME_ALPHABET = string.ascii_uppercase + string.digits


def generate_scoped_temp_name(object_type: str) -> str:
    """Generate a name for a SCOPED TEMPORARY object.

    Global Services accepts a scoped temporary object only under Snowpark's naming scheme,
    ``SNOWPARK_TEMP_<TYPE>_<10 alphanumerics>``, as the 3.x connector generates it.
    """
    suffix = "".join(secrets.choice(_SCOPED_TEMP_NAME_ALPHABET) for _ in range(10))
    return f"SNOWPARK_TEMP_{object_type}_{suffix}"


def _parameter_enabled(value: Any, default: bool) -> bool:
    if value is None:
        return default
    if isinstance(value, str):
        return value.strip().lower() not in ("false", "0", "no", "off", "")
    return bool(value)


def _sql_bool(value: bool) -> str:
    """Convert Python bool to SQL TRUE/FALSE literal."""
    return "TRUE" if value else "FALSE"


def _convert_value_to_sql_option(value: str | bool | int | float) -> str:
    """Convert a Python value to a SQL option literal for iceberg config.

    String values are always emitted as one escaped single-quoted literal,
    including values that already start and end with quotes. Backslashes are
    doubled before quotes because Snowflake treats backslash as an escape
    inside single-quoted literals.
    """
    if isinstance(value, str):
        escaped = value.replace("\\", "\\\\").replace("'", "''")
        return f"'{escaped}'"
    return str(value)


# ---------------------------------------------------------------------------
# WriteDataFrameResult
# ---------------------------------------------------------------------------


class WriteDataFrameResult(NamedTuple):
    """Result of a write invocation. Backward-compatible with plain tuple."""

    success: bool
    nchunks: int
    nrows: int
    copy_results: list


# ---------------------------------------------------------------------------
# WriteParquetFileResult
# ---------------------------------------------------------------------------


class WriteParquetFileResult(NamedTuple):
    """Result of writing a single Parquet file."""

    path: Path
    nrows: int


# ---------------------------------------------------------------------------
# WriteDataFrameProvider
# ---------------------------------------------------------------------------


@runtime_checkable
class WriteDataFrameProvider(Protocol):
    """Minimal DataFrame protocol required by the Snowflake WriteDataFrame pipeline.

    Contract:
    * ``columns`` are strings (the provider normalizes non-string labels) and
    stay stable for the lifetime of the provider. Reading them must not
    materialize the data
    * ``write_parquet_files`` yields at least one file, even for an empty
    DataFrame, so an empty Parquet file is still uploaded.
    """

    @property
    def columns(self) -> Sequence[str]:
        """Column names, in output order."""
        ...

    def has_tz_aware_columns(self) -> bool:
        """Return True if any column holds timezone-aware timestamps."""
        ...

    def is_standard_index(self) -> bool:
        """Return True if the DataFrame carries a standard range / non-semantic index.

        Index / row labels will not be written.
        DataFrame libraries without an index concept should return True.
        """
        ...

    def write_parquet_files(
        self,
        directory: Path,
        chunk_size: int | None,
        compression: Literal["gzip", "snappy"],
        **parquet_kwargs: Any,
    ) -> Iterator[WriteParquetFileResult]:
        """Write the DataFrame as one or more Parquet files and yield each one.

        * ``directory`` exists and is empty; every file must be written
        directly inside it with unique names.
        * ``chunk_size`` is the maximum number of rows per file, or ``None``
        / ``0`` when the caller expressed no preference. Providers may
        treat it as a hint if their writer has a better strategy.
        * ``compression`` is the supported Parquet compression ("gzip" or "snappy").
        * ``parquet_kwargs`` are the extra keyword arguments the caller gave
        to the write function, to be forwarded to the library's writer.

        Yield each file as soon as it is complete. The connector uploads a
        yielded file and may delete it before asking for the next one, so a
        provider must not touch a file again after yielding it. Providers
        whose writer produces all files in one call simply yield them after
        their write call returns.
        """
        ...


# ---------------------------------------------------------------------------
# WriteDataFrameConfig
# ---------------------------------------------------------------------------


class WriteDataFrameConfig:
    """Validated, immutable configuration for a DataFrame write invocation.

    All input parameters are normalized and validated at construction time.
    Raises ProgrammingError or ValueError for invalid inputs.
    """

    def __init__(
        self,
        conn: Connection | AsyncConnection,
        df_provider: WriteDataFrameProvider,
        table_name: str,
        *,
        database: str | None = None,
        schema: str | None = None,
        chunk_size: int | None = None,
        compression: Literal["gzip", "snappy"] = "gzip",
        on_error: str = "abort_statement",
        parallel: int = 4,
        quote_identifiers: bool = True,
        infer_schema: bool = False,
        auto_create_table: bool = False,
        overwrite: bool = False,
        table_type: Literal["", "temp", "temporary", "transient"] = "",
        use_logical_type: bool | None = None,
        iceberg_config: dict[str, str] | None = None,
        bulk_upload_chunks: bool = False,
        use_vectorized_scanner: bool = False,
        use_scoped_temp_object: bool | None = None,
        **parquet_kwargs: Any,
    ) -> None:
        self.conn = conn
        self.df_provider = df_provider
        self.table_name = table_name
        self.database = database
        self.schema = schema
        self.chunk_size = chunk_size
        self.compression = compression
        self.on_error = on_error
        self.parallel = parallel
        self.quote_identifiers = quote_identifiers
        self.infer_schema = infer_schema
        self.auto_create_table = auto_create_table
        self.overwrite = overwrite
        self.table_type = table_type
        self.use_logical_type = use_logical_type
        self.iceberg_config = iceberg_config
        self.bulk_upload = bulk_upload_chunks
        self.use_vectorized_scanner = use_vectorized_scanner
        self.use_scoped_temp_object = self._resolve_scoped_temp_object(conn, use_scoped_temp_object)
        self.parquet_kwargs = parquet_kwargs

        self._validate()

    @staticmethod
    def _resolve_scoped_temp_object(conn: Connection | AsyncConnection, requested: bool | None) -> bool:
        """Return whether to use scoped temporary objects: as asked, else by default in a procedure.

        An owner's-rights procedure may not create a plain TEMPORARY stage or file format, and
        Snowpark's ``session.write_pandas`` does not say which kind it wants, so inside a procedure
        the default follows ``PYTHON_SNOWPARK_USE_SCOPED_TEMP_OBJECTS`` as Snowpark's own does.
        """
        if requested is not None:
            return requested
        if not in_stored_procedure():
            return False
        return _parameter_enabled(conn._session_parameters.get(USE_SCOPED_TEMP_OBJECTS_PARAMETER), True)

    # -- Validation ---------------------------------------------------------

    def _validate(self) -> None:
        if self.database is not None and self.schema is None:
            raise ProgrammingError(msg="schema must be provided when database is specified")
        if self.compression not in VALID_COMPRESSIONS_MAP:
            raise ProgrammingError(
                msg=f"Invalid compression: '{self.compression}'. "
                f"Supported values: {', '.join(sorted(VALID_COMPRESSIONS_MAP))}"
            )
        if self.table_type.lower() not in VALID_TABLE_TYPES:
            raise ValueError(
                f"Invalid table_type: '{self.table_type}'. "
                f"Supported values: "
                f"{', '.join(repr(t) for t in sorted(VALID_TABLE_TYPES))}"
            )
        if self.iceberg_config:
            normalized = {k.upper() for k in self.iceberg_config}
            invalid = normalized - ALLOWED_ICEBERG_CONFIGS
            if invalid:
                raise ProgrammingError(
                    msg=f"Invalid iceberg configurations option(s) provided {', '.join(sorted(invalid))}"
                )
        if not self.quote_identifiers:
            for col in self.df_provider.columns:
                sql_column_identifier(col, False)

    # -- Branching properties -----------------------------------------------

    @property
    def needs_inference(self) -> bool:
        return self.auto_create_table or self.overwrite or self.infer_schema

    @property
    def needs_table_creation(self) -> bool:
        return self.auto_create_table or self.overwrite

    @property
    def needs_truncate(self) -> bool:
        return self.overwrite and not self.auto_create_table

    @property
    def needs_swap(self) -> bool:
        return self.overwrite and self.auto_create_table

    @property
    def binary_as_text_false_on_stage(self) -> bool:
        return self.auto_create_table or self.overwrite

    @property
    def binary_as_text_false_on_copy(self) -> bool:
        return self.auto_create_table or self.overwrite or self.infer_schema

    # -- Helpers ------------------------------------------------------------

    def qualify(self, name: str) -> str:
        """Build a fully-qualified name using this config's database/schema."""
        return qualify_name(self.database, self.schema, name, self.quote_identifiers)

    @property
    def temp_object_kind(self) -> str:
        return "SCOPED TEMPORARY" if self.use_scoped_temp_object else "TEMPORARY"

    def temp_object_name(self, object_type: str) -> str:
        """Return a fresh name for the temporary stage or file format write_pandas creates."""
        if self.use_scoped_temp_object:
            return generate_scoped_temp_name(object_type)
        return generate_temp_name(object_type)

    def emit_warnings(self) -> None:
        """Emit user-facing warnings about the input data.

        Called from execute() rather than __init__ so that stacklevel
        correctly points to the caller of the public write function.
        """
        warnings_: list[str] = []
        if self.use_logical_type is not True and self.df_provider.has_tz_aware_columns():
            warnings_.append(
                "DataFrame contains a datetime column with timezone "
                "information. This data may not round-trip correctly unless "
                "use_logical_type=True is set."
            )
        if not self.df_provider.is_standard_index():
            warnings_.append(
                "The DataFrame has a non-standard index which will not be "
                "written. Consider resetting or removing the index before "
                "writing."
            )

        if not warnings_:
            return

        stacklevel = _external_caller_stacklevel()
        for message in warnings_:
            warnings.warn(message, UserWarning, stacklevel=stacklevel)


# ---------------------------------------------------------------------------
# WriteDataFrameMixin
# ---------------------------------------------------------------------------


class WriteDataFrameMixin:
    """Pure SQL-building methods shared by sync and async write pipelines.

    Each SQL-builder returns a dict ready to unpack as ``**kwargs`` into
    ``cursor.execute()`` — keys ``operation``, ``parameters``, and
    ``_force_qmark_paramstyle`` match the canonical cursor API.

    Subclasses must provide ``self._cfg: WriteDataFrameConfig``.
    """

    _cfg: WriteDataFrameConfig

    def _build_create_stage_sql(self, name: str) -> dict[str, Any]:
        cfg = self._cfg
        mapped = VALID_COMPRESSIONS_MAP[cfg.compression]
        fmt_opts = [f"TYPE=PARQUET COMPRESSION={mapped}"]
        if cfg.binary_as_text_false_on_stage:
            fmt_opts.append("BINARY_AS_TEXT=FALSE")
        return {
            "operation": f"CREATE {cfg.temp_object_kind} STAGE IDENTIFIER(?) FILE_FORMAT=({' '.join(fmt_opts)})",
            "parameters": (name,),
            "_force_qmark_paramstyle": True,
        }

    def _build_create_file_format_sql(self, name: str) -> dict[str, Any]:
        cfg = self._cfg
        mapped = VALID_COMPRESSIONS_MAP[cfg.compression]
        parts = [f"CREATE {cfg.temp_object_kind} FILE FORMAT IDENTIFIER(?) TYPE=PARQUET COMPRESSION={mapped}"]
        if cfg.use_logical_type is not None:
            parts.append(f"USE_LOGICAL_TYPE={_sql_bool(cfg.use_logical_type)}")
        return {
            "operation": " ".join(parts),
            "parameters": (name,),
            "_force_qmark_paramstyle": True,
        }

    def _build_copy_into_sql(
        self,
        stage_location: str,
        target_location: str,
        column_type_map: dict[str, str] | None,
    ) -> dict[str, Any]:
        cfg = self._cfg
        target_cols: list[str] = []
        select_exprs: list[str] = []

        for col in cfg.df_provider.columns:
            col_name = sql_column_identifier(col, cfg.quote_identifiers)
            target_cols.append(col_name)

            # `$1:"field"` path syntax does not support IDENTIFIER(?) or ? bindings.
            # quote_identifier() escapes the name; the path stays quoted even when quote_identifiers is False.
            parquet_ref = f"$1:{quote_identifier(col)}"
            if column_type_map and col.upper() in column_type_map:
                parquet_ref += f"::{column_type_map[col.upper()]}"
            select_exprs.append(f"{parquet_ref} AS {col_name}")

        # COPY INTO FROM @stage does not support IDENTIFIER(?) bindings for the stage reference;
        # stage_location is a connector-internal name produced by generate_temp_name().
        escaped_stage = stage_location.replace("'", "\\'")
        compression_mapped = VALID_COMPRESSIONS_MAP[cfg.compression]

        file_format_parts = [f"TYPE=PARQUET COMPRESSION={compression_mapped}"]
        if cfg.binary_as_text_false_on_copy:
            file_format_parts.append("BINARY_AS_TEXT=FALSE")
        if cfg.use_logical_type is not None:
            file_format_parts.append(f"USE_LOGICAL_TYPE={_sql_bool(cfg.use_logical_type)}")
        if cfg.use_vectorized_scanner:
            file_format_parts.append(f"USE_VECTORIZED_SCANNER={_sql_bool(cfg.use_vectorized_scanner)}")

        sql = (
            f"COPY INTO IDENTIFIER(?) ({', '.join(target_cols)}) "
            f"FROM (SELECT {', '.join(select_exprs)} "
            f"FROM '@{escaped_stage}') "
            f"FILE_FORMAT = ({' '.join(file_format_parts)}) "
            f"PURGE=TRUE ON_ERROR=?"
        )
        return {
            "operation": sql,
            "parameters": (target_location, cfg.on_error),
            "_force_qmark_paramstyle": True,
        }

    def _build_drop_object_sql(self, name: str, object_type: str) -> dict[str, Any]:
        # object_type sits in a SQL keyword position (TABLE/STAGE), which cannot be
        # parameter-bound; every call site passes a hardcoded literal, never user input.
        # The object name itself is bound via IDENTIFIER(?).
        return {
            "operation": f"DROP {object_type} IF EXISTS IDENTIFIER(?)",
            "parameters": (name,),
            "_force_qmark_paramstyle": True,
        }

    def _build_put_file_sql(self, stage_location: str, path: Path) -> dict[str, Any]:
        uri = escape_path_for_sql(path.as_posix())
        # PUT does not support IDENTIFIER(?) or ? bindings for stage paths or file URIs.
        # stage_location comes from generate_temp_name(); uri is escaped by escape_path_for_sql().
        return {
            "operation": (
                f"PUT 'file://{uri}' @{stage_location} "
                f"PARALLEL={self._cfg.parallel} AUTO_COMPRESS=FALSE "
                f"SOURCE_COMPRESSION=AUTO_DETECT OVERWRITE=TRUE"
            ),
        }

    def _build_put_directory_sql(self, stage_location: str, directory: str) -> dict[str, Any]:
        uri = escape_path_for_sql(Path(directory).as_posix())
        # PUT does not support IDENTIFIER(?) or ? bindings for stage paths or file URIs.
        # stage_location comes from generate_temp_name(); uri is escaped by escape_path_for_sql().
        return {
            "operation": (
                f"PUT 'file://{uri}/*' @{stage_location} "
                f"PARALLEL={self._cfg.parallel} AUTO_COMPRESS=FALSE "
                f"SOURCE_COMPRESSION=AUTO_DETECT OVERWRITE=TRUE"
            ),
        }

    def _build_infer_column_types_sql(self, stage_location: str, file_format_location: str) -> dict[str, Any]:
        return {
            "operation": "SELECT * FROM TABLE(INFER_SCHEMA(LOCATION => ?, FILE_FORMAT => ?))",
            "parameters": (f"@{stage_location}", file_format_location),
            "_force_qmark_paramstyle": True,
        }

    def _build_create_table_sql(
        self,
        target_location: str,
        column_type_map: dict[str, str] | None,
    ) -> dict[str, Any]:
        cfg = self._cfg
        col_defs = []
        for col in cfg.df_provider.columns:
            col_type = column_type_map.get(col.upper(), "VARIANT") if column_type_map else "VARIANT"
            col_name = sql_column_identifier(col, cfg.quote_identifiers)
            col_defs.append(f"{col_name} {col_type}")

        table_type_clause = cfg.table_type.upper() + " " if cfg.table_type else ""
        iceberg_prefix = "ICEBERG " if cfg.iceberg_config else ""
        iceberg_clause = self._build_iceberg_config_sql() if cfg.iceberg_config else ""

        return {
            "operation": (
                f"CREATE {table_type_clause}{iceberg_prefix}TABLE IF NOT EXISTS "
                f"IDENTIFIER(?) ({', '.join(col_defs)}) {iceberg_clause}"
            ),
            "parameters": (target_location,),
            "_force_qmark_paramstyle": True,
        }

    def _build_truncate_table_sql(self, target_location: str) -> dict[str, Any]:
        return {
            "operation": "TRUNCATE TABLE IF EXISTS IDENTIFIER(?)",
            "parameters": (target_location,),
            "_force_qmark_paramstyle": True,
        }

    def _build_rename_table_sql(self, target_location: str) -> dict[str, Any]:
        original = self._cfg.qualify(self._cfg.table_name)
        return {
            "operation": "ALTER TABLE IDENTIFIER(?) RENAME TO IDENTIFIER(?)",
            "parameters": (target_location, original),
            "_force_qmark_paramstyle": True,
        }

    def _build_iceberg_config_sql(self) -> str:
        cfg = self._cfg
        if not cfg.iceberg_config:
            return ""
        normalized = {
            k.upper(): _convert_value_to_sql_option(v) for k, v in cfg.iceberg_config.items() if v is not None
        }
        return " ".join(f"{k}={v}" for k, v in normalized.items())

    def _resolve_target_table(self) -> str:
        cfg = self._cfg
        if cfg.needs_swap:
            return cfg.qualify(generate_temp_name("TABLE"))
        return cfg.qualify(cfg.table_name)


# ---------------------------------------------------------------------------
# WriteDataFrameOperation
# ---------------------------------------------------------------------------


class WriteDataFrameOperation(WriteDataFrameMixin):
    """Executes the write DataFrame pipeline from a validated config.

    Accepts a single WriteDataFrameConfig.  execute() runs the full pipeline
    without mutating self — all intermediate state is threaded through
    local variables and return values.
    """

    def __init__(self, cfg: WriteDataFrameConfig) -> None:
        self._cfg = cfg

    # -- Main pipeline ---------------------------------------------------

    def execute(self) -> WriteDataFrameResult:
        """Run the full pipeline. Returns a WriteDataFrameResult (named tuple)."""
        cfg = self._cfg
        cfg.emit_warnings()

        # This pipeline runs on the sync connection. ``cfg.conn`` also allows the async one.
        cursor = cast("Connection", cfg.conn).cursor(SnowflakeCursor)
        target_location: str | None = None
        try:
            stage_location = self._create_stage(cursor)
            nchunks, nrows = self._upload_to_stage(cursor, stage_location)

            column_type_map: dict[str, str] | None = None
            if cfg.needs_inference:
                file_format_location = self._create_file_format(cursor)
                column_type_map = self._infer_column_types(cursor, stage_location, file_format_location)

            target_location = self._resolve_target_table()

            if cfg.needs_table_creation:
                self._create_table(cursor, target_location, column_type_map)

            if cfg.needs_truncate:
                self._truncate_table(cursor, target_location)

            copy_results = self._copy_into(cursor, stage_location, target_location, column_type_map)

            if cfg.needs_swap:
                self._swap_tables(cursor, target_location)

        except Exception:
            if cfg.needs_swap and target_location:
                try:
                    self._drop_object(cursor, target_location, "TABLE")
                except Exception:
                    logger.warning(
                        "DataFrame write failed and could not drop temporary "
                        "staging table %s created for overwrite swap — "
                        "it may need to be dropped manually",
                        target_location,
                        exc_info=True,
                    )
            raise
        finally:
            cursor.close()

        success = all(row[1] == "LOADED" for row in copy_results)
        return WriteDataFrameResult(success, nchunks, nrows, copy_results)

    # -- Object lifetime -------------------------------------------------

    def _drop_object(self, cursor: SnowflakeCursor, name: str, object_type: str) -> None:
        cursor.execute(**self._build_drop_object_sql(name, object_type))

    def _create_temp_object(
        self,
        cursor: SnowflakeCursor,
        sql_builder: Callable[[str], dict[str, Any]],
        qualified_name: str,
        bare_name: str,
    ) -> str:
        """Try creating in target schema; fall back to current schema on privilege error."""
        try:
            cursor.execute(**sql_builder(qualified_name))
            return qualified_name
        except ProgrammingError:
            cursor.execute(**sql_builder(bare_name))
            return bare_name

    # -- Stage & upload --------------------------------------------------

    def _create_stage(self, cursor: SnowflakeCursor) -> str:
        cfg = self._cfg
        name = cfg.temp_object_name("STAGE")
        qualified = cfg.qualify(name)
        return self._create_temp_object(cursor, self._build_create_stage_sql, qualified, name)

    def _upload_to_stage(self, cursor: SnowflakeCursor, stage_location: str) -> tuple[int, int]:
        """Write DataFrame to Parquet files and PUT them to stage.

        Returns (nchunks, nrows).
        """
        cfg = self._cfg
        nchunks = 0
        nrows = 0
        with TemporaryDirectory() as tmp_dir:
            files = cfg.df_provider.write_parquet_files(
                Path(tmp_dir), cfg.chunk_size, cfg.compression, **cfg.parquet_kwargs
            )
            for parquet_file in files:
                nchunks += 1
                nrows += parquet_file.nrows

                if not cfg.bulk_upload:
                    self._put_file(cursor, stage_location, parquet_file.path)
                    parquet_file.path.unlink()

            if cfg.bulk_upload:
                self._put_directory(cursor, stage_location, tmp_dir)

        return nchunks, nrows

    def _put_file(self, cursor: SnowflakeCursor, stage_location: str, path: Path) -> None:
        cursor.execute(**self._build_put_file_sql(stage_location, path))

    def _put_directory(self, cursor: SnowflakeCursor, stage_location: str, directory: str) -> None:
        cursor.execute(**self._build_put_directory_sql(stage_location, directory))

    # -- Schema inference ------------------------------------------------

    def _create_file_format(self, cursor: SnowflakeCursor) -> str:
        cfg = self._cfg
        name = cfg.temp_object_name("FILE_FORMAT")
        qualified = cfg.qualify(name)
        return self._create_temp_object(cursor, self._build_create_file_format_sql, qualified, name)

    def _infer_column_types(
        self,
        cursor: SnowflakeCursor,
        stage_location: str,
        file_format_location: str,
    ) -> dict[str, str]:
        """Run INFER_SCHEMA and return {UPPER_COL_NAME: SQL_TYPE} mapping."""
        rows = cursor.execute(**self._build_infer_column_types_sql(stage_location, file_format_location)).fetchall()
        return {row[0].upper(): row[1] for row in rows}

    # -- Table management ------------------------------------------------

    def _create_table(
        self,
        cursor: SnowflakeCursor,
        target_location: str,
        column_type_map: dict[str, str] | None,
    ) -> None:
        cursor.execute(**self._build_create_table_sql(target_location, column_type_map))

    def _truncate_table(self, cursor: SnowflakeCursor, target_location: str) -> None:
        cursor.execute(**self._build_truncate_table_sql(target_location))

    def _swap_tables(self, cursor: SnowflakeCursor, target_location: str) -> None:
        """Replace original table with temp target via DROP + RENAME.

        ALTER TABLE SWAP WITH would be atomic but doesn't work when the
        original table doesn't exist yet or tables are different types
        (TEMPORARY vs permanent).
        """
        original = self._cfg.qualify(self._cfg.table_name)
        self._drop_object(cursor, original, "TABLE")
        cursor.execute(**self._build_rename_table_sql(target_location))

    # -- COPY INTO -------------------------------------------------------

    def _copy_into(
        self,
        cursor: SnowflakeCursor,
        stage_location: str,
        target_location: str,
        column_type_map: dict[str, str] | None,
    ) -> list:
        return cursor.execute(**self._build_copy_into_sql(stage_location, target_location, column_type_map)).fetchall()


# ---------------------------------------------------------------------------
# WritePandasProvider
# ---------------------------------------------------------------------------


class WritePandasProvider:
    """pandas WriteDataFrameProvider."""

    def __init__(self, df: DataFrame) -> None:
        self.df = df

    @property
    def columns(self) -> Sequence[str]:
        return [str(col) for col in self.df.columns]

    def has_tz_aware_columns(self) -> bool:
        return any(hasattr(dtype, "tz") and dtype.tz is not None for dtype in self.df.dtypes)

    def is_standard_index(self) -> bool:
        idx = self.df.index
        return isinstance(idx, pd.RangeIndex) and (idx.start == 0 and idx.step == 1)

    def _iter_chunks(self, chunk_size: int) -> Iterator[tuple[int, DataFrame]]:
        """Yield (index, chunk_df). Empty DataFrame yields (0, empty_df)."""
        df_height = len(self.df)
        if df_height == 0 or chunk_size == 0:
            yield 0, self.df
            return
        for idx, start in enumerate(range(0, df_height, chunk_size)):
            yield idx, self.df.iloc[start : start + chunk_size]

    def write_parquet_files(
        self,
        directory: Path,
        chunk_size: int | None,
        compression: Literal["gzip", "snappy"],
        **parquet_kwargs: Any,
    ) -> Iterator[WriteParquetFileResult]:
        chunk_size = len(self.df) if chunk_size is None else chunk_size
        for idx, chunk in self._iter_chunks(chunk_size):
            path = directory / f"part{idx}.parquet"
            chunk.to_parquet(path=path, compression=compression, **parquet_kwargs)
            yield WriteParquetFileResult(path, len(chunk))


if TYPE_CHECKING:
    _: type[WriteDataFrameProvider] = WritePandasProvider


# ---------------------------------------------------------------------------
# WriteArrowStreamProvider
# ---------------------------------------------------------------------------


@runtime_checkable
class SupportsArrowStream(Protocol):
    def __arrow_c_stream__(self, requested_schema: CapsuleType | None = None) -> CapsuleType: ...


class WriteArrowStreamProvider:
    DEFAULT_ROW_GROUP_SIZE = 1024 * 1024

    def __init__(self, source: SupportsArrowStream) -> None:
        if not callable(getattr(source, "__arrow_c_stream__", None)):
            from snowflake.connector.errors import ProgrammingError

            raise ProgrammingError(
                msg="Expected an object exporting the Arrow PyCapsule stream interface "
                "(__arrow_c_stream__), such as a pyarrow Table or RecordBatchReader, "
                "a pandas or polars DataFrame, a DuckDB relation, or an ADBC reader."
            )

        self.reader = pa.RecordBatchReader.from_stream(source)
        self.schema = self.reader.schema
        self._consumed = False

    @property
    def columns(self) -> Sequence[str]:
        return self.schema.names

    def has_tz_aware_columns(self) -> bool:
        return any(pa.types.is_timestamp(field.type) and (field.type.tz is not None) for field in self.schema)

    @staticmethod
    def is_standard_index() -> bool:
        return True

    def _flush_row_group(
        self,
        writer: pq.ParquetWriter,
        batches: list[pa.RecordBatch],
        row_group_size: int,
    ) -> None:
        if not batches:
            return
        writer.write_table(
            pa.Table.from_batches(batches, schema=self.schema),
            row_group_size=row_group_size,
        )
        batches.clear()

    def _iter_chunk_slices(
        self,
        chunk_size: int | None,
    ) -> Iterator[tuple[pa.RecordBatch, bool]]:
        if not chunk_size:
            for batch in self.reader:
                if batch.num_rows > 0:
                    yield batch, False
            return

        file_rows = 0
        for batch in self.reader:
            offset = 0
            batch_rows = batch.num_rows
            while offset < batch_rows:
                take = min(batch_rows - offset, chunk_size - file_rows)
                slice_ = batch if (take == batch_rows) else batch.slice(offset, take)
                offset += take
                file_rows += take
                file_full = file_rows == chunk_size
                yield slice_, file_full
                if file_full:
                    file_rows = 0

    def _write_parquet_files(
        self,
        directory: Path,
        chunk_size: int | None,
        row_group_size: int,
        writer_kwargs: dict[str, Any],
    ) -> Iterator[WriteParquetFileResult]:
        file_index = 0
        file_rows = 0
        group_batches: list[pa.RecordBatch] = []
        group_rows = 0
        writer: pq.ParquetWriter | None = None
        file_path = directory / "part0.parquet"

        with self.reader, contextlib.ExitStack() as stack:
            for slice_, file_full in self._iter_chunk_slices(chunk_size):
                # lazily open each part file on its first slice so
                # exact chunk_size multiples never create a trailing empty file
                if writer is None:
                    file_path = directory / f"part{file_index}.parquet"
                    writer = stack.enter_context(pq.ParquetWriter(file_path, self.schema, **writer_kwargs))

                group_batches.append(slice_)
                group_rows += slice_.num_rows
                file_rows += slice_.num_rows

                # flush when a chunk fills or
                # flush coalesced small batches up to row_group_size
                if file_full or (group_rows >= row_group_size):
                    self._flush_row_group(writer, group_batches, row_group_size)
                    group_rows = 0

                # close the writer (via stack.close()) before yielding: caller may
                # upload and unlink the file immediately before asking for the next
                if file_full:
                    stack.close()
                    writer = None
                    yield WriteParquetFileResult(file_path, file_rows)
                    file_index += 1
                    file_rows = 0

            # stream with empty batches: produce an empty schema-only parquet
            if (writer is None) and (file_index == 0):
                writer = stack.enter_context(pq.ParquetWriter(file_path, self.schema, **writer_kwargs))

            # flush and yield either a partial trailing file or the empty parquet above;
            # skipped when stream ended on a chunk boundary
            if writer is not None:
                self._flush_row_group(writer, group_batches, row_group_size)
                stack.close()
                yield WriteParquetFileResult(file_path, file_rows)

    def write_parquet_files(
        self,
        directory: Path,
        chunk_size: int | None,
        compression: Literal["gzip", "snappy"],
        **parquet_kwargs: Any,
    ) -> Iterator[WriteParquetFileResult]:
        if self._consumed:
            msg = "Arrow stream has already been consumed"
            raise ValueError(msg)

        if (chunk_size is not None) and (chunk_size < 0):
            msg = "chunk_size must be non-negative"
            raise ValueError(msg)

        row_group_size: int | None = parquet_kwargs.pop("row_group_size", None)
        if row_group_size is None:
            row_group_size = self.DEFAULT_ROW_GROUP_SIZE
        if row_group_size <= 0:
            msg = "row_group_size must be positive"
            raise ValueError(msg)

        self._consumed = True

        return self._write_parquet_files(
            directory=directory,
            chunk_size=chunk_size or None,
            row_group_size=row_group_size,
            writer_kwargs={"compression": compression, **parquet_kwargs},
        )


if TYPE_CHECKING:
    _: type[WriteDataFrameProvider] = WriteArrowStreamProvider
