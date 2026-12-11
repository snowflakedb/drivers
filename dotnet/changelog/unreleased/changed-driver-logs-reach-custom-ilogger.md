---
category: change
---

- Changed driver log events to reach the `ILogger` registered with `SnowflakeDbLoggerConfig.SetCustomLogger`, with their level, `EventId`, and exception, instead of being written to the console. (snowflakedb/drivers#3401)
- Changed logged exceptions so that the message of an exception the driver does not define reaches the `ILogger` only at Debug. (snowflakedb/drivers#3401)
