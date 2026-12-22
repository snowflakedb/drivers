---
category: bugfix
---
- Fixed re-entrancy panics and handle leaks when Python logging handlers invoke driver code or log back into `snowflake.connector` by delivering core log callbacks asynchronously via `AsyncCallbackLayer` and adding `sf_core_python.flush_logs`. (snowflakedb/drivers#4088)
