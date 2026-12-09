---
category: change
---
- Changed query submission to stop starting retries after 300 seconds by
  default or after a longer request_timeout. The legacy network_timeout
  maps to query_timeout and request_timeout for integers and numeric
  strings. The last retry is randomized in the last half of
  the remaining window, up to 30 seconds before it closes with default
  backoff. The default window covers about 270 seconds of retryable
  failures. Set query_timeout for a hard limit on query execution.
  ConnectionConfig backoff fields and retry_max_attempts now default to None so the core
  chooses defaults for each operation. (snowflakedb/drivers#3964)
- Changed query submission and result polling to retry after 60 seconds
  without response headers by default, with a 300-second total per attempt.
  An explicit retry_timeout or socket_timeout supplies the per-attempt
  timeout instead. (snowflakedb/drivers#3964)
- Changed execute(timeout=…) to enforce a client deadline with 60 seconds
  of grace, bounded by query_timeout. Polls of an accepted query keep
  retrying through outages until query_timeout, a statement timeout, or
  cancellation. (snowflakedb/drivers#3964)
