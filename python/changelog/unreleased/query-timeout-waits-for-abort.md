---
category: change
---
- Changed a query_timeout, network_timeout, or execute(timeout=…) expiry to raise its timeout error once the request that aborts the query answers, after at most 5 seconds, instead of at the deadline. (snowflakedb/drivers#4156)
