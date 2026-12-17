---
category: bugfix
---
- Fixed a connection that was closed or disposed while `Open` or `OpenAsync` was still running becoming open again and keeping its session checked out; that open now releases the session and throws `SnowflakeConnectionException` with error code 270081. (snowflakedb/drivers#3766)
