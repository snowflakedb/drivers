"""Unit tests for the ``converter_class`` option and the converters in ``snowflake.connector.converter``."""

import asyncio
import json

from types import SimpleNamespace
from unittest.mock import AsyncMock, MagicMock, patch

import pytest

from snowflake.connector._internal.arrow_context import ArrowConverterContext
from snowflake.connector._internal.binding_converters import ParamStyle
from snowflake.connector._internal.connection_config_mixin import ConnectionConfigMixin
from snowflake.connector._internal.converting_iterator import wrap_async_row_iterator, wrap_row_iterator
from snowflake.connector._internal.cursor.result_metadata import ResultMetadata
from snowflake.connector.aio.cursor import SnowflakeCursor as AsyncSnowflakeCursor
from snowflake.connector.connection_config import ConnectionConfig
from snowflake.connector.constants import ARRAY, FIXED, OBJECT, VARIANT
from snowflake.connector.cursor import SnowflakeCursor
from snowflake.connector.errors import DataError, ProgrammingError


class VariantToDictConverter(ArrowConverterContext):
    deserialized_types = frozenset({VARIANT, OBJECT, ARRAY})
    serialized_types = (dict,)

    def deserialize(self, value, column):
        return json.loads(value) if isinstance(value, str) else value

    def serialize(self, value):
        return json.dumps(value)


def _column(name, type_code):
    return ResultMetadata(name, type_code, None, None, None, None, True)


DESCRIPTION = [_column("N", FIXED), _column("V", VARIANT), _column("O", OBJECT), _column("A", ARRAY)]


class FakeIterator:
    def __init__(self, rows):
        self._rows = list(rows)

    def __iter__(self):
        return self

    def __next__(self):
        if not self._rows:
            raise StopIteration
        return self._rows.pop(0)

    def fetch_many(self, size):
        rows, self._rows = self._rows[:size], self._rows[size:]
        return rows

    def fetch_all(self):
        return self.fetch_many(len(self._rows))


class FakeAsyncIterator:
    def __init__(self, rows):
        self._inner = FakeIterator(rows)

    async def __anext__(self):
        try:
            return next(self._inner)
        except StopIteration:
            raise StopAsyncIteration from None

    async def fetch_next(self, default=None):
        return next(self._inner, default)

    async def fetch_many(self, size):
        return self._inner.fetch_many(size)

    async def fetch_all(self):
        return self._inner.fetch_all()


ROW = (1, '{"a": 1}', '{"b": [1, 2]}', "[1, null]")
CONVERTED = (1, {"a": 1}, {"b": [1, 2]}, [1, None])


class TestColumnConverters:
    def test_base_context_has_no_converters(self):
        assert ArrowConverterContext()._column_converters(DESCRIPTION) is None

    def test_variant_to_dict_converts_semi_structured_columns_only(self):
        converters = VariantToDictConverter()._column_converters(DESCRIPTION)

        assert converters[0] is None
        assert all(conv is not None for conv in converters[1:])

    def test_variant_to_dict_leaves_non_text_values_unchanged(self):
        converter = VariantToDictConverter()

        assert converter.deserialize({"already": "parsed"}, DESCRIPTION[2]) == {"already": "parsed"}

    def test_custom_converter_deserializes_listed_types(self):
        class FixedAsText(ArrowConverterContext):
            deserialized_types = frozenset({FIXED})

            def deserialize(self, value, column):
                return f"{column.name}={value}"

        assert FixedAsText()._column_converters(DESCRIPTION)[0](7) == "N=7"

    def test_deserialize_exception_is_wrapped_as_data_error(self):
        class Boom(ArrowConverterContext):
            deserialized_types = frozenset({FIXED})

            def deserialize(self, value, column):
                raise ValueError("foreign text must not leak")

        converters = Boom()._column_converters(DESCRIPTION)
        with pytest.raises(DataError, match=r"Boom\.deserialize raised ValueError") as excinfo:
            converters[0](1)

        assert "foreign text must not leak" not in str(excinfo.value)
        assert isinstance(excinfo.value.__cause__, ValueError)

    def test_deserialize_driver_error_is_not_rewrapped(self):
        class Boom(ArrowConverterContext):
            deserialized_types = frozenset({FIXED})

            def deserialize(self, value, column):
                raise DataError("already a driver error")

        converters = Boom()._column_converters(DESCRIPTION)
        with pytest.raises(DataError, match="already a driver error"):
            converters[0](1)


