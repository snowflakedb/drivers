"""Arrow converter context for type conversions.

This module is based on the original snowflake-connector-python arrow_context.py
and provides Python helper functions for Arrow conversions in the C++ converters.
"""

from __future__ import annotations

import decimal

from collections.abc import Callable, Mapping
from datetime import UTC, datetime, timedelta, tzinfo
from functools import partial
from sys import byteorder
from typing import TYPE_CHECKING, Any, ClassVar

import pytz

from .._common.extras import MissingOptionalDependency, tzlocal
from .._common.extras import numpy as np
from ..errors import DataError, Error, ProgrammingError
from .binding_converters import is_type_hint
from .logging import get_logger


if TYPE_CHECKING:
    from collections.abc import Sequence

    from numpy import datetime64, float64, int64, timedelta64

    from ..aio.connection import Connection as AsyncConnection
    from ..connection import Connection
    from .cursor.result_metadata import ResultMetadata


ZERO_EPOCH = datetime.fromtimestamp(0, UTC).replace(tzinfo=None)
PARAMETER_TIMEZONE = "TIMEZONE"
logger = get_logger(__name__)


def _generate_tzinfo_from_tzoffset(tzoffset_minutes: int) -> tzinfo:
    """Generate tzinfo object from tzoffset."""
    return pytz.FixedOffset(tzoffset_minutes)


def interval_year_month_to_string(interval: int, scale: int) -> str:
    """Convert a year-month interval to a string.

    Args:
        interval: The year-month interval value in months.
        scale: The scale of the interval which represents subtype as follows:
            0: INTERVAL YEAR TO MONTH
            1: INTERVAL YEAR
            2: INTERVAL MONTH

    Returns:
        The string representation of the interval.
    """
    sign = "+" if interval >= 0 else "-"
    interval = abs(interval)
    if scale == 2:  # INTERVAL MONTH
        return f"{sign}{interval}"
    years = interval // 12
    if scale == 1:  # INTERVAL YEAR
        return f"{sign}{years}"
    # INTERVAL YEAR TO MONTH
    months = interval % 12
    return f"{sign}{years}-{months:02}"


