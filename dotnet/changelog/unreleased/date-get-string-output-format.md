---
category: bugfix
---
- Fixed `GetString` on DATE values ignoring the session's `DATE_OUTPUT_FORMAT`, which now renders with Snowflake's format elements and English month and day names in every culture, with `SNOWFLAKE_DOTNET_ENFORCE_OLD_CONVERSIONS=1` returning the previous driver's text. (snowflakedb/drivers#4308)