class TestRowIteratorWrappers:
    def test_wrap_is_noop_without_converters(self):
        iterator = FakeIterator([ROW])

        assert wrap_row_iterator(iterator, ArrowConverterContext(), DESCRIPTION) is iterator

    def test_next_fetch_many_and_fetch_all(self):
        iterator = wrap_row_iterator(FakeIterator([ROW] * 4), VariantToDictConverter(), DESCRIPTION)

        assert next(iterator) == CONVERTED
        assert iterator.fetch_many(2) == [CONVERTED] * 2
        assert iterator.fetch_all() == [CONVERTED]

    def test_dict_rows_are_converted_by_position(self):
        row = dict(zip(["N", "V", "O", "A"], ROW, strict=False))
        iterator = wrap_row_iterator(FakeIterator([row]), VariantToDictConverter(), DESCRIPTION)

        assert next(iterator) == dict(zip(["N", "V", "O", "A"], CONVERTED, strict=False))

    def test_none_values_bypass_converters(self):
        iterator = wrap_row_iterator(FakeIterator([(None, None, None, None)]), VariantToDictConverter(), DESCRIPTION)

        assert next(iterator) == (None, None, None, None)

    def test_async_iterator(self):
        async def run():
            iterator = wrap_async_row_iterator(FakeAsyncIterator([ROW] * 4), VariantToDictConverter(), DESCRIPTION)
            return [
                await iterator.__anext__(),
                await iterator.fetch_next(),
                await iterator.fetch_many(1),
                await iterator.fetch_all(),
                await iterator.fetch_next("done"),
            ]

        assert asyncio.run(run()) == [CONVERTED, CONVERTED, [CONVERTED], [CONVERTED], "done"]


class TestConverterClassOption:
    def test_is_retained(self):
        config = ConnectionConfig.from_connection_args(user="u", converter_class=VariantToDictConverter)

        assert config.converter_class is VariantToDictConverter

    def test_logs_class_name_when_set(self):
        with patch("snowflake.connector._internal.connection_config_mixin.logger") as mock_logger:
            ConnectionConfig.from_connection_args(user="u", converter_class=VariantToDictConverter)

        mock_logger.debug.assert_called_with("using converter_class %s", "VariantToDictConverter")

    def test_is_python_only(self):
        assert "converter_class" in ConnectionConfigMixin._PYTHON_ONLY

    @pytest.mark.parametrize("value", [object, "VariantToDictConverter", VariantToDictConverter()])
    def test_rejects_non_converter_classes(self, value):
        with pytest.raises(ProgrammingError, match="Invalid converter_class parameter"):
            ConnectionConfig.from_connection_args(user="u", converter_class=value)

    def test_for_connection_uses_configured_class(self):
        class Connection:
            config = ConnectionConfig.from_connection_args(user="u", converter_class=VariantToDictConverter)
            _session_parameters = None

        assert type(ArrowConverterContext._for_connection(Connection())) is VariantToDictConverter


