from __future__ import annotations

from collections.abc import Sequence
from typing import TYPE_CHECKING, cast

from snowflake.connector._core import sf_core_python
from snowflake.connector.errors import InternalError

from .._common.extras import pyarrow
from ..constants import (
    DATE,
    FIXED,
    INTERVAL_DAY_TIME,
    INTERVAL_YEAR_MONTH,
    TIME,
    TIMESTAMP_LTZ,
    TIMESTAMP_NTZ,
    TIMESTAMP_TZ,
)
from .arrow_context import ArrowConverterContext
from .arrow_stream_iterator import ArrowStreamIterator as CythonArrowStreamIterator
from .arrow_stream_iterator import ArrowStreamTableIterator as CythonArrowStreamTableIterator
from .native_blocking import offload_row_iterator, offload_table_iterator, run_native_blocking


if TYPE_CHECKING:
    from pyarrow import Schema, Table

    from .arrow import ArrowRowIterator, ArrowTableIterator
    from .cursor.result_metadata import ResultMetadata
    from .protobuf_gen.database_driver_v1_pb2 import ResultSetHandle


_EMPTY_RESULT_ARROW_TYPES = {
    FIXED: lambda: pyarrow.int64(),
    TIMESTAMP_LTZ: lambda: pyarrow.timestamp("ns"),
    TIMESTAMP_TZ: lambda: pyarrow.timestamp("ns"),
    TIMESTAMP_NTZ: lambda: pyarrow.timestamp("ns"),
    DATE: lambda: pyarrow.date64(),
    TIME: lambda: pyarrow.time64("ns"),
    INTERVAL_YEAR_MONTH: lambda: pyarrow.int64(),
    INTERVAL_DAY_TIME: lambda: pyarrow.int64(),
}


def _missing_native_class(name: str) -> InternalError:
    return InternalError(
        msg=f"sf_core_python.{name} is unavailable; rebuild with --features native-arrow / SF_NATIVE_ARROW=1",
    )


def release_arrow_stream(stream_ptr: int | None) -> None:
    """Release an ArrowArrayStream pointer to prevent memory leaks.

    Works by creating a throwaway ArrowStreamIterator whose C++ destructor
    calls ``stream->release(stream)`` when it goes out of scope.  This is
    indirect — the C++ from_stream() factory also reads the schema — but it
    is the only release path currently exposed to Python.

    If the stream is in a bad state (already released, corrupt), the
    ArrowStreamIterator constructor will fail.  We catch that to avoid
    propagating errors into callers that are doing best-effort cleanup
    (e.g. from_prepare_result cleanup).
    """
    if not stream_ptr:
        return
    try:
        _ = CythonArrowStreamIterator(stream_ptr, ArrowConverterContext())
    except Exception:
        pass


def create_row_iterator(
    stream_ptr: int,
    *,
    context: ArrowConverterContext,
    use_dict_result: bool = False,
    use_numpy: bool = False,
    use_core_arrow: bool = False,
) -> ArrowRowIterator:
    """Build a sync row iterator that yields one row at a time.

    When ``use_core_arrow`` is true and ``sf_core_python`` is built with the
    ``native-arrow`` feature, returns the PyO3 ``ArrowStreamIterator`` directly.
    Otherwise uses the Cython nanoarrow iterator.
    """
    if use_core_arrow and sf_core_python.native_arrow_enabled():
        # Class is only exported when built with ``native-arrow``; stub_gen
        # emits ``#[pyfunction]``s only, so do not attribute-access it on the stub.
        iterator_cls = getattr(sf_core_python, "ArrowStreamIterator", None)
        if iterator_cls is None:
            release_arrow_stream(stream_ptr)
            raise _missing_native_class("ArrowStreamIterator")
        return offload_row_iterator(
            cast(
                "ArrowRowIterator",
                run_native_blocking(
                    iterator_cls,
                    stream_ptr,
                    session_timezone=context.timezone,
                    use_dict_result=use_dict_result,
                    use_numpy=use_numpy,
                ),
            )
        )
    return offload_row_iterator(
        CythonArrowStreamIterator(
            stream_ptr,
            context,
            use_dict_result=use_dict_result,
            use_numpy=use_numpy,
        )
    )


def create_row_iterator_from_result_set(
    result_set_handle: ResultSetHandle,
    *,
    context: ArrowConverterContext,
    use_dict_result: bool = False,
    use_numpy: bool = False,
) -> ArrowRowIterator:
    iterator_cls = getattr(sf_core_python, "ArrowStreamIterator", None)
    if iterator_cls is None:
        raise _missing_native_class("ArrowStreamIterator")
    return offload_row_iterator(
        cast(
            "ArrowRowIterator",
            run_native_blocking(
                iterator_cls.from_result_set,
                result_set_handle.id,
                result_set_handle.magic,
                session_timezone=context.timezone,
                use_dict_result=use_dict_result,
                use_numpy=use_numpy,
            ),
        )
    )


