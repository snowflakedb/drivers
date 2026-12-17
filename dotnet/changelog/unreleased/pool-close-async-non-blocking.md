---
category: bugfix
---
- Fixed `SnowflakeDbConnection.CloseAsync` blocking a thread while it closed the session and ignoring its cancellation token after the transaction rollback; a cancelled close now throws `OperationCanceledException` after it has released the session and closed the connection. (snowflakedb/drivers#3766)
