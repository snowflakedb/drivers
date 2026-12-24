"""Async write_pandas for snowflake.connector.aio.

The sync write_pandas in snowflake.connector.pandas_tools is unchanged.
This module adds an aio-native write_pandas that runs the full
DDL → PUT → INFER_SCHEMA → COPY INTO pipeline on AsyncConnection /
AsyncSnowflakeCursor.
"""

from __future__ import annotations

from collections.abc import Callable
from pathlib import Path
from tempfile import TemporaryDirectory
from typing import TYPE_CHECKING, Any, Literal, cast

from .._common.extras import pandas, pyarrow, requires_dependency
from .._internal.decorators import api_telemetry
from .._internal.errorhandler import route_exception
from .._internal.logging import get_logger
from .._internal.write_pandas_operation import (
    WriteArrowStreamProvider,
    WriteDataFrameConfig,
    WriteDataFrameMixin,
    WriteDataFrameResult,
    WritePandasProvider,
)
from ..errors import Error, ProgrammingError
from .cursor import SnowflakeCursor as AsyncSnowflakeCursor


if TYPE_CHECKING:
    from pandas import DataFrame

    from .._internal.write_pandas_operation import SupportsArrowStream
    from .connection import Connection

logger = get_logger(__name__)


# ---------------------------------------------------------------------------
# _AsyncWriteDataFrameOperation
# ---------------------------------------------------------------------------


class _AsyncWriteDataFrameOperation(WriteDataFrameMixin):
    """Async-native write pipeline from a validated WriteDataFrameConfig.

    execute() runs the full pipeline without mutating self — all intermediate
    state is threaded through local variables and return values.
    """

    def __init__(self, cfg: WriteDataFrameConfig) -> None:
        self._cfg = cfg

    # -- Object lifetime -----------------------------------------------------

    async def _drop_object(self, cur: AsyncSnowflakeCursor, name: str, object_type: str) -> None:
        await cur.execute(**self._build_drop_object_sql(name, object_type))

    async def _create_temp_object(
        self,
        cur: AsyncSnowflakeCursor,
        sql_builder: Callable[[str], dict[str, Any]],
        qualified_name: str,
        bare_name: str,
    ) -> str:
        """Try creating in target schema; fall back to current schema on privilege error."""
        try:
            await cur.execute(**sql_builder(qualified_name))
            return qualified_name
        except ProgrammingError:
            await cur.execute(**sql_builder(bare_name))
            return bare_name

    # -- Main pipeline -------------------------------------------------------

    async def execute(self) -> WriteDataFrameResult:
        cfg = self._cfg
        cfg.emit_warnings()

        # This pipeline runs on the async connection. ``cfg.conn`` also allows the sync one.
        cur = cast("Connection", cfg.conn).cursor(AsyncSnowflakeCursor)
        target_location: str | None = None
        try:
            stage_location = await self._create_stage(cur)
            nchunks, nrows = await self._upload_to_stage(cur, stage_location)

            column_type_map: dict[str, str] | None = None
            if cfg.needs_inference:
                file_format_location = await self._create_file_format(cur)
                column_type_map = await self._infer_column_types(cur, stage_location, file_format_location)

            target_location = self._resolve_target_table()

            if cfg.needs_table_creation:
                await self._create_table(cur, target_location, column_type_map)

            if cfg.needs_truncate:
                await self._truncate_table(cur, target_location)

            copy_results = await self._copy_into(cur, stage_location, target_location, column_type_map)

            if cfg.needs_swap:
                await self._swap_tables(cur, target_location)

        except Exception:
            if cfg.needs_swap and target_location:
                try:
                    await self._drop_object(cur, target_location, "TABLE")
                except Exception:
                    logger.warning(
                        "async dataframe write failed and could not drop temporary "
                        "staging table %s created for overwrite swap — "
                        "it may need to be dropped manually",
                        target_location,
                    )
            raise
        finally:
            cur.close()

        success = all(row[1] == "LOADED" for row in copy_results)
        return WriteDataFrameResult(success, nchunks, nrows, copy_results)

    # -- Stage & upload ------------------------------------------------------

    async def _create_stage(self, cur: AsyncSnowflakeCursor) -> str:
        cfg = self._cfg
        name = cfg.temp_object_name("STAGE")
        qualified = cfg.qualify(name)
        return await self._create_temp_object(cur, self._build_create_stage_sql, qualified, name)

    async def _upload_to_stage(self, cur: AsyncSnowflakeCursor, stage_location: str) -> tuple[int, int]:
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
                    await self._put_file(cur, stage_location, parquet_file.path)
                    parquet_file.path.unlink()

            if cfg.bulk_upload:
                await self._put_directory(cur, stage_location, tmp_dir)

        return nchunks, nrows

    async def _put_file(self, cur: AsyncSnowflakeCursor, stage_location: str, path: Path) -> None:
        await cur.execute(**self._build_put_file_sql(stage_location, path))

    async def _put_directory(self, cur: AsyncSnowflakeCursor, stage_location: str, directory: str) -> None:
        await cur.execute(**self._build_put_directory_sql(stage_location, directory))

    # -- Schema inference ----------------------------------------------------

    async def _create_file_format(self, cur: AsyncSnowflakeCursor) -> str:
        cfg = self._cfg
        name = cfg.temp_object_name("FILE_FORMAT")
        qualified = cfg.qualify(name)
        return await self._create_temp_object(cur, self._build_create_file_format_sql, qualified, name)

    async def _infer_column_types(
        self,
        cur: AsyncSnowflakeCursor,
        stage_location: str,
        file_format_location: str,
    ) -> dict[str, str]:
        """Run INFER_SCHEMA and return {UPPER_COL_NAME: SQL_TYPE} mapping."""
        await cur.execute(**self._build_infer_column_types_sql(stage_location, file_format_location))
        rows = await cur.fetchall()
        return {row[0].upper(): row[1] for row in rows}

    # -- Table management ----------------------------------------------------

    async def _create_table(
        self,
        cur: AsyncSnowflakeCursor,
        target_location: str,
        column_type_map: dict[str, str] | None,
    ) -> None:
        await cur.execute(**self._build_create_table_sql(target_location, column_type_map))

    async def _truncate_table(self, cur: AsyncSnowflakeCursor, target_location: str) -> None:
        await cur.execute(**self._build_truncate_table_sql(target_location))

    async def _swap_tables(self, cur: AsyncSnowflakeCursor, target_location: str) -> None:
        """Replace original table with temp target via DROP + RENAME.

        ALTER TABLE SWAP WITH would be atomic but doesn't work when the
        original table doesn't exist yet or tables are different types
        (TEMPORARY vs permanent).
        """
        original = self._cfg.qualify(self._cfg.table_name)
        await self._drop_object(cur, original, "TABLE")
        await cur.execute(**self._build_rename_table_sql(target_location))

    # -- COPY INTO -----------------------------------------------------------

    async def _copy_into(
        self,
        cur: AsyncSnowflakeCursor,
        stage_location: str,
        target_location: str,
        column_type_map: dict[str, str] | None,
    ) -> list:
        await cur.execute(**self._build_copy_into_sql(stage_location, target_location, column_type_map))
        return await cur.fetchall()


