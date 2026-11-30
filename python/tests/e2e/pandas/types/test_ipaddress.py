"""IPADDRESS type tests for Universal Driver -- pandas consumer.

Mirrors every scenario in ``tests/definitions/shared/types/ipaddress.feature``
using ``cursor.fetch_pandas_all()`` / ``cursor.fetch_pandas_batches()``.

Row fetches return ``ipaddress.IPv4Address`` / ``IPv6Address``, but Arrow and
pandas results keep the address text: Arrow string -> pandas StringDtype
(pandas 3.0+) or object (pandas < 3.0). NULL -> NaN (StringDtype) or None (object).
Values are compared after ``ip_address()`` so the assertions do not depend on
the exact text the server sends. Servers that still return IPADDRESS columns as
TEXT skip this module.
"""

from __future__ import annotations

from ipaddress import IPv4Address, IPv6Address, ip_address

import pandas as pd
import pyarrow as pa
import pytest

from snowflake.connector.constants import FIELD_ID_TO_NAME
from tests.conftest import with_paramstyle
from tests.e2e.pandas.utils import (
    assert_string_dtypes,
    execute_and_fetch,
    execute_and_fetch_multiple_batches,
    get_column,
    get_row,
)
from tests.e2e.types.utils import (
    IPADDRESS_LARGE_RESULT_FIRST_ADDRESS,
    IPADDRESS_LARGE_RESULT_QUERY,
    IPADDRESS_LARGE_RESULT_SET_SIZE,
    NATIVE_IPADDRESS_SESSION,
    assert_sequential_values,
    skip_unless_native_ipaddress,
)


pytestmark = pytest.mark.skip_reference(
    reason="The reference driver returns IPADDRESS as str and cannot bind ipaddress objects (BD: ipaddress-native-type)"
)

BOUND_ADDRESSES = pytest.mark.parametrize(
    "value",
    [IPv4Address("172.16.0.1"), IPv6Address("fe80::1")],
    ids=["ipv4", "ipv6"],
)


@pytest.fixture(scope="module")
def connection(request, connection_factory):
    paramstyle = getattr(request, "param", None)
    with connection_factory(paramstyle=paramstyle, session_parameters=NATIVE_IPADDRESS_SESSION) as conn:
        skip_unless_native_ipaddress(conn)
        yield conn


def assert_ip_text(values: list, expected: list) -> None:
    """Assert pandas cells are address text (or NULL) equal to ``expected`` addresses."""
    assert len(values) == len(expected)
    for value, address in zip(values, expected, strict=True):
        if address is None:
            assert pd.isna(value)
        else:
            assert type(value) is str
            assert ip_address(value) == address


class TestFetchPandasIpAddressLiterals:
    def test_should_return_ip_address_objects(self, cursor):
        # Given Snowflake client is logged in
        pass

        # When Query "SELECT '192.168.0.1'::IPADDRESS, '2001:db8::1'::IPADDRESS, NULL::IPADDRESS" is executed
        sql = "SELECT '192.168.0.1'::IPADDRESS, '2001:db8::1'::IPADDRESS, NULL::IPADDRESS"
        df = execute_and_fetch(cursor, sql)
        cursor.execute(sql)
        table = cursor.fetch_arrow_all()

        # Then Result should contain IPv4 address 192.168.0.1, IPv6 address 2001:db8::1 and NULL
        expected = [IPv4Address("192.168.0.1"), IPv6Address("2001:db8::1"), None]
        assert_string_dtypes(df)
        assert_ip_text(get_row(df, 0), expected)
        assert [field.type for field in table.schema] == [pa.string()] * 3
        assert_ip_text([column[0].as_py() for column in table.columns], expected)

    def test_should_return_boundary_ip_addresses(self, cursor):
        # Given Snowflake client is logged in
        pass

        # When Query selecting the lowest and highest IPv4 and IPv6 addresses is executed
        df = execute_and_fetch(
            cursor,
            "SELECT '0.0.0.0'::IPADDRESS, '255.255.255.255'::IPADDRESS, '::'::IPADDRESS, "
            "'ffff:ffff:ffff:ffff:ffff:ffff:ffff:ffff'::IPADDRESS",
        )

        # Then Result should contain 0.0.0.0, 255.255.255.255, :: and ffff:ffff:ffff:ffff:ffff:ffff:ffff:ffff
        assert_string_dtypes(df)
        assert_ip_text(
            get_row(df, 0),
            [
                IPv4Address("0.0.0.0"),
                IPv4Address("255.255.255.255"),
                IPv6Address("::"),
                IPv6Address("ffff:ffff:ffff:ffff:ffff:ffff:ffff:ffff"),
            ],
        )

    def test_should_return_uncompressed_ipv6_literal_as_an_equal_address(self, cursor):
        # Given Snowflake client is logged in
        pass

        # When Query "SELECT '2001:0DB8:0000:0000:0000:0000:0000:0001'::IPADDRESS" is executed
        df = execute_and_fetch(cursor, "SELECT '2001:0DB8:0000:0000:0000:0000:0000:0001'::IPADDRESS")

        # Then Result should contain an IPv6 address equal to 2001:db8::1
        assert_string_dtypes(df)
        assert_ip_text(get_row(df, 0), [IPv6Address("2001:db8::1")])

    def test_should_describe_ipaddress_columns(self, cursor):
        # Given Snowflake client is logged in
        pass

        # When Query "SELECT '10.0.0.1'::IPADDRESS AS ip" is executed
        df = execute_and_fetch(cursor, "SELECT '10.0.0.1'::IPADDRESS AS ip")

        # Then Column metadata should report the IPADDRESS type
        assert [FIELD_ID_TO_NAME[col.type_code] for col in cursor.description] == ["IPADDRESS"]
        assert list(df.columns) == ["IP"]
        assert_string_dtypes(df)

    def test_should_download_large_result_set_with_multiple_chunks_for_ipaddress(self, cursor):
        # Given Snowflake client is logged in
        pass

        # When Query selecting 100000 sequential IPv4 addresses starting at 10.0.0.0 ordered by sequence is executed
        df = execute_and_fetch_multiple_batches(cursor, IPADDRESS_LARGE_RESULT_QUERY)

        # Then Result should span more than one result chunk
        assert len(cursor.get_result_batches()) > 1

        # And Result should contain the 100000 sequential IPv4 addresses in order
        assert_string_dtypes(df)
        values = get_column(df, 0)
        assert all(type(value) is str for value in values)
        assert_sequential_values(
            [IPv4Address(value) for value in values],
            IPADDRESS_LARGE_RESULT_SET_SIZE,
            transform=lambda i: IPADDRESS_LARGE_RESULT_FIRST_ADDRESS + i,
        )


