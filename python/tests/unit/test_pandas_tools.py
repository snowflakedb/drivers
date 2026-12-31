"""Unit tests for pandas_tools and write_pandas_operation modules.

Uses MagicMock and lightweight fakes for DataFrames and Arrow streams — no
pandas or pyarrow dependency required.
"""

from __future__ import annotations

import asyncio
import inspect
import re

from types import SimpleNamespace
from unittest.mock import AsyncMock, MagicMock, patch

import pytest

import snowflake.connector._internal.write_pandas_operation as _wpo
import snowflake.connector.aio.pandas_tools as _aio_pt
import snowflake.connector.pandas_tools as _pt

from snowflake.connector._common import extras as _extras
from snowflake.connector._internal.write_pandas_operation import (
    WriteArrowStreamProvider,
    WriteDataFrameConfig,
    WriteDataFrameOperation,
    WriteDataFrameProvider,
    WriteDataFrameResult,
    WritePandasProvider,
    WriteParquetFileResult,
    _convert_value_to_sql_option,
    escape_path_for_sql,
    generate_temp_name,
    qualify_name,
    quote_identifier,
    sql_column_identifier,
)
from snowflake.connector.errors import ProgrammingError
from snowflake.connector.pandas_tools import make_pd_writer, pd_writer


# ---------------------------------------------------------------------------
# Helpers
# ---------------------------------------------------------------------------


def _mock_df(columns=None, length=10, dtypes=None, index=None):
    """Build a MagicMock that satisfies WritePandasProvider's DataFrame contract."""
    df = MagicMock()
    df.__len__ = MagicMock(return_value=length)
    df.columns = columns or ["COL_A", "COL_B"]
    if dtypes is None:
        dtypes = [MagicMock(spec=[]) for _ in df.columns]
    df.dtypes = dtypes
    if index is not None:
        df.index = index
    return df


def _mock_conn():
    return MagicMock()


def _make_cfg(**overrides):
    """Create a WriteDataFrameConfig with sensible mock defaults."""
    defaults = {
        "conn": _mock_conn(),
        "table_name": "TARGET",
    }
    defaults.update(overrides)
    conn = defaults.pop("conn")
    table_name = defaults.pop("table_name")
    df = defaults.pop("df", None)
    df_provider = defaults.pop("df_provider", None)
    if df_provider is None:
        df_provider = WritePandasProvider(df if df is not None else _mock_df())
    return WriteDataFrameConfig(conn, df_provider, table_name, **defaults)


def _make_op(**overrides) -> WriteDataFrameOperation:
    """Create a WriteDataFrameOperation from a config with mock defaults."""
    return WriteDataFrameOperation(_make_cfg(**overrides))


class _FakeBatch:
    def __init__(self, num_rows: int) -> None:
        self.num_rows = num_rows

    def slice(self, offset: int, length: int) -> _FakeBatch:
        assert 0 <= offset and length >= 0 and offset + length <= self.num_rows
        return _FakeBatch(length)


def _mock_arrow_source():
    return SimpleNamespace(__arrow_c_stream__=lambda requested_schema=None: None)


def _mock_arrow(batches=(), *, columns=None, fields=None):
    cols = columns if columns is not None else ["A", "B"]
    fields = (
        fields
        if fields is not None
        else [SimpleNamespace(name=c, type=SimpleNamespace(is_timestamp=False, tz=None)) for c in cols]
    )
    schema = MagicMock(names=[f.name for f in fields])
    schema.__iter__.side_effect = lambda: iter(fields)
    reader = MagicMock(schema=schema)
    reader.__enter__.return_value = reader
    reader.__iter__.side_effect = lambda: iter(batches)

    mock_pa = MagicMock()
    mock_pa.RecordBatchReader.from_stream.return_value = reader
    mock_pa.types.is_timestamp.side_effect = lambda t: getattr(t, "is_timestamp", False)
    mock_pa.Table.from_batches.side_effect = lambda batch_list, schema=None: list(batch_list)

    writers = []

    def _new_writer(path, schema_arg, **kwargs):
        writer = MagicMock(path=path, writer_kwargs=kwargs)
        writer.__enter__.return_value = writer
        writers.append(writer)
        return writer

    mock_pq = MagicMock()
    mock_pq.ParquetWriter.side_effect = _new_writer
    return reader, mock_pa, mock_pq, writers


# ---------------------------------------------------------------------------
# Module-level utilities
# ---------------------------------------------------------------------------


class TestQuoteIdentifier:
    def test_basic(self):
        assert quote_identifier("my_table") == '"my_table"'

    def test_embedded_double_quotes(self):
        assert quote_identifier('has"quote') == '"has""quote"'

    def test_empty_string(self):
        assert quote_identifier("") == '""'


class TestQualifyName:
    def test_name_only(self):
        assert qualify_name(None, None, "t", False) == "t"

    def test_schema_and_name(self):
        assert qualify_name(None, "s", "t", False) == "s.t"

    def test_database_schema_name(self):
        assert qualify_name("d", "s", "t", False) == "d.s.t"

    def test_with_quoting(self):
        assert qualify_name("d", "s", "t", True) == '"d"."s"."t"'


class TestSqlColumnIdentifier:
    def test_quoted_mode_doubles_internal_quotes(self):
        assert sql_column_identifier('a"b', True) == '"a""b"'

    def test_quoted_mode_basic(self):
        assert sql_column_identifier("my_col", True) == '"my_col"'

    def test_unquoted_valid_simple(self):
        assert sql_column_identifier("A", False) == "A"

    def test_unquoted_valid_with_digits_and_dollar(self):
        assert sql_column_identifier("ok_col$1", False) == "ok_col$1"

    def test_unquoted_underscore_start(self):
        assert sql_column_identifier("_col", False) == "_col"

    def test_unquoted_invalid_internal_quote_raises(self):
        with pytest.raises(ProgrammingError):
            sql_column_identifier('A"B', False)

    def test_unquoted_invalid_space_raises(self):
        with pytest.raises(ProgrammingError):
            sql_column_identifier("A B", False)

    def test_unquoted_invalid_leading_digit_raises(self):
        with pytest.raises(ProgrammingError):
            sql_column_identifier("1col", False)

    def test_unquoted_invalid_trailing_newline_raises(self):
        with pytest.raises(ProgrammingError):
            sql_column_identifier("A\n", False)


class TestEscapePathForSql:
    def test_backslash(self):
        assert escape_path_for_sql("C:\\Users\\data") == "C:\\\\Users\\\\data"

    def test_single_quote(self):
        assert escape_path_for_sql("/tmp/it's/file") == "/tmp/it\\'s/file"


class TestGenerateTempName:
    def test_format(self):
        name = generate_temp_name("STAGE")
        assert name.startswith("__WRITE_DATAFRAME_STAGE_")
        assert len(name) > len("__WRITE_DATAFRAME_STAGE_")


class TestConvertValueToSqlOption:
    def test_string_value(self):
        assert _convert_value_to_sql_option("my_volume") == "'my_volume'"

    def test_already_quoted_string(self):
        assert _convert_value_to_sql_option("'my_volume'") == "'''my_volume'''"

    def test_string_with_quotes_and_equals_is_one_literal(self):
        assert _convert_value_to_sql_option("'x' CATALOG='other'") == "'''x'' CATALOG=''other'''"

    def test_string_with_single_quote(self):
        assert _convert_value_to_sql_option("it's") == "'it''s'"

    def test_trailing_backslash_is_doubled(self):
        assert _convert_value_to_sql_option("vol\\") == "'vol\\\\'"

    def test_backslash_is_doubled_before_quotes(self):
        assert _convert_value_to_sql_option("vol\\'") == "'vol\\\\'''"


