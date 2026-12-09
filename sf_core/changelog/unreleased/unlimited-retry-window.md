---
category: internal
---

- Added unlimited statement and login retries when the internal retry window is 0 and `retry_max_attempts` is unset; `query_timeout` stops statement retries and `login_timeout` stops login retries. (snowflakedb/drivers#4108)