class TestFetchPandasIpAddressTable:
    def test_should_select_ip_addresses_from_table(self, cursor, tmp_schema):
        # Given Snowflake client is logged in
        pass

        # And Table with IPADDRESS rows [(1, 192.168.0.1), (2, 2001:db8::1), (3, NULL)] exists
        table_name = f"{tmp_schema}.ipaddress_table"
        cursor.execute(f"CREATE OR REPLACE TEMPORARY TABLE {table_name} (id INT, ip IPADDRESS)")
        cursor.execute(f"INSERT INTO {table_name} VALUES (1, '192.168.0.1'), (2, '2001:db8::1'), (3, NULL)")

        # When Query "SELECT ip FROM <table> ORDER BY id" is executed
        df = execute_and_fetch(cursor, f"SELECT ip FROM {table_name} ORDER BY id")

        # Then Result should contain [192.168.0.1, 2001:db8::1, NULL] as IP addresses
        assert_string_dtypes(df)
        assert_ip_text(get_column(df, 0), [IPv4Address("192.168.0.1"), IPv6Address("2001:db8::1"), None])


@with_paramstyle("qmark")
class TestFetchPandasIpAddressBinding:
    @BOUND_ADDRESSES
    def test_should_round_trip_bound_ip_address(self, cursor, value):
        # Given Snowflake client is logged in
        pass

        # When Query "SELECT ?::IPADDRESS" is executed with a bound IPv4 or IPv6 address
        df = execute_and_fetch(cursor, "SELECT ?::IPADDRESS", (value,))

        # Then Result should contain the bound address
        assert_string_dtypes(df)
        assert_ip_text(get_row(df, 0), [value])

    def test_should_insert_ip_addresses_using_batch_binding(self, cursor, tmp_schema):
        # Given Snowflake client is logged in
        pass

        # And Table with an INT id column and an IPADDRESS column exists
        table_name = f"{tmp_schema}.ipaddress_bind_table"
        cursor.execute(f"CREATE OR REPLACE TEMPORARY TABLE {table_name} (id INT, ip IPADDRESS)")

        # When Rows [(1, 172.16.0.1), (2, fe80::1), (3, NULL)] are inserted with executemany using qmark binding
        inserted = [(1, IPv4Address("172.16.0.1")), (2, IPv6Address("fe80::1")), (3, None)]
        cursor.executemany(f"INSERT INTO {table_name} VALUES (?, ?)", inserted)

        # Then Query "SELECT id, ip FROM <table> ORDER BY id" should return the inserted rows
        df = execute_and_fetch(cursor, f"SELECT id, ip FROM {table_name} ORDER BY id")
        assert get_column(df, 0) == [1, 2, 3]
        assert_ip_text(get_column(df, 1), [ip for _, ip in inserted])


@with_paramstyle("pyformat")
class TestFetchPandasIpAddressClientSideBinding:
    @BOUND_ADDRESSES
    def test_should_round_trip_ip_address_bound_with_client_side_binding(self, cursor, value):
        # Given Snowflake client is logged in
        pass

        # When Query "SELECT %s::IPADDRESS" is executed with a bound IPv4 or IPv6 address using pyformat binding
        df = execute_and_fetch(cursor, "SELECT %s::IPADDRESS", (value,))

        # Then Result should contain the bound address
        assert_string_dtypes(df)
        assert_ip_text(get_row(df, 0), [value])