# ---------------------------------------------------------------------------
# WriteDataFrameConfig — Validation
# ---------------------------------------------------------------------------


class TestConfigValidation:
    def test_should_raise_when_database_without_schema(self):
        with pytest.raises(ProgrammingError):
            _make_cfg(database="mydb")

    def test_should_raise_for_invalid_compression(self):
        with pytest.raises(ProgrammingError, match="bzip2"):
            _make_cfg(compression="bzip2")

    def test_should_raise_for_invalid_table_type(self):
        with pytest.raises(ValueError, match="bogus"):
            _make_cfg(table_type="bogus")

    def test_should_raise_for_invalid_iceberg_config_key(self):
        with pytest.raises(ProgrammingError, match="UNKNOWN_KEY"):
            _make_cfg(iceberg_config={"UNKNOWN_KEY": "val"})

    def test_should_default_chunk_size_to_none(self):
        cfg = _make_cfg(df=_mock_df(length=42))
        assert cfg.chunk_size is None

    def test_should_respect_explicit_chunk_size(self):
        cfg = _make_cfg(chunk_size=5)
        assert cfg.chunk_size == 5

    def test_should_raise_for_invalid_unquoted_column_name(self):
        with pytest.raises(ProgrammingError, match="not a valid unquoted identifier"):
            _make_cfg(df=_mock_df(columns=['A"B']), quote_identifiers=False)

    def test_valid_unquoted_column_names_do_not_raise(self):
        # Should construct without error
        _make_cfg(df=_mock_df(columns=["A", "ok_col", "_x", "Y$1"]), quote_identifiers=False)


# ---------------------------------------------------------------------------
# WriteDataFrameConfig — Branching properties
# ---------------------------------------------------------------------------


class TestBranchingProperties:
    def test_defaults_need_nothing(self):
        cfg = _make_cfg()
        assert not cfg.needs_inference
        assert not cfg.needs_table_creation
        assert not cfg.needs_truncate
        assert not cfg.needs_swap
        assert not cfg.binary_as_text_false_on_stage
        assert not cfg.binary_as_text_false_on_copy

    def test_auto_create_table(self):
        cfg = _make_cfg(auto_create_table=True)
        assert cfg.needs_inference
        assert cfg.needs_table_creation
        assert not cfg.needs_truncate
        assert not cfg.needs_swap
        assert cfg.binary_as_text_false_on_stage
        assert cfg.binary_as_text_false_on_copy

    def test_overwrite_only(self):
        cfg = _make_cfg(overwrite=True)
        assert cfg.needs_inference
        assert cfg.needs_table_creation
        assert cfg.needs_truncate
        assert not cfg.needs_swap
        assert cfg.binary_as_text_false_on_stage
        assert cfg.binary_as_text_false_on_copy

    def test_overwrite_with_auto_create(self):
        cfg = _make_cfg(overwrite=True, auto_create_table=True)
        assert cfg.needs_inference
        assert cfg.needs_table_creation
        assert not cfg.needs_truncate
        assert cfg.needs_swap
        assert cfg.binary_as_text_false_on_stage
        assert cfg.binary_as_text_false_on_copy

    def test_infer_schema_only(self):
        cfg = _make_cfg(infer_schema=True)
        assert cfg.needs_inference
        assert not cfg.needs_table_creation
        assert not cfg.needs_truncate
        assert not cfg.needs_swap
        assert not cfg.binary_as_text_false_on_stage
        assert cfg.binary_as_text_false_on_copy


# ---------------------------------------------------------------------------
# WriteDataFrameConfig — qualify
# ---------------------------------------------------------------------------


class TestConfigQualify:
    def test_name_only_quoted(self):
        cfg = _make_cfg(quote_identifiers=True)
        assert cfg.qualify("MY_STAGE") == '"MY_STAGE"'

    def test_schema_and_name(self):
        cfg = _make_cfg(schema="s", quote_identifiers=False)
        assert cfg.qualify("MY_TABLE") == "s.MY_TABLE"

    def test_full_qualification(self):
        cfg = _make_cfg(database="d", schema="s", quote_identifiers=True)
        assert cfg.qualify("t") == '"d"."s"."t"'


# ---------------------------------------------------------------------------
# WritePandasProvider — DataFrame inspection & chunking
# ---------------------------------------------------------------------------


class TestDataFrameInspection:
    def test_columns_normalizes_non_string_labels(self):
        provider = WritePandasProvider(_mock_df(columns=[0, "B"]))
        assert list(provider.columns) == ["0", "B"]

    def test_has_tz_aware_columns_false(self):
        cfg = _make_cfg()
        assert not cfg.df_provider.has_tz_aware_columns()

    def test_has_tz_aware_columns_true(self):
        tz_dtype = MagicMock()
        tz_dtype.tz = "UTC"
        cfg = _make_cfg(df=_mock_df(dtypes=[tz_dtype, MagicMock(spec=[])]))
        assert cfg.df_provider.has_tz_aware_columns()

    def test_is_standard_index_true(self):
        idx = MagicMock()
        idx.start = 0
        idx.step = 1
        with patch.object(_wpo, "pd", new=MagicMock(RangeIndex=type(idx))):
            cfg = _make_cfg(df=_mock_df(index=idx))
            assert cfg.df_provider.is_standard_index()

    def test_is_standard_index_false_wrong_start(self):
        idx = MagicMock()
        idx.start = 5
        idx.step = 1
        with patch.object(_wpo, "pd", new=MagicMock(RangeIndex=type(idx))):
            cfg = _make_cfg(df=_mock_df(index=idx))
            assert not cfg.df_provider.is_standard_index()


# ---------------------------------------------------------------------------
# WritePandasProvider — Iter chunks
# ---------------------------------------------------------------------------


class TestIterChunks:
    def test_single_chunk(self):
        chunks = list(WritePandasProvider(_mock_df(length=5))._iter_chunks(10))
        assert [idx for idx, _ in chunks] == [0]

    def test_multiple_chunks(self):
        chunks = list(WritePandasProvider(_mock_df(length=5))._iter_chunks(2))
        assert [idx for idx, _ in chunks] == [0, 1, 2]

    def test_empty_df(self):
        chunks = list(WritePandasProvider(_mock_df(length=0))._iter_chunks(10))
        assert [idx for idx, _ in chunks] == [0]


# ---------------------------------------------------------------------------
# WritePandasProvider — Write Parquet
# ---------------------------------------------------------------------------


