---
category: change
---
- Changed `SnowflakeDbConnection.Open` to check the pool settings and reject a passcode with `MinPoolSize` above 0 unless the authenticator is `username_password_mfa`, and `GetCurrentPoolSize` now counts open pooled connections; closed sessions are not reused yet. (snowflakedb/drivers#3598)
- Changed `SnowflakeDbConnection.Dispose` to close the connection every time it is called, and `Close` to throw `SnowflakeDbException` when closing the session fails after it has released the session and closed the connection. (snowflakedb/drivers#3598)
