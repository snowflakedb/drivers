---
category: change
---

- Changed the native core to log the per-query `Executing sync query` and `Executing async query` lines at DEBUG instead of INFO unless `log_query_text` is enabled. (snowflakedb/drivers#4448)
