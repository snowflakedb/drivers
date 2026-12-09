---
category: bugfix
---
- Fixed `SQLColumns` and `SQLProcedureColumns` reporting `TIMESTAMP` instead of `TIMESTAMP_NTZ`, `TIMESTAMP_LTZ`, or `TIMESTAMP_TZ` as the type name when `ODBC_USE_CUSTOM_SQL_DATA_TYPES` is on. (snowflakedb/drivers#3877)