class TestWriteParquetFiles:
    def test_multiple_files(self, tmp_path):
        df = _mock_df(length=5)
        df.iloc.__getitem__.side_effect = lambda s: _mock_df(length=len(range(*s.indices(5))))
        files = list(WritePandasProvider(df).write_parquet_files(tmp_path, 2, "gzip"))
        assert files == [
            WriteParquetFileResult(tmp_path / "part0.parquet", 2),
            WriteParquetFileResult(tmp_path / "part1.parquet", 2),
            WriteParquetFileResult(tmp_path / "part2.parquet", 1),
        ]

    def test_none_chunk_size_defaults_to_df_length(self, tmp_path):
        df = _mock_df(length=5)
        df.iloc.__getitem__.side_effect = lambda s: _mock_df(length=len(range(*s.indices(5))))
        files = list(WritePandasProvider(df).write_parquet_files(tmp_path, None, "gzip"))
        assert files == [WriteParquetFileResult(tmp_path / "part0.parquet", 5)]

    def test_empty_df_yields_one_file(self, tmp_path):
        provider = WritePandasProvider(_mock_df(length=0))
        files = list(provider.write_parquet_files(tmp_path, None, "gzip"))
        assert files == [WriteParquetFileResult(tmp_path / "part0.parquet", 0)]
        provider.df.to_parquet.assert_called_once()

    def test_forwards_compression_and_kwargs(self, tmp_path):
        provider = WritePandasProvider(_mock_df(length=0))
        list(provider.write_parquet_files(tmp_path, None, "snappy", engine="pyarrow"))
        kw = provider.df.to_parquet.call_args.kwargs
        assert kw["compression"] == "snappy"
        assert kw["engine"] == "pyarrow"


# ---------------------------------------------------------------------------
# WriteArrowStreamProvider
# ---------------------------------------------------------------------------


class TestWriteArrowStreamProvider:
    @pytest.mark.parametrize("bad_source", [object(), SimpleNamespace(__arrow_c_stream__=None)])
    def test_raises_for_invalid_source(self, bad_source):
        with pytest.raises(ProgrammingError, match="__arrow_c_stream__"):
            WriteArrowStreamProvider(bad_source)

    def test_columns_and_is_standard_index(self):
        _, mock_pa, _, _ = _mock_arrow(columns=["ID", "NAME"])
        with patch.object(_wpo, "pa", mock_pa):
            provider = WriteArrowStreamProvider(_mock_arrow_source())

        assert list(provider.columns) == ["ID", "NAME"]
        assert provider.is_standard_index() is True

    @pytest.mark.parametrize(
        "fields,expected",
        [
            ([SimpleNamespace(name="a", type=SimpleNamespace(is_timestamp=False))], False),
            ([SimpleNamespace(name="ts", type=SimpleNamespace(is_timestamp=True, tz=None))], False),
            ([SimpleNamespace(name="ts", type=SimpleNamespace(is_timestamp=True, tz="UTC"))], True),
        ],
    )
    def test_has_tz_aware_columns(self, fields, expected):
        _, mock_pa, _, _ = _mock_arrow(fields=fields)
        with patch.object(_wpo, "pa", mock_pa):
            assert WriteArrowStreamProvider(_mock_arrow_source()).has_tz_aware_columns() is expected

    @pytest.mark.parametrize("chunk_size", [None, 0])
    def test_unbounded_chunk_size_skips_empty_batches(self, tmp_path, chunk_size):
        reader, mock_pa, mock_pq, writers = _mock_arrow([_FakeBatch(3), _FakeBatch(0), _FakeBatch(2)])
        with patch.object(_wpo, "pa", mock_pa), patch.object(_wpo, "pq", mock_pq):
            files = list(
                WriteArrowStreamProvider(_mock_arrow_source()).write_parquet_files(tmp_path, chunk_size, "gzip")
            )

        assert files == [WriteParquetFileResult(tmp_path / "part0.parquet", 5)]
        assert len(writers) == 1
        assert [b.num_rows for b in writers[0].write_table.call_args.args[0]] == [3, 2]
        assert (
            writers[0].write_table.call_args.kwargs["row_group_size"] == WriteArrowStreamProvider.DEFAULT_ROW_GROUP_SIZE
        )
        reader.__enter__.assert_called_once()
        reader.__exit__.assert_called_once()

    @pytest.mark.parametrize(
        "row_counts,expected_nrows",
        [
            ([5], [2, 2, 1]),
            ([1, 1, 2], [2, 2]),
        ],
    )
    def test_chunk_size_splits_and_coalesces_without_trailing_empty_file(self, tmp_path, row_counts, expected_nrows):
        _, mock_pa, mock_pq, writers = _mock_arrow([_FakeBatch(n) for n in row_counts])
        with patch.object(_wpo, "pa", mock_pa), patch.object(_wpo, "pq", mock_pq):
            files = list(WriteArrowStreamProvider(_mock_arrow_source()).write_parquet_files(tmp_path, 2, "gzip"))

        assert files == [WriteParquetFileResult(tmp_path / f"part{i}.parquet", n) for i, n in enumerate(expected_nrows)]
        assert len(writers) == len(expected_nrows)

    @pytest.mark.parametrize("batches", [[], [_FakeBatch(0)]])
    def test_empty_stream_yields_one_empty_parquet_file(self, tmp_path, batches):
        _, mock_pa, mock_pq, writers = _mock_arrow(batches)
        with patch.object(_wpo, "pa", mock_pa), patch.object(_wpo, "pq", mock_pq):
            files = list(WriteArrowStreamProvider(_mock_arrow_source()).write_parquet_files(tmp_path, 2, "gzip"))

        assert files == [WriteParquetFileResult(tmp_path / "part0.parquet", 0)]
        assert len(writers) == 1
        writers[0].write_table.assert_not_called()

    def test_flushes_row_groups_when_threshold_reached(self, tmp_path):
        _, mock_pa, mock_pq, writers = _mock_arrow([_FakeBatch(2), _FakeBatch(2), _FakeBatch(1)])
        with patch.object(_wpo, "pa", mock_pa), patch.object(_wpo, "pq", mock_pq):
            files = list(
                WriteArrowStreamProvider(_mock_arrow_source()).write_parquet_files(
                    tmp_path, None, "gzip", row_group_size=3
                )
            )

        assert files == [WriteParquetFileResult(tmp_path / "part0.parquet", 5)]
        calls = writers[0].write_table.call_args_list
        assert [[b.num_rows for b in c.args[0]] for c in calls] == [[2, 2], [1]]
        assert all(c.kwargs["row_group_size"] == 3 for c in calls)

    def test_closes_writer_before_yielding_each_file(self, tmp_path):
        _, mock_pa, mock_pq, writers = _mock_arrow([_FakeBatch(2), _FakeBatch(1)])
        with patch.object(_wpo, "pa", mock_pa), patch.object(_wpo, "pq", mock_pq):
            provider = WriteArrowStreamProvider(_mock_arrow_source())
            for idx, _ in enumerate(provider.write_parquet_files(tmp_path, 2, "gzip")):
                assert len(writers) == idx + 1
                assert writers[idx].__exit__.call_count == 1

    def test_pops_row_group_size_and_forwards_writer_kwargs(self, tmp_path):
        _, mock_pa, mock_pq, writers = _mock_arrow([_FakeBatch(1)])
        with patch.object(_wpo, "pa", mock_pa), patch.object(_wpo, "pq", mock_pq):
            list(
                WriteArrowStreamProvider(_mock_arrow_source()).write_parquet_files(
                    tmp_path, None, "snappy", row_group_size=128, use_dictionary=False
                )
            )

        assert writers[0].writer_kwargs == {"compression": "snappy", "use_dictionary": False}
        assert writers[0].write_table.call_args.kwargs["row_group_size"] == 128

    def test_rejects_reconsumption(self, tmp_path):
        _, mock_pa, mock_pq, _ = _mock_arrow([_FakeBatch(1)])
        with patch.object(_wpo, "pa", mock_pa), patch.object(_wpo, "pq", mock_pq):
            provider = WriteArrowStreamProvider(_mock_arrow_source())
            list(provider.write_parquet_files(tmp_path, None, "gzip"))
            with pytest.raises(ValueError, match="already been consumed"):
                provider.write_parquet_files(tmp_path, None, "gzip")

    @pytest.mark.parametrize("chunk_size,row_group_size", [(-1, None), (None, 0), (None, -5)])
    def test_rejects_invalid_chunk_or_row_group_size_without_consuming(self, tmp_path, chunk_size, row_group_size):
        _, mock_pa, mock_pq, _ = _mock_arrow([_FakeBatch(1)])
        with patch.object(_wpo, "pa", mock_pa), patch.object(_wpo, "pq", mock_pq):
            provider = WriteArrowStreamProvider(_mock_arrow_source())
            with pytest.raises(ValueError):
                provider.write_parquet_files(tmp_path, chunk_size, "gzip", row_group_size=row_group_size)
            files = list(provider.write_parquet_files(tmp_path, None, "gzip"))

        assert files == [WriteParquetFileResult(tmp_path / "part0.parquet", 1)]


