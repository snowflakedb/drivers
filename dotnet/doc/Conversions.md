# Result conversions

Getters on a query result (`GetInt32`, `GetString`, `GetBytes`, and the rest) use one
conversion for a JSON result and an Arrow result.

Set `SNOWFLAKE_DOTNET_ENFORCE_OLD_CONVERSIONS` to `1` or `true` (any letter case, surrounding
spaces ignored) to return the values Snowflake.Data 6.5.0 returns for that result's shape.
`json` follows the old JSON result. `arrow` follows the old Arrow result. A result that
does not name a format is treated as JSON. Unset, empty, `0`, `false`, and any other
value leave the setting off. The setting changes values only: a conversion that fails
still throws `SnowflakeDataConversionException`, not the exception type 6.5.0 throws.

The driver reads the variable when it builds each result. It is not a connection-string
property.

## Numbers outside the `decimal` range

A NUMBER is read as the nearest `decimal`: when its digits do not all fit, the fewest fractional
digits are dropped, rounding half to even, so `79228162514264337593543950335.4::NUMBER(38,1)` is
`decimal.MaxValue` and a scale above 28 is rounded onto 28 places. A value is outside the range of
`decimal` only when that is not enough, as for `79228162514264337593543950335.5` or any integer part
above `decimal.MaxValue`. By default `GetValue`, `GetFieldValue<object>`, and `GetDecimal` throw
`SnowflakeDataConversionException` for it, while `GetString` returns its digits, and `GetDouble` and
`GetFloat` parse them.

Set `ALLOW_NUMBER_OVERFLOW_AS_STRING=true` in the connection string (the key is case-insensitive,
the value is `true`, `1` or `on`, or `false`, `0` or `off`, in any letter case, and the default,
also used for an empty value, is `false`) to make `GetValue`
and `GetFieldValue<object>` return the digits as a `string` for such a value, for example
`99999999999999999999999999999999`. Everything built on `GetValue` returns the same string: the
indexer, `GetValues`, `ExecuteScalar`, and `ExecuteScalarAsync`. Every other value keeps its number
type and NULL stays `DBNull.Value`, so a result can mix numbers and strings in one column.
`GetFieldType` still reports `long` or `decimal` and `GetDataTypeName` still reports `FIXED`, so
`DataTable.Load` and `DbDataAdapter.Fill` into a table without a `string` column for it throw
`ArgumentException`. `GetDecimal` and the integer getters still throw. Any other value for the key
makes `Open` throw `SnowflakeConfigurationException`.

With `SNOWFLAKE_DOTNET_ENFORCE_OLD_CONVERSIONS` on, `GetValue` returns a string where Snowflake.Data
6.5.0 does. For an Arrow result that is a value outside `decimal`. For a JSON result it is also a
NUMBER(p,0) value outside `long`, even when it fits in `decimal`.

The driver reads the option when the connection opens and does not send it to Snowflake.

## Dates and `DATE_OUTPUT_FORMAT`

`GetString` on a DATE returns the date in the session's `DATE_OUTPUT_FORMAT`, as the server prints
it: `ALTER SESSION SET DATE_OUTPUT_FORMAT = 'DD-MON-YYYY'` makes 2013-05-17 read `17-May-2013`.
Month and day names are English and the year is Gregorian in every culture. Without a session
format the text is `YYYY-MM-DD`. `GetChars`, `GetBytes`, `GetStream`, and `GetTextReader` copy the same text.
`GetDateTime` and `GetValue` return a `DateTime`, which the format does not change.

With `SNOWFLAKE_DOTNET_ENFORCE_OLD_CONVERSIONS` on, `GetString` reads the format as a .NET custom
format in the current culture, as Snowflake.Data 6.5.0 does, so `DD-MON-YYYY` reads `17-5ON-2013`.
A format that is not a valid .NET format, such as `YYYY'MM`, reads as it does with the setting off.

## Other output format parameters

`TIME_OUTPUT_FORMAT`, `TIMESTAMP_NTZ_OUTPUT_FORMAT`, `TIMESTAMP_LTZ_OUTPUT_FORMAT`,
`TIMESTAMP_TZ_OUTPUT_FORMAT`, `TIMESTAMP_OUTPUT_FORMAT`, and `BINARY_OUTPUT_FORMAT` do not change
what the getters return, as in Snowflake.Data 6.5.0. `GetString` on a TIME, TIMESTAMP_NTZ,
TIMESTAMP_LTZ, TIMESTAMP_TZ, or BINARY column reads the same text whatever these parameters are
set to, so `BINARY_OUTPUT_FORMAT = 'BASE64'` still reads upper-case hex. Only `DATE_OUTPUT_FORMAT`
is applied.
