"""Reference-count leak regression tests for Arrow row converters."""

from __future__ import annotations

import ctypes
import datetime
import gc
import sys

import pytest

from snowflake.connector._internal.arrow_context import ArrowConverterContext
from snowflake.connector._internal.arrow_stream_utils import create_row_iterator
from tests.compatibility import native_arrow_enabled
from tests.helpers.arrow_stream import ArrowArrayStream


pa = pytest.importorskip("pyarrow")

_ITERATORS = [
    pytest.param(False, id="cython"),
    pytest.param(
        True,
        id="native",
        marks=pytest.mark.skipif(not native_arrow_enabled(), reason="native-arrow is not built"),
    ),
]


def _export_batch(stream: ArrowArrayStream, batch: pa.RecordBatch) -> int:
    reader = pa.RecordBatchReader.from_batches(batch.schema, [batch])
    stream_ptr = ctypes.addressof(stream)
    reader._export_to_c(stream_ptr)
    return stream_ptr


def _make_map_batch(num_rows: int = 10) -> pa.RecordBatch:
    key_field = pa.field("key", pa.string(), nullable=False, metadata={"logicalType": "TEXT"})
    val_field = pa.field("value", pa.string(), nullable=True, metadata={"logicalType": "TEXT"})
    map_type = pa.map_(key_field, val_field)
    # Use long non-interned strings so CPython never shares/immortalizes them.
    data: list[list[tuple[str, str]] | None] = [
        [(f"unique_map_key_{'k' * 64}_{i}", f"unique_map_val_{'v' * 64}_{i}")] for i in range(num_rows)
    ]
    data.append(None)
    data.append([])
    arr = pa.array(data, type=map_type)
    field = pa.field("m", map_type, metadata={"logicalType": "MAP"})
    return pa.RecordBatch.from_arrays([arr], schema=pa.schema([field]))


def _make_interval_day_time_decimal_batch(num_rows: int) -> pa.RecordBatch:
    # 1 second + i microseconds expressed in nanoseconds
    values = [1_000_000_000 + i * 1_000 for i in range(num_rows)]
    arr = pa.array(values, type=pa.decimal128(38, 0))
    field = pa.field(
        "iv",
        pa.decimal128(38, 0),
        metadata={"logicalType": "INTERVAL_DAY_TIME", "scale": "9"},
    )
    return pa.RecordBatch.from_arrays([arr], schema=pa.schema([field]))


@pytest.mark.parametrize("use_core_arrow", _ITERATORS)
def test_map_converter_does_not_leak_key_or_value_references(use_core_arrow: bool) -> None:
    batch = _make_map_batch(num_rows=5)
    stream = ArrowArrayStream()
    it = create_row_iterator(
        _export_batch(stream, batch),
        context=ArrowConverterContext(timezone="UTC"),
        use_core_arrow=use_core_arrow,
    )
    rows = it.fetch_all()
    del it

    assert len(rows) == 7
    assert rows[5] == (None,)
    assert rows[6] == ({},)

    row_dict = rows[0][0]
    key, val = next(iter(row_dict.items()))
    # Drop the containing dict and rows; only our local variable (plus the
    # temporary argument to sys.getrefcount) should remain alive.
    del row_dict, rows
    gc.collect()

    assert sys.getrefcount(key) == 2
    assert sys.getrefcount(val) == 2


@pytest.mark.parametrize("use_core_arrow", _ITERATORS)
@pytest.mark.parametrize("use_numpy", [False, True], ids=["python", "numpy"])
def test_interval_day_time_decimal_does_not_leak_blocks(
    use_core_arrow: bool,
    use_numpy: bool,
) -> None:
    if use_numpy:
        pytest.importorskip("numpy")

    batch = _make_interval_day_time_decimal_batch(num_rows=5_000)

    # Warm up imports / caches before measuring CPython block delta.
    for _ in range(2):
        stream = ArrowArrayStream()
        it = create_row_iterator(
            _export_batch(stream, batch),
            context=ArrowConverterContext(timezone="UTC"),
            use_numpy=use_numpy,
            use_core_arrow=use_core_arrow,
        )
        rows = it.fetch_all()
        assert len(rows) == 5_000
        if not use_numpy:
            assert rows[0] == (datetime.timedelta(seconds=1),)
        del rows, it

    gc.collect()
    blocks_before = sys.getallocatedblocks()

    for _ in range(5):
        stream = ArrowArrayStream()
        it = create_row_iterator(
            _export_batch(stream, batch),
            context=ArrowConverterContext(timezone="UTC"),
            use_numpy=use_numpy,
            use_core_arrow=use_core_arrow,
        )
        rows = it.fetch_all()
        del rows, it

    gc.collect()
    blocks_after = sys.getallocatedblocks()
    # 25,000 rows previously leaked ~25,000 16-byte PyBytes objects (25,000+ blocks).
    assert blocks_after - blocks_before < 500
