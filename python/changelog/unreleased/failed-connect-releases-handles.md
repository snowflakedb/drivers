---
category: bugfix
---

- Fixed `connect()` leaking native connection and database handles when login or connection setup fails, in both the sync and `aio` connectors. (snowflakedb/drivers#4175)
