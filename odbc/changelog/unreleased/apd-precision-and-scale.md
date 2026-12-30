---
category: bugfix
---

- Fixed `SQLSetDescField` rejecting `SQL_DESC_PRECISION` and `SQL_DESC_SCALE` on parameter descriptors with HY091, which broke decimal parameters in SSIS and .NET `System.Data.Odbc`. (snowflakedb/drivers#4531)
- Fixed `SQL_C_NUMERIC` parameters losing their decimal places when the scale was set only on the parameter descriptor, for example with `SQLSetDescRec`. A scale set on the descriptor, 0 included, now replaces the one in `SQL_NUMERIC_STRUCT`. (snowflakedb/drivers#4531)
- Fixed `SQLGetDescRec` returning precision and scale 0 for row descriptors and application-allocated descriptors. (snowflakedb/drivers#4531)
- Fixed text fetched as `SQL_C_NUMERIC`, into a bound column or with `SQL_ARD_TYPE`, ignoring `SQL_DESC_PRECISION` and `SQL_DESC_SCALE`. (snowflakedb/drivers#4531)
- Fixed application-allocated descriptors keeping precision and scale when `SQL_DESC_TYPE` or `SQL_DESC_CONCISE_TYPE` is set again. (snowflakedb/drivers#4531)
- Fixed row descriptors and application-allocated descriptors reporting precision 0 instead of 38 for `SQL_C_NUMERIC` when no precision is set. (snowflakedb/drivers#4531)
- Fixed a rejected `SQLSetDescField` call on the parameter descriptor leaving an empty record behind, which raised `SQL_DESC_COUNT`. (snowflakedb/drivers#4531)