# ---------------------------------------------------------------------------
# SQL generation — CREATE STAGE
# ---------------------------------------------------------------------------


class TestBuildCreateStageSql:
    def test_basic(self):
        op: WriteDataFrameOperation = _make_op()
        result = op._build_create_stage_sql("MY_STAGE")
        assert "CREATE TEMPORARY STAGE IDENTIFIER(?)" in result["operation"]
        assert "MY_STAGE" not in result["operation"]
        assert result["parameters"] == ("MY_STAGE",)
        assert "TYPE=PARQUET" in result["operation"]
        assert "COMPRESSION=auto" in result["operation"]

    def test_snappy(self):
        op: WriteDataFrameOperation = _make_op(compression="snappy")
        result = op._build_create_stage_sql("MY_STAGE")
        assert "COMPRESSION=snappy" in result["operation"]

    def test_with_binary_as_text_false(self):
        op: WriteDataFrameOperation = _make_op(auto_create_table=True)
        result = op._build_create_stage_sql("MY_STAGE")
        assert "BINARY_AS_TEXT=FALSE" in result["operation"]

    def test_without_binary_as_text(self):
        op: WriteDataFrameOperation = _make_op()
        result = op._build_create_stage_sql("MY_STAGE")
        assert "BINARY_AS_TEXT" not in result["operation"]


# ---------------------------------------------------------------------------
# SQL generation — CREATE FILE FORMAT
# ---------------------------------------------------------------------------


class TestBuildCreateFileFormatSql:
    def test_basic(self):
        op: WriteDataFrameOperation = _make_op()
        result = op._build_create_file_format_sql("MY_FF")
        assert "CREATE TEMPORARY FILE FORMAT IDENTIFIER(?)" in result["operation"]
        assert "MY_FF" not in result["operation"]
        assert result["parameters"] == ("MY_FF",)
        assert "TYPE=PARQUET" in result["operation"]
        assert "COMPRESSION=auto" in result["operation"]

    def test_with_use_logical_type_true(self):
        op: WriteDataFrameOperation = _make_op(use_logical_type=True)
        result = op._build_create_file_format_sql("MY_FF")
        assert "USE_LOGICAL_TYPE=TRUE" in result["operation"]

    def test_with_use_logical_type_false(self):
        op: WriteDataFrameOperation = _make_op(use_logical_type=False)
        result = op._build_create_file_format_sql("MY_FF")
        assert "USE_LOGICAL_TYPE=FALSE" in result["operation"]


# ---------------------------------------------------------------------------
# Scoped temporary objects
# ---------------------------------------------------------------------------


def _conn_with_scoped_parameter(value):
    conn = MagicMock()
    conn._session_parameters.get.side_effect = lambda name, default=None: (
        value if name == "PYTHON_SNOWPARK_USE_SCOPED_TEMP_OBJECTS" else default
    )
    return conn


@pytest.fixture
def in_stored_procedure(monkeypatch):
    from snowflake.connector import description

    monkeypatch.setattr(description, "PLATFORM", "XP")


class TestScopedTempObjects:
    def test_outside_a_stored_procedure_objects_are_temporary(self):
        cfg = _make_cfg(conn=_conn_with_scoped_parameter(None))
        op = WriteDataFrameOperation(cfg)

        assert not cfg.use_scoped_temp_object
        assert op._build_create_stage_sql("S")["operation"].startswith("CREATE TEMPORARY STAGE ")
        assert op._build_create_file_format_sql("F")["operation"].startswith("CREATE TEMPORARY FILE FORMAT ")
        assert cfg.temp_object_name("STAGE").startswith("__WRITE_DATAFRAME_STAGE_")

    @pytest.mark.usefixtures("in_stored_procedure")
    @pytest.mark.parametrize("parameter", [None, True, "true", "TRUE"])
    def test_inside_a_stored_procedure_objects_are_scoped_by_default(self, parameter):
        cfg = _make_cfg(conn=_conn_with_scoped_parameter(parameter))
        op = WriteDataFrameOperation(cfg)

        assert cfg.use_scoped_temp_object
        assert op._build_create_stage_sql("S")["operation"].startswith("CREATE SCOPED TEMPORARY STAGE ")
        assert op._build_create_file_format_sql("F")["operation"].startswith("CREATE SCOPED TEMPORARY FILE FORMAT ")

    @pytest.mark.usefixtures("in_stored_procedure")
    @pytest.mark.parametrize("parameter", [False, "false", "FALSE"])
    def test_the_session_parameter_turns_scoped_objects_off(self, parameter):
        cfg = _make_cfg(conn=_conn_with_scoped_parameter(parameter))

        assert not cfg.use_scoped_temp_object

    @pytest.mark.usefixtures("in_stored_procedure")
    def test_an_explicit_choice_wins_inside_a_stored_procedure(self):
        assert not _make_cfg(
            conn=_conn_with_scoped_parameter(True), use_scoped_temp_object=False
        ).use_scoped_temp_object

    def test_an_explicit_choice_wins_outside_a_stored_procedure(self):
        assert _make_cfg(conn=_conn_with_scoped_parameter(None), use_scoped_temp_object=True).use_scoped_temp_object

    @pytest.mark.parametrize("object_type", ["STAGE", "FILE_FORMAT"])
    def test_scoped_names_follow_snowparks_scheme(self, object_type):
        cfg = _make_cfg(conn=_conn_with_scoped_parameter(None), use_scoped_temp_object=True)

        name = cfg.temp_object_name(object_type)

        assert re.fullmatch(rf"SNOWPARK_TEMP_{object_type}_[A-Z0-9]{{10}}", name), name
        assert name != cfg.temp_object_name(object_type)

    def test_the_flag_does_not_reach_to_parquet(self):
        cfg = _make_cfg(conn=_conn_with_scoped_parameter(None), use_scoped_temp_object=True)

        assert "use_scoped_temp_object" not in cfg.parquet_kwargs

    @pytest.mark.usefixtures("_bypass_deps")
    def test_write_pandas_forwards_the_flag(self):
        with patch.object(_pt, "WriteDataFrameOperation") as operation:
            _pt.write_pandas(_conn_with_scoped_parameter(None), _mock_df(), "T", use_scoped_temp_object=True)

        assert operation.call_args.args[0].use_scoped_temp_object