class ArrowConverterContext:
    """Python helper functions for arrow conversions.

    Windows timestamp functions are necessary because Windows cannot handle -ve timestamps.
    Putting the OS check into the non-windows function would probably take up more CPU cycles then
    just deciding this at compile time.
    """

    def __init__(
        self,
        timezone: str | None = None,
        *,
        timezone_supplier: Callable[[], str | None] | None = None,
    ) -> None:
        # An explicit ``timezone`` takes precedence and marks the value resolved.
        # Otherwise, ``timezone_supplier`` (if any) is invoked lazily on first access.
        self._tz_value = timezone
        self._tz_supplier = timezone_supplier if timezone is None else None

    @classmethod
    def create(cls, connection: Connection | AsyncConnection) -> ArrowConverterContext:
        """Create a context whose timezone resolves lazily from the session."""
        return cls(
            timezone_supplier=lambda: connection._session_parameters._get_string(PARAMETER_TIMEZONE),
        )

    @classmethod
    def _for_connection(cls, connection: Connection | AsyncConnection) -> ArrowConverterContext:
        """Create the context for ``connection``, honouring its ``converter_class`` option."""
        converter_class = connection.config.converter_class
        return (converter_class or cls).create(connection)

    @property
    def _timezone(self) -> str | None:
        """Resolved session timezone, invoking the supplier once on first read.

        Named ``_timezone`` because the C++ table iterator reads this attribute
        directly via ``PyObject_GetAttrString(context, "_timezone")``.
        """
        supplier = self._tz_supplier
        if supplier is not None:
            self._tz_value = supplier()
            self._tz_supplier = None
        return self._tz_value

    @property
    def timezone(self) -> str | None:
        return self._timezone

    @timezone.setter
    def timezone(self, tz: str | None) -> None:
        self._tz_value = tz
        self._tz_supplier = None

    def __getstate__(self) -> dict[str, Any]:
        # resolve timezone before pickling
        return {"timezone": self._timezone}

    def __setstate__(self, state: dict[str, Any]) -> None:
        self._tz_value = state.get("timezone")
        self._tz_supplier = None

    deserialized_types: ClassVar[frozenset[int]] = frozenset()
    """Type codes of the columns whose fetched values pass through :meth:`deserialize`."""

    def deserialize(self, value: Any, column: ResultMetadata) -> Any:
        """Convert a fetched, non-NULL ``value`` of ``column`` whose type is in ``deserialized_types``.

        ``value`` is what the Arrow iterator produced for the column. NULLs bypass this method.
        """
        return value

    def _call_or_wrap(
        self, method: Callable[..., Any], error_cls: type[Error], suffix: str, *args: Any, **kwargs: Any
    ) -> Any:
        """Call a user-overridable converter method, wrapping non-driver exceptions in ``error_cls``."""
        try:
            return method(*args, **kwargs)
        except Error:
            raise
        except Exception as err:
            raise error_cls(f"{type(self).__name__}.{method.__name__} raised {type(err).__name__}{suffix}") from err

    def _deserialize_or_error(self, value: Any, column: ResultMetadata) -> Any:
        return self._call_or_wrap(
            self.deserialize, DataError, ". Fix the converter or handle the error in deserialize.", value, column
        )

    def _column_converters(self, description: Sequence[ResultMetadata]) -> list[Callable[[Any], Any] | None] | None:
        """Return one converter per column of ``description``, or ``None`` when no column is deserialized."""
        converters: list[Callable[[Any], Any] | None] = [
            partial(self._deserialize_or_error, column=c) if c.type_code in self.deserialized_types else None
            for c in description
        ]
        return converters if any(c is not None for c in converters) else None

    serialized_types: ClassVar[tuple[type, ...]] = ()
    """Python types of the bind parameters that pass through :meth:`serialize`, matched with ``isinstance``."""

    def serialize(self, value: Any) -> Any:
        """Convert a non-NULL bind ``value`` that is an instance of one of ``serialized_types``.

        The result is bound as if the caller had passed it, so it must be a type the driver
        binds natively (str, int, float, bool, bytes, Decimal, date/datetime/time/timedelta).
        A ``list`` or ``tuple`` parameter is an array binding or an IN-clause expansion, so its
        elements are passed here, not the container itself. With ``executemany`` array binding the
        parameters are transposed into one list per column first, so a ``list`` row value is
        passed here when ``list`` is in ``serialized_types``. A ``("TYPE", value)`` hint passes only ``value``
        and keeps the explicit type.
        """
        return value

    def _serialize_or_error(self, value: Any) -> Any:
        return self._call_or_wrap(
            self.serialize,
            ProgrammingError,
            " while converting a bind parameter. Fix the converter or handle the error in serialize.",
            value,
        )

    def _serialize_scalar(self, value: Any) -> Any:
        if is_type_hint(value):
            snowflake_type, raw_value = value
            return snowflake_type, self._serialize_scalar(raw_value)
        if value is not None and isinstance(value, self.serialized_types):
            return self._serialize_or_error(value)
        return value

    def _serialize_value(self, value: Any) -> Any:
        # A list is an array binding and a tuple is an IN-clause expansion: walk their elements.
        if isinstance(value, list):
            return [self._serialize_scalar(v) for v in value]
        if isinstance(value, tuple) and not is_type_hint(value):
            return tuple(self._serialize_scalar(v) for v in value)
        return self._serialize_scalar(value)

    def _serialize_parameters(self, params: Any) -> Any:
        """Return a serialized copy of ``params`` (mapping, list or tuple), or ``params`` when ``serialized_types`` is empty."""
        if not self.serialized_types:
            return params
        if isinstance(params, Mapping):
            return {key: self._serialize_value(value) for key, value in params.items()}
        converted = [self._serialize_value(value) for value in params]
        return converted if isinstance(params, list) else tuple(converted)

    def _get_session_tz(self) -> tzinfo:
        """Get the session timezone or use the local computer's timezone."""
        try:
            tz = "UTC" if not self.timezone else str(self.timezone)
            return pytz.timezone(tz)
        except pytz.exceptions.UnknownTimeZoneError:
            logger.warning("converting to tzinfo failed")
            if not isinstance(tzlocal, MissingOptionalDependency):
                return tzlocal.get_localzone()  # type: ignore[no-any-return]
            else:
                return UTC

    def TIMESTAMP_TZ_to_python(self, epoch: int, microseconds: int, tz: int) -> datetime:
        tzinfo = _generate_tzinfo_from_tzoffset(tz - 1440)
        return datetime.fromtimestamp(epoch, tz=tzinfo) + timedelta(microseconds=microseconds)

    def TIMESTAMP_TZ_to_python_windows(self, epoch: int, microseconds: int, tz: int) -> datetime:
        tzinfo = _generate_tzinfo_from_tzoffset(tz - 1440)
        t = ZERO_EPOCH + timedelta(seconds=epoch, microseconds=microseconds)
        if pytz.utc != tzinfo:
            offset = tzinfo.utcoffset(t)
            if offset is not None:
                t += offset
        return t.replace(tzinfo=tzinfo)

    def TIMESTAMP_NTZ_to_python(self, epoch: int, microseconds: int) -> datetime:
        return datetime.fromtimestamp(epoch, UTC).replace(tzinfo=None) + timedelta(microseconds=microseconds)

    def TIMESTAMP_NTZ_to_python_windows(self, epoch: int, microseconds: int) -> datetime:
        return ZERO_EPOCH + timedelta(seconds=epoch, microseconds=microseconds)

    def TIMESTAMP_LTZ_to_python(self, epoch: int, microseconds: int) -> datetime:
        tzinfo = self._get_session_tz()
        # Integer Arrow timestamps can carry the entire epoch in microseconds.
        # Resolve the local offset after moving to the target UTC second.
        if not 0 <= microseconds < 1_000_000 and tzinfo is not pytz.UTC and tzinfo is not UTC:
            seconds, microseconds = divmod(microseconds, 1_000_000)
            return datetime.fromtimestamp(epoch + seconds, tz=tzinfo).replace(microsecond=microseconds)
        return datetime.fromtimestamp(epoch, tz=tzinfo) + timedelta(microseconds=microseconds)

    def TIMESTAMP_LTZ_to_python_windows(self, epoch: int, microseconds: int) -> datetime:
        tzinfo = self._get_session_tz()
        ts = ZERO_EPOCH + timedelta(seconds=epoch, microseconds=microseconds)
        return pytz.utc.localize(ts, is_dst=False).astimezone(tzinfo)

    def REAL_to_numpy_float64(self, py_double: float) -> float64:
        return np.float64(py_double)  # type: ignore[no-any-return]

    def FIXED_to_numpy_int64(self, py_long: int) -> int64:
        return np.int64(py_long)  # type: ignore[no-any-return]

    def FIXED_to_numpy_float64(self, py_long: int, scale: int) -> float64:
        return np.float64(decimal.Decimal(py_long).scaleb(-scale))  # type: ignore[no-any-return]

    def DATE_to_numpy_datetime64(self, py_days: int) -> datetime64:
        return np.datetime64(py_days, "D")  # type: ignore[no-any-return]

    def TIMESTAMP_NTZ_ONE_FIELD_to_numpy_datetime64(self, value: int, scale: int) -> datetime64:
        nanoseconds = int(decimal.Decimal(value).scaleb(9 - scale))
        return np.datetime64(nanoseconds, "ns")  # type: ignore[no-any-return]

    def TIMESTAMP_NTZ_TWO_FIELD_to_numpy_datetime64(self, epoch: int, fraction: int) -> datetime64:
        nanoseconds = int(decimal.Decimal(epoch).scaleb(9) + decimal.Decimal(fraction))
        return np.datetime64(nanoseconds, "ns")  # type: ignore[no-any-return]

    def DECIMAL128_to_decimal_or_int(self, int128_bytes: bytes, scale: int) -> decimal.Decimal | int:
        """When scale=0 (integer), returns Python int. When scale>0 (decimal), returns Python Decimal.

        Large scale integers (int128) fall back here as they're not supported by native C++ conversion.
        """
        int128 = int.from_bytes(int128_bytes, byteorder=byteorder, signed=True)
        if scale == 0:
            return int128
        digits = [int(digit) for digit in str(int128) if digit != "-"]
        sign = int128 < 0
        return decimal.Decimal((sign, digits, -scale))

    def DECFLOAT_to_decimal(self, exponent: int, significand: bytes) -> decimal.Decimal:
        # significand is two's complement big endian.
        significand_int = int.from_bytes(significand, byteorder="big", signed=True)
        return decimal.Decimal(significand_int).scaleb(exponent)

    def DECFLOAT_to_numpy_float64(self, exponent: int, significand: bytes) -> float64:
        return np.float64(self.DECFLOAT_to_decimal(exponent, significand))  # type: ignore[no-any-return]

    def INTERVAL_YEAR_MONTH_to_str(self, months: int, scale: int) -> str:
        return interval_year_month_to_string(months, scale)

    def INTERVAL_YEAR_MONTH_to_numpy_timedelta(self, months: int, scale: int) -> timedelta64:
        if scale == 1:
            return np.timedelta64(months // 12, "Y")  # type: ignore[no-any-return]
        return np.timedelta64(months, "M")  # type: ignore[no-any-return]

    def INTERVAL_DAY_TIME_int_to_numpy_timedelta(self, nanos: int) -> timedelta64:
        return np.timedelta64(nanos, "ns")  # type: ignore[no-any-return]

    def INTERVAL_DAY_TIME_int_to_timedelta(self, nanos: int) -> timedelta:
        # Python timedelta only supports microsecond precision. We receive value in
        # nanoseconds.
        return timedelta(microseconds=nanos // 1000)

    def INTERVAL_DAY_TIME_decimal_to_numpy_timedelta(self, value: bytes) -> timedelta64:
        # Snowflake supports up to 9 digits leading field precision for the day-time
        # interval. That when represented in nanoseconds can not be stored in a 64-bit
        # integer. So we send these as Decimal128 from server to client.
        # Arrow uses little-endian by default.
        # https://arrow.apache.org/docs/format/Columnar.html#byte-order-endianness
        nanos = int.from_bytes(value, byteorder="little", signed=True)
        # Numpy timedelta only supports up to 64-bit integers, so we need to change the
        # unit to milliseconds to avoid overflow.
        # Max value received from server
        #   = 10**9 * NANOS_PER_DAY - 1
        #   = 86399999999999999999999 nanoseconds
        #   = 86399999999999999 milliseconds
        # math.log2(86399999999999999) = 56.3 < 64
        return np.timedelta64(nanos // 1_000_000, "ms")  # type: ignore[no-any-return]

    def INTERVAL_DAY_TIME_decimal_to_timedelta(self, value: bytes) -> timedelta:
        # Snowflake supports up to 9 digits leading field precision for the day-time
        # interval. That when represented in nanoseconds can not be stored in a 64-bit
        # integer. So we send these as Decimal128 from server to client.
        # Arrow uses little-endian by default.
        # https://arrow.apache.org/docs/format/Columnar.html#byte-order-endianness
        nanos = int.from_bytes(value, byteorder="little", signed=True)
        # Python timedelta only supports microsecond precision. We receive value in
        # nanoseconds.
        return timedelta(microseconds=nanos // 1000)


def serialize_parameters(connection: Connection | AsyncConnection, params: Any) -> Any:
    """Serialize bind ``params`` with the ``converter_class`` of ``connection``; ``params`` as is without one."""
    if connection.config.converter_class is None:
        return params
    return ArrowConverterContext._for_connection(connection)._serialize_parameters(params)
