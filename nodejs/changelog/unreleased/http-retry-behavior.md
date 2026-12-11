---
category: change
---

- Changed temporary HTTP failures to be retried for longer, with waits from 1 second up to 60 seconds. A login that cannot reach Snowflake is retried until `retryTimeout` runs out (120 seconds by default), and a failing query submission is retried for up to about 5 minutes. (snowflakedb/drivers#3964)
- Changed `getQueryStatus`, `getQueryStatusThrowIfError` and `getResultsFromQueryId` to retry HTTP 5xx responses and network errors until `retryTimeout` runs out, instead of failing on the first error. `retryTimeout` now also limits the retries of other requests made after login, except query submission and result downloads. (snowflakedb/drivers#3964)
