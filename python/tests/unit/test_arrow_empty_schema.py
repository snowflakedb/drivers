from __future__ import annotations

from types import SimpleNamespace
from unittest.mock import MagicMock

import pytest

from snowflake.connector import constants as type_codes
from snowflake.connector._internal.arrow_stream_utils import collect_arrow_table


pa = pytest.importorskip("pyarrow")
np = pytest.importorskip("numpy")
pd = pytest.importorskip("pandas")


def _empty_iterator(schema: pa.Schema) -> MagicMock:
    iterator = MagicMock()
    iterator.__iter__ = MagicMock(return_value=iter([]))
    iterator.get_converted_schema.return_value = schema
    return iterator


def test_empty_result_uses_old_driver_arrow_types() -> None:
    converted = pa.schema(
        [
            pa.field("N", pa.int8()),
            pa.field("D", pa.float64()),
            pa.field("S", pa.string()),
            pa.field("NTZ", pa.timestamp("us")),
            pa.field("LTZ", pa.timestamp("ns", tz="America/Los_Angeles")),
            pa.field("TZ", pa.timestamp("ns", tz="UTC")),
        ]
    )
    description = [
        SimpleNamespace(type_code=code)
        for code in (
            type_codes.FIXED,
            type_codes.REAL,
            type_codes.TEXT,
            type_codes.TIMESTAMP_NTZ,
            type_codes.TIMESTAMP_LTZ,
            type_codes.TIMESTAMP_TZ,
        )
    ]

    table = collect_arrow_table(_empty_iterator(converted), description, force_return_table=True)

    assert table.num_rows == 0
    assert table.schema.names == ["N", "D", "S", "NTZ", "LTZ", "TZ"]
    assert table.schema.types == [
        pa.int64(),
        pa.float64(),
        pa.string(),
        pa.timestamp("ns"),
        pa.timestamp("ns"),
        pa.timestamp("ns"),
    ]
    dtypes = table.to_pandas().dtypes
    assert [dtypes[name] for name in ("N", "D", "NTZ", "LTZ", "TZ")] == [
        np.dtype("int64"),
        np.dtype("float64"),
        np.dtype("datetime64[ns]"),
        np.dtype("datetime64[ns]"),
        np.dtype("datetime64[ns]"),
    ]
    assert pd.api.types.is_string_dtype(dtypes["S"])


def test_empty_result_uses_old_driver_date_time_interval_types() -> None:
    converted = pa.schema(
        [
            pa.field("DT", pa.date32()),
            pa.field("T", pa.time64("us")),
            pa.field("T0", pa.time32("s")),
            pa.field("IYM", pa.int32()),
            pa.field("IDT", pa.int32()),
        ]
    )
    description = [
        SimpleNamespace(type_code=code)
        for code in (
            type_codes.DATE,
            type_codes.TIME,
            type_codes.TIME,
            type_codes.INTERVAL_YEAR_MONTH,
            type_codes.INTERVAL_DAY_TIME,
        )
    ]

    table = collect_arrow_table(_empty_iterator(converted), description, force_return_table=True)

    assert table.schema.types == [
        pa.date64(),
        pa.time64("ns"),
        pa.time64("ns"),
        pa.int64(),
        pa.int64(),
    ]


def test_empty_result_without_description_keeps_converted_schema() -> None:
    converted = pa.schema([pa.field("LTZ", pa.timestamp("ns", tz="UTC"))])

    table = collect_arrow_table(_empty_iterator(converted), None, force_return_table=True)

    assert table.schema == converted


def test_non_empty_result_keeps_time_zone() -> None:
    schema = pa.schema([pa.field("LTZ", pa.timestamp("ns", tz="UTC"))])
    batch = pa.RecordBatch.from_arrays([pa.array([0], type=schema.field(0).type)], schema=schema)
    iterator = MagicMock()
    iterator.__iter__ = MagicMock(return_value=iter([batch]))

    table = collect_arrow_table(iterator, [SimpleNamespace(type_code=type_codes.TIMESTAMP_LTZ)])

    assert table.schema == schema
