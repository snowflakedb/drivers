"""Utility functions for type tests."""

from __future__ import annotations

import json

from collections.abc import Iterable
from datetime import datetime, time
from datetime import tzinfo as tzinfo_type
from ipaddress import IPv4Address
from math import isinf, isnan
from typing import Any

import pytest

from snowflake.connector.constants import FIELD_ID_TO_NAME


# Makes the server return native IPADDRESS result metadata instead of TEXT.
NATIVE_IPADDRESS_SESSION = {"IPADDRESS_RESULT_COLUMN_TYPE": 2}


def skip_unless_native_ipaddress(connection) -> None:
    """Skip when the server still returns IPADDRESS columns as TEXT.

    ``IPADDRESS_RESULT_COLUMN_TYPE`` ships in GS 10.41. Older deployments ignore
    the session parameter and keep sending TEXT metadata, which is what the JDBC
    IPADDRESS e2e suite already skips on.
    """
    with connection.cursor() as cursor:
        cursor.execute("SELECT '10.0.0.1'::IPADDRESS")
        if FIELD_ID_TO_NAME[cursor.description[0].type_code] != "IPADDRESS":
            pytest.skip("server returns IPADDRESS columns as TEXT")


IPADDRESS_LARGE_RESULT_SET_SIZE = 100_000
IPADDRESS_LARGE_RESULT_FIRST_ADDRESS = IPv4Address("10.0.0.0")
IPADDRESS_LARGE_RESULT_QUERY = (
    "SELECT (10 || '.' || FLOOR(n / 65536) || '.' || (FLOOR(n / 256) % 256) || '.' || (n % 256))::IPADDRESS "
    "FROM (SELECT ROW_NUMBER() OVER (ORDER BY seq8()) - 1 AS n "
    f"FROM TABLE(GENERATOR(ROWCOUNT => {IPADDRESS_LARGE_RESULT_SET_SIZE}))) "
    "ORDER BY n"
)


def parse_json_value(value: str | None) -> Any:
    """Parse a JSON string value returned by Snowflake, returning None for SQL NULLs."""
    if value is None:
        return None
    return json.loads(value)


def assert_geojson(value: str, expected_type: str, expected_coords: list) -> None:
    """Parse a GeoJSON string and assert it has the expected type and coordinates."""
    geo = json.loads(value)
    assert geo["type"] == expected_type
    assert geo["coordinates"] == expected_coords


# Minimum normalized positive value (smallest normal number)
# Used for tolerance selection in float comparisons
FLOAT_MIN_NORMAL = 2.2250738585072014e-308


def assert_type(values: Iterable, expected_type: type, can_be_none: bool = False) -> None:
    """Assert all values in an iterable are of the expected type.

    Args:
        values: Iterable of values to check.
        expected_type: The expected type for all values.
        can_be_none: If True, None values are allowed.
    """
    for i, value in enumerate(values):
        if can_be_none and value is None:
            continue
        assert isinstance(value, expected_type), (
            f"Value at index {i} should be {expected_type.__name__}, got {type(value).__name__}"
        )


def assert_datetime_type(values: Iterable, can_be_none: bool = False) -> None:
    """Assert all values are datetime instances."""
    for i, value in enumerate(values):
        if can_be_none and value is None:
            continue
        assert isinstance(value, datetime), f"Value at index {i} should be datetime, got {type(value).__name__}"


def iana_tz_name(tzinfo: tzinfo_type | None) -> str | None:
    """Resolve an IANA timezone name from tzinfo.

    ``pytz`` exposes ``tzinfo.zone``; :class:`zoneinfo.ZoneInfo` (often used by
    pandas for ``datetime64[ns, tz]`` scalars) exposes ``tzinfo.key`` instead.
    Fixed-offset tzinfos typically have neither.
    """
    if tzinfo is None:
        return None
    zone = getattr(tzinfo, "zone", None)
    if isinstance(zone, str) and zone:
        return zone
    key = getattr(tzinfo, "key", None)
    if isinstance(key, str) and key:
        return key
    return None


def assert_timezone(values: Iterable, expected_tz: str | None, can_be_none: bool = False) -> None:
    """Assert all values have the expected timezone.

    When expected_tz is set, every value must carry matching tzinfo.
    When expected_tz is None, every value must be naive (tzinfo is None).
    """
    for i, value in enumerate(values):
        if can_be_none and value is None:
            continue
        if expected_tz:
            assert value.tzinfo is not None, f"Value at index {i} should have timezone info (tzinfo is None)"
            actual_tz = iana_tz_name(value.tzinfo)
            assert actual_tz == expected_tz, (
                f"Value at index {i}: expected tz '{expected_tz}', got '{actual_tz}' (tzinfo={value.tzinfo!r})"
            )
        else:
            assert value.tzinfo is None, f"Value at index {i} should not have timezone info, got {value.tzinfo}"


