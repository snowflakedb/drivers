---
category: change
---
- Changed query submission to stop starting retries after 300 seconds by
  default or after a longer request_timeout when neither query_timeout nor
  SQL_ATTR_QUERY_TIMEOUT is set; with either set, the client deadline ends the
  retries and aborts the query. The last retry starts at a
  random point in the last half of the remaining window, up to 30 seconds before it
  closes with default backoff. The default window covers about 270 seconds
  of retryable failures.
  (snowflakedb/drivers#3964)
- Changed query submission and result polling to retry after 60 seconds
  without response headers by default, with a 300-second total per attempt.
  An explicit retry_timeout supplies the per-attempt timeout instead.
  (snowflakedb/drivers#3964)
- Changed the client to abort at query_timeout or a shorter positive
  SQL_ATTR_QUERY_TIMEOUT plus 60 seconds. MaxHttpRetries no longer limits
  polls of an accepted query. Polls of an accepted query keep retrying
  through outages until query_timeout, a statement timeout, or cancellation.
  (snowflakedb/drivers#3964)
