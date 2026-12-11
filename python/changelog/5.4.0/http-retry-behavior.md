---
category: change
---
- Changed the legacy network_timeout to map to query_timeout and
  request_timeout for integers and numeric strings. Set query_timeout for
  a hard limit on query execution.
  ConnectionConfig backoff fields and retry_max_attempts now default to None so the core
  chooses defaults for each operation. (snowflakedb/drivers#3964)
- Changed execute(timeout=…) to enforce a client deadline with 60 seconds
  of grace, bounded by query_timeout. Polls of an accepted query keep
  retrying through outages until query_timeout, a statement timeout, or
  cancellation. (snowflakedb/drivers#3964)
