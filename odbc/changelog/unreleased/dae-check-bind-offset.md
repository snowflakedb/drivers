---
category: bugfix
---
- Fixed a crash in `SQLExecute` and `SQLExecDirect` when an application binds parameters with `SQL_ATTR_PARAM_BIND_OFFSET_PTR`, such as pyodbc with `fast_executemany`. (snowflakedb/drivers#4301)