def assert_float_equal(actual: float, expected: float | None, msg: str = "") -> None:
    """Assert two float values are equal within appropriate tolerance.

    Selects comparison strategy based on IEEE 754 value magnitude:
    - Subnormal (|x| < 2.2e-308): absolute tolerance 1e-325
    - Large (|x| > 1e10): relative tolerance 1e-14
    - Regular: absolute tolerance 1e-10
    """
    error_msg = msg or f"Expected {expected}, got {actual}"

    # None
    if expected is None:
        assert actual is None, error_msg
        return
    # NaN
    if isnan(expected):
        assert isnan(actual), error_msg
        return
    # inf, -inf
    if isinf(expected):
        assert actual == expected, error_msg
        return

    abs_expected = abs(expected)
    diff = abs(actual - expected)

    # Subnormal range (very small numbers near minimum representable)
    if abs_expected < FLOAT_MIN_NORMAL:
        assert diff <= 1e-325, error_msg
    # Large values - use relative tolerance for ~15 digit precision
    elif abs_expected > 1e10:
        assert diff <= abs_expected * 1e-14, error_msg
    # Regular values - absolute tolerance
    else:
        assert diff < 1e-10, error_msg


def floats_equal(actual: float, expected: float) -> bool:
    """Check if two float values are equal within appropriate tolerance.

    This is a non-asserting version of assert_float_equal for use as a comparator.
    """
    if expected is None:
        return actual is None
    if isnan(expected):
        return isnan(actual)
    if isinf(expected):
        return actual == expected

    abs_expected = abs(expected)
    diff = abs(actual - expected)

    if abs_expected < FLOAT_MIN_NORMAL:
        return diff <= 1e-325
    elif abs_expected > 1e10:
        return diff <= abs_expected * 1e-14
    else:
        return diff < 1e-10


def assert_floats_equal(actual: Iterable[float], expected: Iterable[float]) -> None:
    """Assert two iterables of float values are equal element-wise.

    Calls assert_float_equal on consecutive elements.
    """
    actual_list = list(actual)
    expected_list = list(expected)
    assert len(actual_list) == len(expected_list), f"Length mismatch: {len(actual_list)} != {len(expected_list)}"
    for i, (a, e) in enumerate(zip(actual_list, expected_list, strict=True)):
        assert_float_equal(a, e, f"Mismatch at index {i}: expected {e}, got {a}")


def assert_sequential_values(
    values: list,
    expected_count: int,
    start: int = 0,
    transform=None,
    compare=None,
) -> None:
    """Assert values are sequential integers, optionally transformed.

    This is an efficient alternative to `assert values == [transform(i) for i in range(count)]`
    which avoids pytest's expensive diff computation on large lists.

    Args:
        values: List of values to check.
        expected_count: Expected number of elements.
        start: Starting value for the sequence (default 0).
        transform: Optional function to transform expected values (e.g., float, Decimal).
                   If None, compares against raw integers.
        compare: Optional comparison function (actual, expected) -> bool.
                 If None, uses equality (==). Use for float tolerance comparisons.

    Raises:
        AssertionError: If length doesn't match or any value doesn't match expected.
    """
    assert len(values) == expected_count, f"Length mismatch: expected {expected_count}, got {len(values)}"

    for i, actual in enumerate(values):
        expected = start + i
        if transform is not None:
            expected = transform(expected)

        if compare is not None:
            is_equal = compare(actual, expected)
        else:
            is_equal = actual == expected

        if not is_equal:
            raise AssertionError(f"Value mismatch at index {i}: expected {expected!r}, got {actual!r}")


def millis_to_time(ms: int) -> time:
    """Convert an integer number of milliseconds since midnight to a time object."""
    seconds, millis = divmod(ms, 1000)
    minutes, secs = divmod(seconds, 60)
    hours, mins = divmod(minutes, 60)
    return time(hours, mins, secs, millis * 1000)


def batch_insert(execute_query, table_name, values, quote_strings: bool = False) -> None:
    """Execute a batch INSERT INTO table VALUES (v1), (v2), ... statement.

    Args:
        execute_query: Function to execute SQL queries.
        table_name: Name of the table to insert into.
        values: Iterable of values to insert (one column per row).
        quote_strings: If True, use repr() to quote string values for SQL.
    """

    def format_value(v):
        if v is None:
            return "NULL"
        return repr(v) if quote_strings else str(v)

    values_str = ", ".join(f"({format_value(v)})" for v in values)
    execute_query(f"INSERT INTO {table_name} VALUES {values_str}")