class TestSerializeParameters:
    @pytest.mark.parametrize("params", [(1, {"a": 1}), [1, {"a": 1}], {"p": {"a": 1}}])
    def test_base_context_returns_params_unchanged(self, params):
        assert ArrowConverterContext()._serialize_parameters(params) is params

    def test_serializes_values_of_serialized_types_in_a_sequence(self):
        converted = VariantToDictConverter()._serialize_parameters([{"a": 1}, "text", 2, None])

        assert converted == ['{"a": 1}', "text", 2, None]

    def test_serializes_mapping_values_and_keeps_keys(self):
        converted = VariantToDictConverter()._serialize_parameters({"v": {"a": 1}, "n": 2})

        assert converted == {"v": '{"a": 1}', "n": 2}

    def test_serializes_list_elements_not_the_list(self):
        converted = VariantToDictConverter()._serialize_parameters([[{"a": 1}, None, {"b": 2}], [1, 2, 3]])

        assert converted == [['{"a": 1}', None, '{"b": 2}'], [1, 2, 3]]

    def test_keeps_the_type_of_the_parameters(self):
        assert VariantToDictConverter()._serialize_parameters(({"a": 1},)) == ('{"a": 1}',)
        assert isinstance(VariantToDictConverter()._serialize_parameters([{"a": 1}]), list)

    def test_serializes_tuple_elements_of_an_in_clause(self):
        converted = VariantToDictConverter()._serialize_parameters([({"a": 1}, {"b": 2})])

        assert converted == [('{"a": 1}', '{"b": 2}')]

    def test_a_str_pair_is_a_type_hint_not_a_tuple_of_values(self):
        class Upper(ArrowConverterContext):
            serialized_types = (str,)

            def serialize(self, value):
                return value.upper()

        assert Upper()._serialize_parameters([("a", "b")]) == [("a", "B")]

    def test_list_is_serialized_only_as_a_row_value_of_a_transposed_column(self):
        class Seen(ArrowConverterContext):
            serialized_types = (list,)
            seen: list = []

            def serialize(self, value):
                self.seen.append(value)
                return str(value)

        converter = Seen()
        # execute: a top-level list is an array binding, serialize sees its elements
        assert converter._serialize_parameters([[1, 2]]) == [[1, 2]]
        assert converter.seen == []
        # executemany: rows are transposed to one list per column, so a list row value reaches serialize
        assert converter._serialize_parameters([[[1, 2], [3]]]) == [["[1, 2]", "[3]"]]
        assert converter.seen == [[1, 2], [3]]

    def test_serializes_type_hint_value_and_keeps_type(self):
        converted = VariantToDictConverter()._serialize_parameters([("TEXT", {"a": 1}), ("TEXT", None)])

        assert converted == [("TEXT", '{"a": 1}'), ("TEXT", None)]

    def test_none_bypasses_serialize(self):
        class AnyToText(ArrowConverterContext):
            serialized_types = (object,)

            def serialize(self, value):
                return str(value)

        assert AnyToText()._serialize_parameters([None, 1]) == [None, "1"]

    def test_serialize_exception_is_wrapped_as_programming_error(self):
        class Boom(ArrowConverterContext):
            serialized_types = (dict,)

            def serialize(self, value):
                raise ValueError("foreign text must not leak")

        with pytest.raises(ProgrammingError, match=r"Boom\.serialize raised ValueError") as excinfo:
            Boom()._serialize_parameters([{"a": 1}])

        assert "foreign text must not leak" not in str(excinfo.value)
        assert isinstance(excinfo.value.__cause__, ValueError)

    def test_serialize_driver_error_is_not_rewrapped(self):
        class Boom(ArrowConverterContext):
            serialized_types = (dict,)

            def serialize(self, value):
                raise DataError("already a driver error")

        with pytest.raises(DataError, match="already a driver error"):
            Boom()._serialize_parameters([{"a": 1}])


def _cursor(paramstyle, converter_class=VariantToDictConverter):
    connection = MagicMock()
    connection.config = ConnectionConfig.from_connection_args(user="u", converter_class=converter_class)
    connection.paramstyle = paramstyle
    connection.is_closed.return_value = False
    connection._interpolate_empty_sequences = False
    return SnowflakeCursor(connection)


class TestBindingCallSites:
    def test_prepare_query_serializes_qmark_parameters(self):
        query, bindings = _cursor(ParamStyle.QMARK)._prepare_query("select parse_json(?)", [{"a": 1}])

        assert (query, bindings) == ("select parse_json(?)", ['{"a": 1}'])

    def test_prepare_query_serializes_pyformat_parameters(self):
        query, bindings = _cursor(ParamStyle.PYFORMAT)._prepare_query("select parse_json(%(v)s)", {"v": {"a": "it's"}})

        assert (query, bindings) == ("""select parse_json('{"a": "it\\'s"}')""", None)

    def test_prepare_query_leaves_parameters_unchanged_without_converter_class(self):
        params = [1]

        _, bindings = _cursor(ParamStyle.QMARK, converter_class=None)._prepare_query("select ?", params)

        assert bindings is params

    def test_rewrite_multirow_insert_serializes_each_row(self):
        rewritten = _cursor(ParamStyle.FORMAT)._rewrite_multirow_insert(
            "insert into t values (%s, %s)", [(1, {"a": 1}), (2, None)]
        )

        assert rewritten == """insert into t values (1, '{"a": 1}'),(2, NULL)"""


def _bound(cursor, operation, params):
    """What ``cursor`` would send for ``params``: the SQL and the bindings after ``_prepare_query``."""
    return cursor._prepare_query(operation, params)


ROWS = [({"a": 1}, "x"), ({"b": 2}, "y")]


