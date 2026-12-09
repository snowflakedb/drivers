---
category: change
---
- Changed query submission to stop starting retries after 300 seconds by
  default or after a longer request_timeout when neither the queryTimeout
  connection property nor Statement.setQueryTimeout is set; with either set,
  that timeout ends the retries and aborts the query. The networkTimeout connection
  property specifies request_timeout in milliseconds and caps general HTTP calls.
  The last retry starts at a random point in the last half of the remaining
  window, up to 30 seconds before it closes with default backoff. The default
  window covers about 270 seconds of retryable failures. Set query_timeout
  to limit total query execution time. (snowflakedb/drivers#3964)
- Changed query submission and result polling to retry after 60 seconds
  without response headers by default, with a 300-second total per attempt.
  HTTP_CLIENT_SOCKET_TIMEOUT supplies the per-attempt timeout instead.
  (snowflakedb/drivers#3964)
- Changed polls of an accepted query to keep retrying through outages
  until query_timeout or cancellation. Previously each poll stopped
  after 6 attempts; retry_max_attempts no longer limits polls.
  (snowflakedb/drivers#3964)
