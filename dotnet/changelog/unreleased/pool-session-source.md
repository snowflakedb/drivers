---
category: internal
---
- Moved session acquire, release, and counting out of `SnowflakeDbConnectionPool` into an internal session source that a partition registry creates for each partition. (snowflakedb/drivers#3766)