def create_table_iterator_from_result_set(
    result_set_handle: ResultSetHandle,
    *,
    context: ArrowConverterContext,
    number_to_decimal: bool = False,
    force_microsecond_precision: bool = False,
) -> ArrowTableIterator:
    iterator_cls = getattr(sf_core_python, "ArrowStreamTableIterator", None)
    if iterator_cls is None:
        raise _missing_native_class("ArrowStreamTableIterator")
    return offload_table_iterator(
        cast(
            "ArrowTableIterator",
            run_native_blocking(
                iterator_cls.from_result_set,
                result_set_handle.id,
                result_set_handle.magic,
                session_timezone=context.timezone,
                number_to_decimal=number_to_decimal,
                force_microsecond_precision=force_microsecond_precision,
            ),
        )
    )


def create_table_iterator(
    stream_ptr: int,
    *,
    context: ArrowConverterContext,
    number_to_decimal: bool = False,
    force_microsecond_precision: bool = False,
    use_core_arrow: bool = False,
) -> ArrowTableIterator:
    """Build a table iterator that yields one RecordBatch at a time.

    When ``use_core_arrow`` is true and ``sf_core_python`` is built with the
    ``native-arrow`` feature, returns the PyO3 ``ArrowStreamTableIterator``.
    Otherwise uses the Cython nanoarrow iterator.
    """
    if use_core_arrow and sf_core_python.native_arrow_enabled():
        # Class is only exported when built with ``native-arrow``; stub_gen
        # emits ``#[pyfunction]``s only, so do not attribute-access it on the stub.
        iterator_cls = getattr(sf_core_python, "ArrowStreamTableIterator", None)
        if iterator_cls is None:
            release_arrow_stream(stream_ptr)
            raise _missing_native_class("ArrowStreamTableIterator")
        return offload_table_iterator(
            cast(
                "ArrowTableIterator",
                run_native_blocking(
                    iterator_cls,
                    stream_ptr,
                    session_timezone=context.timezone,
                    number_to_decimal=number_to_decimal,
                    force_microsecond_precision=force_microsecond_precision,
                ),
            )
        )
    return offload_table_iterator(
        CythonArrowStreamTableIterator(
            stream_ptr,
            context,
            number_to_decimal=number_to_decimal,
            force_microsecond_precision=force_microsecond_precision,
        )
    )


def normalize_empty_schema(
    schema: Schema,
    description: Sequence[ResultMetadata],
) -> Schema:
    """Rewrite an empty result's Arrow schema to the types snowflake-connector-python uses.

    With zero rows, sf-core may choose a narrower integer type (e.g. int8) for
    NUMBER columns, TIMESTAMP_LTZ / TIMESTAMP_TZ columns carry the session
    time zone, and DATE / TIME use narrower types. The old driver built an empty
    table from column metadata alone, exposing every FIXED and INTERVAL column as
    int64, every timestamp column as a naive ``timestamp[ns]``, DATE as date64
    and TIME as time64[ns], so ``to_pandas()`` yields ``datetime64[ns]``.
    """
    new_fields = []
    changed = False
    for field, metadata in zip(schema, description, strict=False):
        make_legacy_type = _EMPTY_RESULT_ARROW_TYPES.get(metadata.type_code)
        legacy_type = make_legacy_type() if make_legacy_type is not None else None
        if legacy_type is not None and field.type != legacy_type:
            new_fields.append(field.with_type(legacy_type))
            changed = True
        else:
            new_fields.append(field)
    return pyarrow.schema(new_fields) if changed else schema


def collect_arrow_table(
    table_iterator: ArrowTableIterator,
    columns_metadata: Sequence[ResultMetadata] | None = None,
    force_return_table: bool = False,
) -> Table | None:
    """Collect all RecordBatches from *table_iterator* into a single Arrow Table.

    When *force_return_table* is ``True`` an empty result set produces a
    properly-typed empty table.  When ``False`` (the default), an empty result
    set returns ``None``.

    When *columns_metadata* is provided the empty-table schema is normalized via
    :func:`normalize_empty_schema`.
    """
    batches = list(table_iterator)
    if batches:
        return pyarrow.Table.from_batches(batches)

    if not force_return_table:
        return None

    schema = table_iterator.get_converted_schema()
    if columns_metadata:
        schema = normalize_empty_schema(schema, columns_metadata)
    return schema.empty_table()
