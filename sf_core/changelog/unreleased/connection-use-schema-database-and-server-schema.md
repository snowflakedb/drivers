---
category: feature
---

- Added an optional `database` field to `ConnectionUseSchemaRequest` that qualifies the schema in a single `USE SCHEMA` statement, and a `server_schema` field to `ConnectionGetInfoResponse` that reports the schema the server last reported for the session. (snowflakedb/drivers#3789)