# ---------------------------------------------------------------------------
# SQL generation — COPY INTO
# ---------------------------------------------------------------------------


class TestBuildCopyIntoSql:
    def test_basic_with_quoting(self):
        op: WriteDataFrameOperation = _make_op(df=_mock_df(columns=["A", "B"]))
        result = op._build_copy_into_sql("@MY_STAGE", "MY_TABLE", None)
        assert "COPY INTO IDENTIFIER(?)" in result["operation"]
        assert '$1:"A" AS "A"' in result["operation"]
        assert '$1:"B" AS "B"' in result["operation"]
        assert "TYPE=PARQUET" in result["operation"]
        assert "PURGE=TRUE" in result["operation"]
        assert "ON_ERROR=?" in result["operation"]
        assert result["parameters"] == ("MY_TABLE", "abort_statement")

    def test_with_column_type_map(self):
        op: WriteDataFrameOperation = _make_op(df=_mock_df(columns=["A"]))
        result = op._build_copy_into_sql("@MY_STAGE", "MY_TABLE", {"A": "NUMBER(38,0)"})
        assert '$1:"A"::NUMBER(38,0)' in result["operation"]

    def test_no_quoting(self):
        op: WriteDataFrameOperation = _make_op(df=_mock_df(columns=["A"]), quote_identifiers=False)
        result = op._build_copy_into_sql("@MY_STAGE", "MY_TABLE", None)
        assert '$1:"A" AS A' in result["operation"]
        assert '"A" AS "A"' not in result["operation"]

    def test_no_quoting_valid_name_produces_unquoted_alias_and_quoted_parquet_path(self):
        op: WriteDataFrameOperation = _make_op(df=_mock_df(columns=["AB"]), quote_identifiers=False)
        sql = op._build_copy_into_sql("@MY_STAGE", "MY_TABLE", None)["operation"]
        assert '$1:"AB" AS AB' in sql

    def test_parquet_field_quotes_internal_double_quotes(self):
        op: WriteDataFrameOperation = _make_op(df=_mock_df(columns=['has"quote']))
        result = op._build_copy_into_sql("@MY_STAGE", "MY_TABLE", None)
        assert '$1:"has""quote"' in result["operation"]

    def test_parquet_field_does_not_close_early_on_internal_quote(self):
        op: WriteDataFrameOperation = _make_op(df=_mock_df(columns=['a"b']))
        sql = op._build_copy_into_sql("@MY_STAGE", "MY_TABLE", None)["operation"]
        assert '$1:"a""b"' in sql
        assert '$1:"a"b"' not in sql

    def test_parquet_field_stays_quoted_when_quote_identifiers_is_false(self):
        # A column name with an embedded double-quote is not a valid unquoted identifier;
        # the check is enforced at config construction.
        with pytest.raises(ProgrammingError):
            _make_op(df=_mock_df(columns=['A"B']), quote_identifiers=False)

    def test_with_vectorized_scanner(self):
        op: WriteDataFrameOperation = _make_op(use_vectorized_scanner=True)
        result = op._build_copy_into_sql("@MY_STAGE", "MY_TABLE", None)
        assert "USE_VECTORIZED_SCANNER=TRUE" in result["operation"]

    def test_target_location_is_not_interpolated_into_sql(self):
        target = '"mydb"."myschema"."mytable"'
        op: WriteDataFrameOperation = _make_op()
        result = op._build_copy_into_sql("@MY_STAGE", target, None)
        assert target not in result["operation"]
        assert result["parameters"][0] == target

    def test_on_error_is_not_interpolated_into_sql(self):
        payload = "CONTINUE ->>\n EXECUTE IMMEDIATE $$DROP TABLE foo$$;--"
        op: WriteDataFrameOperation = _make_op(on_error=payload)
        result = op._build_copy_into_sql("@MY_STAGE", "MY_TABLE", None)
        assert payload not in result["operation"]
        assert result["parameters"][1] == payload

    def test_params_order_is_target_then_on_error(self):
        op: WriteDataFrameOperation = _make_op(on_error="continue")
        result = op._build_copy_into_sql("@MY_STAGE", "MY_TARGET", None)
        assert result["parameters"] == ("MY_TARGET", "continue")

    def test_full_query_and_parameters(self):
        op: WriteDataFrameOperation = _make_op(df=_mock_df(columns=["A"]))
        result = op._build_copy_into_sql("MY_STAGE", "MY_TABLE", None)
        assert result == {
            "operation": (
                'COPY INTO IDENTIFIER(?) ("A") '
                'FROM (SELECT $1:"A" AS "A" '
                "FROM '@MY_STAGE') "
                "FILE_FORMAT = (TYPE=PARQUET COMPRESSION=auto) "
                "PURGE=TRUE ON_ERROR=?"
            ),
            "parameters": ("MY_TABLE", "abort_statement"),
            "_force_qmark_paramstyle": True,
        }

    def test_projects_exactly_the_dataframe_columns(self):
        op: WriteDataFrameOperation = _make_op(df=_mock_df(columns=["a", "b"]))
        sql = op._build_copy_into_sql("MY_STAGE", "MY_TABLE", None)["operation"]
        assert sql == (
            'COPY INTO IDENTIFIER(?) ("a", "b") '
            'FROM (SELECT $1:"a" AS "a", $1:"b" AS "b" '
            "FROM '@MY_STAGE') "
            "FILE_FORMAT = (TYPE=PARQUET COMPRESSION=auto) "
            "PURGE=TRUE ON_ERROR=?"
        )

    @pytest.mark.parametrize(
        "columns",
        [
            ["00 name", "bAl_ance"],
            ['c""ol', '"col"'],
            ["c''ol", "'col'"],
            ["チリヌル", "熊猫"],
            ["number", "Number"],
            ['{"snow": {"fla": "ke"}}', "col\\with\\backslash"],
        ],
    )
    def test_special_column_names_are_quoted_in_select_list(self, columns):
        op: WriteDataFrameOperation = _make_op(df=_mock_df(columns=columns))
        sql = op._build_copy_into_sql("@MY_STAGE", "MY_TABLE", None)["operation"]
        for col in columns:
            quoted = quote_identifier(col)
            assert f"$1:{quoted} AS {quoted}" in sql


# ---------------------------------------------------------------------------
# SQL generation — parameterised DDL helpers
# ---------------------------------------------------------------------------


class TestDropObject:
    def test_uses_identifier_binding(self):
        op: WriteDataFrameOperation = _make_op()
        result = op._build_drop_object_sql('"mydb"."myschema"."mytable"', "TABLE")
        assert "IDENTIFIER(?)" in result["operation"]
        assert '"mydb"."myschema"."mytable"' not in result["operation"]
        assert result["parameters"] == ('"mydb"."myschema"."mytable"',)
        assert result["_force_qmark_paramstyle"] is True

    def test_object_type_is_literal(self):
        op: WriteDataFrameOperation = _make_op()
        result = op._build_drop_object_sql("MY_TABLE", "STAGE")
        assert result["operation"] == "DROP STAGE IF EXISTS IDENTIFIER(?)"