# ---------------------------------------------------------------------------
# Public async entry point
# ---------------------------------------------------------------------------


@requires_dependency(pandas)
@api_telemetry
async def write_pandas(
    conn: Connection,
    df: DataFrame,
    table_name: str,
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
    **kwargs: Any,
) -> WriteDataFrameResult:
    """Write a pandas DataFrame to a Snowflake table via Parquet stage upload (async).

    Async-native counterpart of :func:`snowflake.connector.pandas_tools.write_pandas`.
    Requires an :class:`~snowflake.connector.aio.Connection`.

    Returns a WriteDataFrameResult named tuple (success, nchunks, nrows, copy_results).
    Backward-compatible with plain tuple unpacking and indexing.

    Note:
        Unlike the sync module, this module does not expose ``pd_writer`` or
        ``make_pd_writer``.  ``DataFrame.to_sql(method=...)`` invokes the method
        callback synchronously and cannot await a coroutine, so an async adapter
        for ``to_sql`` is not possible.  Use ``pd_writer`` from
        :mod:`snowflake.connector.pandas_tools` if you need ``to_sql`` integration.
    """
    try:
        cfg = WriteDataFrameConfig(
            conn,
            WritePandasProvider(df),
            table_name,
            database=database,
            schema=schema,
            chunk_size=chunk_size,
            compression=compression,
            on_error=on_error,
            parallel=parallel,
            quote_identifiers=quote_identifiers,
            infer_schema=infer_schema,
            auto_create_table=auto_create_table,
            overwrite=overwrite,
            table_type=table_type,
            use_logical_type=use_logical_type,
            iceberg_config=iceberg_config,
            bulk_upload_chunks=bulk_upload_chunks,
            use_vectorized_scanner=use_vectorized_scanner,
            use_scoped_temp_object=use_scoped_temp_object,
            **kwargs,
        )
        return await _AsyncWriteDataFrameOperation(cfg).execute()
    except Error as exc:
        route_exception(conn, None, exc)


@requires_dependency(pyarrow)
@api_telemetry
async def write_arrow(
    conn: Connection,
    df: SupportsArrowStream,
    table_name: str,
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
    **kwargs: Any,
) -> WriteDataFrameResult:
    """Write an Arrow stream to a Snowflake table via Parquet stage upload (async).

    Async-native counterpart of :func:`snowflake.connector.pandas_tools.write_arrow`.
    Requires an :class:`~snowflake.connector.aio.Connection`.

    Returns a WriteDataFrameResult named tuple (success, nchunks, nrows, copy_results).
    Backward-compatible with plain tuple unpacking and indexing.
    """
    try:
        cfg = WriteDataFrameConfig(
            conn,
            WriteArrowStreamProvider(source=df),
            table_name,
            database=database,
            schema=schema,
            chunk_size=chunk_size,
            compression=compression,
            on_error=on_error,
            parallel=parallel,
            quote_identifiers=quote_identifiers,
            infer_schema=infer_schema,
            auto_create_table=auto_create_table,
            overwrite=overwrite,
            table_type=table_type,
            use_logical_type=use_logical_type,
            iceberg_config=iceberg_config,
            bulk_upload_chunks=bulk_upload_chunks,
            use_vectorized_scanner=use_vectorized_scanner,
            use_scoped_temp_object=use_scoped_temp_object,
            **kwargs,
        )
        return await _AsyncWriteDataFrameOperation(cfg).execute()
    except Error as exc:
        route_exception(conn, None, exc)
