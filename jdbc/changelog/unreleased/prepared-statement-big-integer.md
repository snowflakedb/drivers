---
category: bugfix
---
- Fixed `PreparedStatement.setObject` with a `BigInteger` and `SnowflakePreparedStatement.setBigInteger` throwing; `BigInteger` values are now bound as numbers, as in snowflake-jdbc. (snowflakedb/drivers#4396)