class TestBuildTruncateTableSql:
    def test_uses_identifier_binding(self):
        op: WriteDataFrameOperation = _make_op()
        result = op._build_truncate_table_sql('"db"."schema"."tbl"')
        assert result["operation"] == "TRUNCATE TABLE IF EXISTS IDENTIFIER(?)"
        assert '"db"."schema"."tbl"' not in result["operation"]
        assert result["parameters"] == ('"db"."schema"."tbl"',)
        assert result["_force_qmark_paramstyle"] is True


class TestBuildCreateTableSql:
    def test_target_location_uses_identifier_binding(self):
        op: WriteDataFrameOperation = _make_op(df=_mock_df(columns=["A"]))
        result = op._build_create_table_sql('"db"."schema"."tbl"', None)
        assert "IDENTIFIER(?)" in result["operation"]
        assert '"db"."schema"."tbl"' not in result["operation"]
        assert result["parameters"] == ('"db"."schema"."tbl"',)
        assert result["_force_qmark_paramstyle"] is True

    def test_column_type_from_map(self):
        op: WriteDataFrameOperation = _make_op(df=_mock_df(columns=["A"]))
        result = op._build_create_table_sql("MY_TABLE", {"A": "NUMBER(38,0)"})
        assert "NUMBER(38,0)" in result["operation"]

    def test_column_type_defaults_to_variant(self):
        op: WriteDataFrameOperation = _make_op(df=_mock_df(columns=["A"]))
        result = op._build_create_table_sql("MY_TABLE", None)
        assert "VARIANT" in result["operation"]

    def test_table_type_prefix(self):
        op: WriteDataFrameOperation = _make_op(df=_mock_df(columns=["A"]), table_type="temp")
        result = op._build_create_table_sql("MY_TABLE", None)
        assert "TEMP TABLE" in result["operation"]

    def test_preserves_case_distinct_column_names(self):
        op: WriteDataFrameOperation = _make_op(df=_mock_df(columns=["number", "Number"]))
        sql = op._build_create_table_sql("MY_TABLE", None)["operation"]
        assert '"number" VARIANT' in sql
        assert '"Number" VARIANT' in sql

    def test_invalid_unquoted_column_raises_at_config_construction(self):
        with pytest.raises(ProgrammingError):
            _make_op(df=_mock_df(columns=['A"B']), quote_identifiers=False)


class TestBuildInferColumnTypesSql:
    def test_stage_and_format_are_bound_params(self):
        op: WriteDataFrameOperation = _make_op()
        result = op._build_infer_column_types_sql("MY_STAGE", "MY_FILE_FORMAT")
        assert result["operation"] == "SELECT * FROM TABLE(INFER_SCHEMA(LOCATION => ?, FILE_FORMAT => ?))"
        assert result["parameters"] == ("@MY_STAGE", "MY_FILE_FORMAT")
        assert result["_force_qmark_paramstyle"] is True


class TestBuildPutFileSql:
    def test_full_query(self):
        from pathlib import Path as _Path

        op: WriteDataFrameOperation = _make_op()
        result = op._build_put_file_sql("MY_STAGE", _Path("/tmp/file0.txt"))
        assert result == {
            "operation": (
                "PUT 'file:///tmp/file0.txt' @MY_STAGE "
                "PARALLEL=4 AUTO_COMPRESS=FALSE "
                "SOURCE_COMPRESSION=AUTO_DETECT OVERWRITE=TRUE"
            )
        }

    def test_parallel_from_config(self):
        from pathlib import Path as _Path

        op: WriteDataFrameOperation = _make_op(parallel=8)
        result = op._build_put_file_sql("MY_STAGE", _Path("/tmp/file0.txt"))
        assert result == {
            "operation": (
                "PUT 'file:///tmp/file0.txt' @MY_STAGE "
                "PARALLEL=8 AUTO_COMPRESS=FALSE "
                "SOURCE_COMPRESSION=AUTO_DETECT OVERWRITE=TRUE"
            )
        }

    def test_no_bindings_in_dict(self):
        from pathlib import Path as _Path

        op: WriteDataFrameOperation = _make_op()
        result = op._build_put_file_sql("MY_STAGE", _Path("/tmp/file0.txt"))
        assert "parameters" not in result
        assert "_force_qmark_paramstyle" not in result


class TestBuildPutDirectorySql:
    def test_full_query(self):
        op: WriteDataFrameOperation = _make_op()
        result = op._build_put_directory_sql("MY_STAGE", "/tmp/upload_dir")
        assert result == {
            "operation": (
                "PUT 'file:///tmp/upload_dir/*' @MY_STAGE "
                "PARALLEL=4 AUTO_COMPRESS=FALSE "
                "SOURCE_COMPRESSION=AUTO_DETECT OVERWRITE=TRUE"
            )
        }

    def test_no_bindings_in_dict(self):
        op: WriteDataFrameOperation = _make_op()
        result = op._build_put_directory_sql("MY_STAGE", "/tmp/upload_dir")
        assert "parameters" not in result
        assert "_force_qmark_paramstyle" not in result


class TestBuildRenameTableSql:
    def test_uses_identifier_bindings(self):
        op: WriteDataFrameOperation = _make_op(table_name="TARGET", quote_identifiers=False)
        result = op._build_rename_table_sql('"db"."schema"."tmp_tbl"')
        assert result["operation"] == "ALTER TABLE IDENTIFIER(?) RENAME TO IDENTIFIER(?)"
        assert result["parameters"] == ('"db"."schema"."tmp_tbl"', "TARGET")
        assert result["_force_qmark_paramstyle"] is True

    def test_original_table_not_in_sql(self):
        op: WriteDataFrameOperation = _make_op(table_name="MY_TABLE", quote_identifiers=False)
        result = op._build_rename_table_sql("TMP_TABLE")
        assert "MY_TABLE" not in result["operation"]
        assert "TMP_TABLE" not in result["operation"]


# ---------------------------------------------------------------------------
# Pipeline flow — orchestration via mocked pipeline steps
# ---------------------------------------------------------------------------


