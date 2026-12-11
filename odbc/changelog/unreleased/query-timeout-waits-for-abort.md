---
category: change
---
- Changed a query_timeout or SQL_ATTR_QUERY_TIMEOUT expiry to return SQLSTATE HYT00 once the request that aborts the query answers, after at most 5 seconds, instead of at the deadline. (snowflakedb/drivers#4156)
