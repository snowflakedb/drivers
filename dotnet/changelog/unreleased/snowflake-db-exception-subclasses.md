---
category: breaking
behavior_differences: [BD#typed-exception-subclasses, BD#db-exception-is-transient]
---

- Added `SnowflakeDbException` subclasses for connection, authentication, configuration, query, file transfer, data conversion and unsupported-operation failures, and `IsTransient` for network failures and timeouts. (snowflakedb/drivers#3600)
