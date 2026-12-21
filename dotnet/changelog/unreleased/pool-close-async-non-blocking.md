---
category: bugfix
---
- Fixed `SnowflakeDbConnection.CloseAsync` blocking a thread while it closed the session and ignoring its cancellation token after the transaction rollback. (snowflakedb/drivers#3766)
