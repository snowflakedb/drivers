---
category: feature
---

- Added the `cleanup_wait` (default 5 seconds) and `abort_request_timeout` (default 30 seconds) connection parameters; `cleanup_wait` bounds how long a cancelled operation waits for its cleanup, such as the query abort request, and `abort_request_timeout` bounds that abort request itself, with `0` removing the limit. (snowflakedb/drivers#3912)
