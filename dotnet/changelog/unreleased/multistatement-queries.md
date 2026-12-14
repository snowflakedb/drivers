---
category: feature
---

- Added multi-statement query support: the `MULTI_STATEMENT_COUNT` command parameter runs several statements in one command, and `SnowflakeDbDataReader.NextResult` and `NextResultAsync` move through their results. (snowflakedb/drivers#4130)
