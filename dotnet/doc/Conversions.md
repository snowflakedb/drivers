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