class TestPipelineFlow:
    """Verify execute() calls pipeline steps in the correct order."""

    @pytest.fixture(autouse=True)
    def _patch_pandas(self):
        with patch.object(_wpo, "pd", new=MagicMock(RangeIndex=MagicMock)):
            yield

    @pytest.fixture()
    def conn(self):
        c = _mock_conn()
        c.cursor.return_value = MagicMock()
        return c

    def test_basic_flow(self, conn):
        op: WriteDataFrameOperation = _make_op(conn=conn)
        with (
            patch.object(op, "_create_stage", return_value="@STAGE") as mock_stage,
            patch.object(op, "_upload_to_stage", return_value=(1, 10)) as mock_upload,
            patch.object(op, "_copy_into", return_value=[("f", "LOADED")]) as mock_copy,
        ):
            result = op.execute()

        assert result == WriteDataFrameResult(True, 1, 10, [("f", "LOADED")])
        mock_stage.assert_called_once()
        mock_upload.assert_called_once()
        mock_copy.assert_called_once()

    def test_auto_create_triggers_inference_and_create_table(self, conn):
        op: WriteDataFrameOperation = _make_op(conn=conn, auto_create_table=True, table_type="temp")
        with (
            patch.object(op, "_create_stage", return_value="@STAGE"),
            patch.object(op, "_upload_to_stage", return_value=(1, 10)),
            patch.object(op, "_create_file_format", return_value="MY_FF") as mock_ff,
            patch.object(op, "_infer_column_types", return_value={"A": "NUMBER"}) as mock_infer,
            patch.object(op, "_create_table") as mock_create,
            patch.object(op, "_copy_into", return_value=[("f", "LOADED")]),
        ):
            result = op.execute()

        assert result.success
        mock_ff.assert_called_once()
        mock_infer.assert_called_once()
        mock_create.assert_called_once()

    def test_overwrite_with_auto_create_triggers_swap(self, conn):
        op: WriteDataFrameOperation = _make_op(conn=conn, overwrite=True, auto_create_table=True, table_type="temp")
        with (
            patch.object(op, "_create_stage", return_value="@STAGE"),
            patch.object(op, "_upload_to_stage", return_value=(1, 5)),
            patch.object(op, "_create_file_format", return_value="MY_FF"),
            patch.object(op, "_infer_column_types", return_value={"A": "NUMBER"}),
            patch.object(op, "_create_table"),
            patch.object(op, "_copy_into", return_value=[("f", "LOADED")]),
            patch.object(op, "_swap_tables") as mock_swap,
        ):
            result = op.execute()

        assert result.success
        mock_swap.assert_called_once()

    def test_overwrite_without_auto_create_triggers_truncate(self, conn):
        op: WriteDataFrameOperation = _make_op(conn=conn, overwrite=True)
        with (
            patch.object(op, "_create_stage", return_value="@STAGE"),
            patch.object(op, "_upload_to_stage", return_value=(1, 5)),
            patch.object(op, "_create_file_format", return_value="MY_FF"),
            patch.object(op, "_infer_column_types", return_value={"A": "NUMBER"}),
            patch.object(op, "_create_table"),
            patch.object(op, "_truncate_table") as mock_truncate,
            patch.object(op, "_copy_into", return_value=[("f", "LOADED")]),
        ):
            result = op.execute()

        assert result.success
        mock_truncate.assert_called_once()

    def test_failed_copy_returns_failure(self, conn):
        op: WriteDataFrameOperation = _make_op(conn=conn)
        with (
            patch.object(op, "_create_stage", return_value="@STAGE"),
            patch.object(op, "_upload_to_stage", return_value=(1, 5)),
            patch.object(op, "_copy_into", return_value=[("f", "LOAD_FAILED")]),
        ):
            result = op.execute()

        assert not result.success

    @pytest.mark.parametrize("bulk", [False, True])
    def test_upload_to_stage_uses_provider_files(self, bulk):
        seen_during_put = []
        created = []

        def _write_files(directory, chunk_size, compression, **kwargs):
            for idx, nrows in enumerate((3, 2)):
                p = directory / f"part{idx}.parquet"
                p.write_bytes(b"data")
                created.append(p)
                yield WriteParquetFileResult(p, nrows)
                if not bulk:
                    assert not p.exists()

        provider = MagicMock(spec=WriteDataFrameProvider)
        provider.columns = ["A"]
        provider.write_parquet_files.side_effect = _write_files
        op = _make_op(
            df_provider=provider,
            chunk_size=3,
            compression="snappy",
            bulk_upload_chunks=bulk,
            engine="pyarrow",
        )

        with (
            patch.object(
                op,
                "_put_file",
                side_effect=lambda c, s, p: seen_during_put.append((p.name, p.exists())),
            ) as mock_put_file,
            patch.object(
                op,
                "_put_directory",
                side_effect=lambda c, s, d: seen_during_put.extend(p.exists() for p in created),
            ) as mock_put_dir,
        ):
            nchunks, nrows = op._upload_to_stage(MagicMock(), "MY_STAGE")

        assert (nchunks, nrows) == (2, 5)
        provider.write_parquet_files.assert_called_once()
        assert provider.write_parquet_files.call_args.args[1:] == (3, "snappy")
        assert provider.write_parquet_files.call_args.kwargs == {"engine": "pyarrow"}
        if bulk:
            mock_put_file.assert_not_called()
            mock_put_dir.assert_called_once()
            assert seen_during_put == [True, True]
        else:
            assert seen_during_put == [("part0.parquet", True), ("part1.parquet", True)]
            mock_put_dir.assert_not_called()


class TestAsyncPipelineFlow:
    """Verify _AsyncWriteDataFrameOperation execution and upload loop."""

    @pytest.fixture(autouse=True)
    def _patch_pandas(self):
        with patch.object(_wpo, "pd", new=MagicMock(RangeIndex=MagicMock)):
            yield

    def test_async_execute_basic_flow(self):
        conn = _mock_conn()
        conn.cursor.return_value = MagicMock()
        op = _aio_pt._AsyncWriteDataFrameOperation(_make_cfg(conn=conn))
        with (
            patch.object(op, "_create_stage", AsyncMock(return_value="@STAGE")),
            patch.object(op, "_upload_to_stage", AsyncMock(return_value=(1, 10))),
            patch.object(op, "_copy_into", AsyncMock(return_value=[("f", "LOADED")])),
        ):
            assert asyncio.run(op.execute()) == WriteDataFrameResult(True, 1, 10, [("f", "LOADED")])

    @pytest.mark.parametrize("bulk", [False, True])
    def test_async_upload_to_stage_uses_provider_files(self, bulk):
        seen_during_put = []
        created = []

        def _write_files(directory, chunk_size, compression, **kwargs):
            for idx, nrows in enumerate((4, 1)):
                p = directory / f"part{idx}.parquet"
                p.write_bytes(b"data")
                created.append(p)
                yield WriteParquetFileResult(p, nrows)
                if not bulk:
                    assert not p.exists()

        provider = MagicMock(spec=WriteDataFrameProvider)
        provider.columns = ["A"]
        provider.write_parquet_files.side_effect = _write_files
        op = _aio_pt._AsyncWriteDataFrameOperation(_make_cfg(df_provider=provider, bulk_upload_chunks=bulk))

        async def _put_file(cur, stage, path):
            seen_during_put.append((path.name, path.exists()))

        async def _put_dir(cur, stage, directory):
            seen_during_put.extend(p.exists() for p in created)

        with (
            patch.object(op, "_put_file", AsyncMock(side_effect=_put_file)) as mock_put_file,
            patch.object(op, "_put_directory", AsyncMock(side_effect=_put_dir)) as mock_put_dir,
        ):
            nchunks, nrows = asyncio.run(op._upload_to_stage(MagicMock(), "MY_STAGE"))

        assert (nchunks, nrows) == (2, 5)
        if bulk:
            mock_put_file.assert_not_awaited()
            mock_put_dir.assert_awaited_once()
            assert seen_during_put == [True, True]
        else:
            assert seen_during_put == [("part0.parquet", True), ("part1.parquet", True)]
            mock_put_dir.assert_not_awaited()


# ---------------------------------------------------------------------------
# pd_writer / make_pd_writer  (pandas_tools public wrappers)
# ---------------------------------------------------------------------------


def _stub_table(name="my_table", schema="PUBLIC"):
    t = MagicMock()
    t.name = name
    t.schema = schema
    return t


def _stub_sa_conn(sf_conn=None):
    """Mimic SQLAlchemy's conn.connection.connection → raw SF connection."""
    sa = MagicMock()
    sa.connection.connection = sf_conn or MagicMock()
    return sa


