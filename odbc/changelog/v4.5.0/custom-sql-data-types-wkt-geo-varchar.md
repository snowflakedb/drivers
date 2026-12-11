---
category: bugfix
---
- Fixed `ODBC_USE_CUSTOM_SQL_DATA_TYPES` reporting WKT and EWKT GEOGRAPHY and GEOMETRY result-set columns as `SQL_SF_OBJECT` (2004) instead of `SQL_VARCHAR`. (snowflakedb/drivers#3870)
