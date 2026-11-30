"""IPADDRESS type tests for Universal Driver.

Every session sets ``IPADDRESS_RESULT_COLUMN_TYPE = 2`` so the server returns
native IPADDRESS result metadata. IPADDRESS values come back as
``ipaddress.IPv4Address`` / ``IPv6Address``. Servers that still return
IPADDRESS columns as TEXT skip this module.
"""

from __future__ import annotations

from ipaddress import IPv4Address, IPv6Address

import pytest

from snowflake.connector.constants import FIELD_ID_TO_NAME

from ...conftest import with_paramstyle
from .utils import (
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


class TestIpAddressResults:
    def test_should_return_ip_address_objects(self, execute_query):
        # Given Snowflake client is logged in
        pass

        # When Query "SELECT '192.168.0.1'::IPADDRESS, '2001:db8::1'::IPADDRESS, NULL::IPADDRESS" is executed
        row = execute_query(
            "SELECT '192.168.0.1'::IPADDRESS, '2001:db8::1'::IPADDRESS, NULL::IPADDRESS", single_row=True
        )

        # Then Result should contain IPv4 address 192.168.0.1, IPv6 address 2001:db8::1 and NULL
        assert row == (IPv4Address("192.168.0.1"), IPv6Address("2001:db8::1"), None)
        assert type(row[0]) is IPv4Address
        assert type(row[1]) is IPv6Address

    def test_should_return_boundary_ip_addresses(self, execute_query):
        # Given Snowflake client is logged in
        pass

        # When Query selecting the lowest and highest IPv4 and IPv6 addresses is executed
        row = execute_query(
            "SELECT '0.0.0.0'::IPADDRESS, '255.255.255.255'::IPADDRESS, '::'::IPADDRESS, "
            "'ffff:ffff:ffff:ffff:ffff:ffff:ffff:ffff'::IPADDRESS",
            single_row=True,
        )

        # Then Result should contain 0.0.0.0, 255.255.255.255, :: and ffff:ffff:ffff:ffff:ffff:ffff:ffff:ffff
        expected = (
            IPv4Address("0.0.0.0"),
            IPv4Address("255.255.255.255"),
            IPv6Address("::"),
            IPv6Address("ffff:ffff:ffff:ffff:ffff:ffff:ffff:ffff"),
        )
        assert row == expected
        assert [type(value) for value in row] == [type(value) for value in expected]

    def test_should_return_uncompressed_ipv6_literal_as_an_equal_address(self, execute_query):
        # Given Snowflake client is logged in
        pass

        # When Query "SELECT '2001:0DB8:0000:0000:0000:0000:0000:0001'::IPADDRESS" is executed
        (value,) = execute_query("SELECT '2001:0DB8:0000:0000:0000:0000:0000:0001'::IPADDRESS", single_row=True)

        # Then Result should contain an IPv6 address equal to 2001:db8::1
        assert type(value) is IPv6Address
        assert value == IPv6Address("2001:db8::1")

    def test_should_describe_ipaddress_columns(self, cursor):
        # Given Snowflake client is logged in
        pass

        # When Query "SELECT '10.0.0.1'::IPADDRESS AS ip" is executed
        cursor.execute("SELECT '10.0.0.1'::IPADDRESS AS ip")

        # Then Column metadata should report the IPADDRESS type
        assert [FIELD_ID_TO_NAME[col.type_code] for col in cursor.description] == ["IPADDRESS"]

    def test_should_download_large_result_set_with_multiple_chunks_for_ipaddress(self, cursor):
        # Given Snowflake client is logged in
        pass

        # When Query selecting 100000 sequential IPv4 addresses starting at 10.0.0.0 ordered by sequence is executed
        cursor.execute(IPADDRESS_LARGE_RESULT_QUERY)

        # Then Result should span more than one result chunk
        assert len(cursor.get_result_batches()) > 1

        # And Result should contain the 100000 sequential IPv4 addresses in order
        values = [row[0] for row in cursor.fetchall()]
        assert_sequential_values(
            values, IPADDRESS_LARGE_RESULT_SET_SIZE, transform=lambda i: IPADDRESS_LARGE_RESULT_FIRST_ADDRESS + i
        )
        assert all(type(value) is IPv4Address for value in values)


class TestIpAddressTable:
    def test_should_select_ip_addresses_from_table(self, execute_query, tmp_schema):
        # Given Snowflake client is logged in
        pass

        # And Table with IPADDRESS rows [(1, 192.168.0.1), (2, 2001:db8::1), (3, NULL)] exists
        table_name = f"{tmp_schema}.ipaddress_table"
        execute_query(f"CREATE OR REPLACE TEMPORARY TABLE {table_name} (id INT, ip IPADDRESS)")
        execute_query(f"INSERT INTO {table_name} VALUES (1, '192.168.0.1'), (2, '2001:db8::1'), (3, NULL)")

        # When Query "SELECT ip FROM <table> ORDER BY id" is executed
        rows = execute_query(f"SELECT ip FROM {table_name} ORDER BY id")

        # Then Result should contain [192.168.0.1, 2001:db8::1, NULL] as IP addresses
        assert rows == [(IPv4Address("192.168.0.1"),), (IPv6Address("2001:db8::1"),), (None,)]
        assert type(rows[0][0]) is IPv4Address
        assert type(rows[1][0]) is IPv6Address


@with_paramstyle("qmark")
class TestIpAddressBinding:
    @BOUND_ADDRESSES
    def test_should_round_trip_bound_ip_address(self, execute_query, value):
        # Given Snowflake client is logged in
        pass

        # When Query "SELECT ?::IPADDRESS" is executed with a bound IPv4 or IPv6 address
        row = execute_query("SELECT ?::IPADDRESS", (value,), single_row=True)

        # Then Result should contain the bound address
        assert row == (value,)
        assert type(row[0]) is type(value)

    def test_should_insert_ip_addresses_using_batch_binding(self, execute_query, executemany_insert, tmp_schema):
        # Given Snowflake client is logged in
        pass

        # And Table with an INT id column and an IPADDRESS column exists
        table_name = f"{tmp_schema}.ipaddress_bind_table"
        execute_query(f"CREATE OR REPLACE TEMPORARY TABLE {table_name} (id INT, ip IPADDRESS)")

        # When Rows [(1, 172.16.0.1), (2, fe80::1), (3, NULL)] are inserted with executemany using qmark binding
        inserted = [(1, IPv4Address("172.16.0.1")), (2, IPv6Address("fe80::1")), (3, None)]
        rows = executemany_insert(table_name, f"INSERT INTO {table_name} VALUES (?, ?)", inserted)

        # Then Query "SELECT id, ip FROM <table> ORDER BY id" should return the inserted rows
        assert rows == inserted
        assert [type(ip) for _, ip in rows] == [type(ip) for _, ip in inserted]


@with_paramstyle("pyformat")
class TestIpAddressClientSideBinding:
    @BOUND_ADDRESSES
    def test_should_round_trip_ip_address_bound_with_client_side_binding(self, execute_query, value):
        # Given Snowflake client is logged in
        pass

        # When Query "SELECT %s::IPADDRESS" is executed with a bound IPv4 or IPv6 address using pyformat binding
        row = execute_query("SELECT %s::IPADDRESS", (value,), single_row=True)

        # Then Result should contain the bound address
        assert row == (value,)
        assert type(row[0]) is type(value)