@pytest.fixture()
def _bypass_deps():
    """Bypass @requires_dependency checks and provide a fake pandas.DataFrame."""
    mock_pandas = MagicMock()
    mock_pandas.DataFrame = MagicMock
    with (
        patch("snowflake.connector._common.extras.check_dependency"),
        patch("snowflake.connector.pandas_tools.pandas", mock_pandas),
        patch("snowflake.connector.pandas_tools.sqlalchemy", MagicMock()),
    ):
        yield


class TestPdWriter:
    @pytest.fixture(autouse=True)
    def _deps(self, _bypass_deps):
        pass

    @patch("snowflake.connector.pandas_tools.write_pandas")
    def test_delegates_to_write_pandas(self, mock_wp):
        sf_conn = MagicMock()
        pd_writer(_stub_table(name="orders", schema="SALES"), _stub_sa_conn(sf_conn), ["A", "B"], [(1, 2)])

        kw = mock_wp.call_args.kwargs
        assert kw["conn"] is sf_conn
        assert kw["table_name"] == "ORDERS"
        assert kw["schema"] == "SALES"

    @patch("snowflake.connector.pandas_tools.write_pandas")
    def test_uppercases_table_name(self, mock_wp):
        pd_writer(_stub_table(name="lower"), _stub_sa_conn(), ["c"], [])
        assert mock_wp.call_args.kwargs["table_name"] == "LOWER"

    @patch("snowflake.connector.pandas_tools.write_pandas")
    def test_forwards_extra_kwargs(self, mock_wp):
        pd_writer(_stub_table(), _stub_sa_conn(), ["c"], [], parallel=8)
        assert mock_wp.call_args.kwargs["parallel"] == 8

    @pytest.mark.parametrize("forbidden", ["conn", "df", "table_name", "schema"])
    def test_rejects_reserved_kwargs(self, forbidden):
        with pytest.raises(ProgrammingError, match="cannot be passed to pd_writer"):
            pd_writer(_stub_table(), _stub_sa_conn(), ["c"], [], **{forbidden: "x"})


class TestMakePdWriter:
    @pytest.fixture(autouse=True)
    def _deps(self, _bypass_deps):
        pass

    @patch("snowflake.connector.pandas_tools.write_pandas")
    def test_returns_callable_that_delegates(self, mock_wp):
        writer = make_pd_writer(parallel=2)
        writer(_stub_table(), _stub_sa_conn(), ["c"], [])
        assert mock_wp.call_args.kwargs["parallel"] == 2

    @pytest.mark.parametrize("forbidden", ["table", "conn", "keys", "data_iter"])
    def test_rejects_reserved_kwargs(self, forbidden):
        with pytest.raises(ProgrammingError, match="cannot be passed to make_pd_writer"):
            make_pd_writer(**{forbidden: "x"})

    def test_rejects_all_pd_writer_positional_args(self):
        """Fail when pd_writer gains a positional arg not yet in make_pd_writer's reject list."""
        sig = inspect.signature(pd_writer)
        positional = [
            name for name, p in sig.parameters.items() if p.kind in (p.POSITIONAL_ONLY, p.POSITIONAL_OR_KEYWORD)
        ]
        assert positional, "pd_writer should have positional parameters"
        for name in positional:
            with pytest.raises(ProgrammingError, match="cannot be passed to make_pd_writer"):
                make_pd_writer(**{name: "sentinel"})


# ---------------------------------------------------------------------------
# write_arrow / async write_pandas & write_arrow wrappers
# ---------------------------------------------------------------------------


class TestWriteArrowAndAsyncWrappers:
    @pytest.mark.usefixtures("_bypass_deps")
    def test_sync_write_arrow_uses_arrow_provider_and_executes(self):
        _, mock_pa, _, _ = _mock_arrow()
        expected = WriteDataFrameResult(True, 1, 5, [("f", "LOADED")])
        with patch.object(_wpo, "pa", mock_pa), patch.object(_pt, "WriteDataFrameOperation") as mock_op:
            mock_op.return_value.execute.return_value = expected
            result = _pt.write_arrow(_mock_conn(), _mock_arrow_source(), "MY_TABLE", chunk_size=10)

        cfg = mock_op.call_args.args[0]
        assert isinstance(cfg.df_provider, WriteArrowStreamProvider)
        assert cfg.chunk_size == 10
        assert result == expected

    @pytest.mark.usefixtures("_bypass_deps")
    @pytest.mark.parametrize(
        "async_fn,provider_cls,factory",
        [
            (_aio_pt.write_pandas, WritePandasProvider, _mock_df),
            (_aio_pt.write_arrow, WriteArrowStreamProvider, _mock_arrow_source),
        ],
    )
    def test_async_wrappers_use_expected_provider_and_execute(self, async_fn, provider_cls, factory):
        _, mock_pa, _, _ = _mock_arrow()
        expected = WriteDataFrameResult(True, 1, 5, [("f", "LOADED")])
        with patch.object(_wpo, "pa", mock_pa), patch.object(_aio_pt, "_AsyncWriteDataFrameOperation") as mock_op:
            mock_op.return_value.execute = AsyncMock(return_value=expected)
            result = asyncio.run(async_fn(_mock_conn(), factory(), "MY_TABLE", chunk_size=7))

        cfg = mock_op.call_args.args[0]
        assert isinstance(cfg.df_provider, provider_cls)
        assert cfg.chunk_size == 7
        assert result == expected

    @pytest.mark.parametrize("write_fn", [_pt.write_arrow, _aio_pt.write_arrow])
    def test_write_arrow_checks_pyarrow_dependency(self, write_fn):
        with patch(
            "snowflake.connector._common.extras.check_dependency",
            side_effect=ProgrammingError(msg="missing pyarrow"),
        ) as mock_check:
            with pytest.raises(ProgrammingError, match="missing pyarrow"):
                write_fn(_mock_conn(), _mock_arrow_source(), "MY_TABLE")

        mock_check.assert_called_once_with(_extras.pyarrow)

    @pytest.mark.usefixtures("_bypass_deps")
    def test_sync_and_async_write_arrow_route_errors(self):
        conn = _mock_conn()
        with patch.object(_pt, "route_exception", wraps=_pt.route_exception) as mock_route:
            with pytest.raises(ProgrammingError, match="__arrow_c_stream__"):
                _pt.write_arrow(conn, object(), "MY_TABLE")
        assert mock_route.call_args.args[0] is conn

        with patch.object(_aio_pt, "route_exception", wraps=_aio_pt.route_exception) as mock_route:
            with pytest.raises(ProgrammingError, match="__arrow_c_stream__"):
                asyncio.run(_aio_pt.write_arrow(conn, object(), "MY_TABLE"))
        assert mock_route.call_args.args[0] is conn


# ---------------------------------------------------------------------------
# Sync / async write_pandas and write_arrow signature parity
# ---------------------------------------------------------------------------


class TestWritePandasSignatureParity:
    @pytest.mark.parametrize(
        "left,right",
        [
            (_pt.write_pandas, _aio_pt.write_pandas),
            (_pt.write_arrow, _aio_pt.write_arrow),
            (_pt.write_pandas, _pt.write_arrow),
        ],
    )
    def test_write_signatures_match(self, left, right):
        """Sync/async write_pandas and write_arrow must expose identical parameters."""
        left_spec = [(n, p.kind, p.default) for n, p in inspect.signature(left).parameters.items()]
        right_spec = [(n, p.kind, p.default) for n, p in inspect.signature(right).parameters.items()]
        assert left_spec == right_spec
