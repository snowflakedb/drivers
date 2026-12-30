---
category: bugfix
---
- Fixed abandoned `SnowflakeDbConnection` instances leaking their session and native handles on garbage collection by scheduling a non-blocking background session discard in `Dispose(false)`. (snowflakedb/drivers#4509)
