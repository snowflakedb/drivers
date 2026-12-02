---
category: breaking
behavior_differences: [BD#open-on-open-connection-throws, BD#open-failure-message-not-prefixed, BD#open-async-cancellation-keeps-cause]
---

- Changed `SnowflakeDbConnection.Open` and `OpenAsync` to report failures as `SnowflakeDbException` subclasses and to release the native handles of a connection that failed to open, and `Open` now throws `SnowflakeConnectionException` with error code 270076 when the connection is already open. (snowflakedb/drivers#3601)
