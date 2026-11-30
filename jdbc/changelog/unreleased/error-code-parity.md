---
category: breaking
---
- Aligned `ErrorCode` and the errors this driver raises with snowflake-jdbc by adding its constants, renaming `INVALID_CONNECTION_STRING` to `INVALID_CONNECT_STRING` and `UPDATE_API_WITH_RESULT_SET` to `UNSUPPORTED_STATEMENT_TYPE_IN_EXECUTION_API`, changing `getMessageCode()` to return `Integer`, moving `NATIVE_LIBRARY_LOAD_FAILED` from 200068 to 200900, and reporting snowflake-jdbc's vendor codes, SQLSTATEs and messages for matching errors, including `PreparedStatement.execute(String)`, `executeUpdate(String)` and `addBatch(String)` throwing 200042, while closed-statement and value-conversion errors carry no SQLSTATE so connection pools do not evict the connection. (snowflakedb/drivers#3581)
