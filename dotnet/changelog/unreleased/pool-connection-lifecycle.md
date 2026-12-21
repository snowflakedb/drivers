---
category: change
---
- Changed `SnowflakeDbConnection.Close` and `CloseAsync` to leave the connection in the `Broken` state when closing the session fails or `CloseAsync` is cancelled during the logout, keep the session, and retry the release on the next close; `Dispose` frees the session either way. (snowflakedb/drivers#3769)
- Changed `SnowflakeDbConnection.Open` to throw `SnowflakeConnectionException` with error code 270079 on a `Broken` connection, and `Close` to throw error code 270080 while another call is still closing the same connection. (snowflakedb/drivers#3769)