class TestExecutemanyCallSites:
    """``executemany`` serializes on all of its paths: multi-row rewrite, array binding and per-row."""

    @staticmethod
    def _sync_cursor(paramstyle, array_bind_supported=True):
        cursor = _cursor(paramstyle)
        executed = []
        cursor.execute = lambda op, params=None, **kw: executed.append(_bound(cursor, op, params)) or cursor
        cursor._execute = lambda op, params=None, **kw: executed.append(_bound(cursor, op, params))
        cursor._prepare = lambda *a, **kw: SimpleNamespace(array_bind_supported=array_bind_supported)
        cursor._query_result = SimpleNamespace(rowcount=1)
        cursor.reset = lambda *a, **kw: None
        return cursor, executed

    def test_client_side_insert_is_rewritten_with_serialized_values(self):
        cursor, executed = self._sync_cursor(ParamStyle.FORMAT)

        cursor.executemany("insert into t values (%s, %s)", ROWS)

        assert executed == [("""insert into t values ('{"a": 1}', 'x'),('{"b": 2}', 'y')""", None)]

    def test_array_binding_serializes_the_transposed_columns(self):
        cursor, executed = self._sync_cursor(ParamStyle.QMARK)

        with patch("snowflake.connector.cursor._base.statement"):
            cursor.executemany("insert into t values (?, ?)", ROWS)

        assert executed == [("insert into t values (?, ?)", [['{"a": 1}', '{"b": 2}'], ["x", "y"]])]

    def test_per_row_fallback_serializes_each_row(self):
        cursor, executed = self._sync_cursor(ParamStyle.QMARK, array_bind_supported=False)

        with patch("snowflake.connector.cursor._base.statement"):
            cursor.executemany("update t set v = ? where k = ?", ROWS)

        assert executed == [
            ("update t set v = ? where k = ?", ('{"a": 1}', "x")),
            ("update t set v = ? where k = ?", ('{"b": 2}', "y")),
        ]

    def test_without_converter_class_rows_are_untouched(self):
        cursor = _cursor(ParamStyle.QMARK, converter_class=None)

        assert _bound(cursor, "insert into t values (?)", [{"a": 1}])[1] == [{"a": 1}]


class TestAsyncExecutemanyCallSites:
    @staticmethod
    def _async_cursor(paramstyle, array_bind_supported=True):
        connection = MagicMock()
        connection.config = ConnectionConfig.from_connection_args(user="u", converter_class=VariantToDictConverter)
        connection.paramstyle = paramstyle
        connection.is_closed.return_value = False
        connection._interpolate_empty_sequences = False
        cursor = AsyncSnowflakeCursor(connection)
        executed = []

        async def execute(op, params=None, **kw):
            executed.append(_bound(cursor, op, params))
            return cursor

        async def execute_one(op, params=None, **kw):
            executed.append(_bound(cursor, op, params))

        async def prepare(*a, **kw):
            return SimpleNamespace(array_bind_supported=array_bind_supported)

        cursor.execute = execute
        cursor._execute = execute_one
        cursor._prepare = prepare
        cursor._query_result = SimpleNamespace(rowcount=1)
        cursor.reset = lambda *a, **kw: None
        return cursor, executed

    def test_client_side_insert_is_rewritten_with_serialized_values(self):
        cursor, executed = self._async_cursor(ParamStyle.FORMAT)

        asyncio.run(cursor.executemany("insert into t values (%s, %s)", ROWS))

        assert executed == [("""insert into t values ('{"a": 1}', 'x'),('{"b": 2}', 'y')""", None)]

    def test_array_binding_serializes_the_transposed_columns(self):
        cursor, executed = self._async_cursor(ParamStyle.QMARK)

        with patch("snowflake.connector.aio.cursor._base.async_statement", MagicMock()) as stmt:
            stmt.return_value.__aenter__ = AsyncMock()
            stmt.return_value.__aexit__ = AsyncMock(return_value=False)
            asyncio.run(cursor.executemany("insert into t values (?, ?)", ROWS))

        assert executed == [("insert into t values (?, ?)", [['{"a": 1}', '{"b": 2}'], ["x", "y"]])]

    def test_per_row_fallback_serializes_each_row(self):
        cursor, executed = self._async_cursor(ParamStyle.QMARK, array_bind_supported=False)

        with patch("snowflake.connector.aio.cursor._base.async_statement", MagicMock()) as stmt:
            stmt.return_value.__aenter__ = AsyncMock()
            stmt.return_value.__aexit__ = AsyncMock(return_value=False)
            asyncio.run(cursor.executemany("update t set v = ? where k = ?", ROWS))

        assert executed == [
            ("update t set v = ? where k = ?", ('{"a": 1}', "x")),
            ("update t set v = ? where k = ?", ('{"b": 2}', "y")),
        ]
