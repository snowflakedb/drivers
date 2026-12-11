---
category: change
---
- Changed a query_timeout connection-string expiry to throw its timeout exception once the request that aborts the query answers, after at most 5 seconds, instead of at the deadline. (snowflakedb/drivers#4156)
