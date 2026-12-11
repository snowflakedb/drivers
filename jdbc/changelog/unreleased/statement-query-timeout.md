---
category: change
---
- Fixed ignored `Statement.setQueryTimeout` and `PreparedStatement.setQueryTimeout` calls so a Snowflake timeout reports vendor code 630 and SQLSTATE 57014 (legacy server cancellation was 604 / 57014), and a client deadline reports vendor code 0 and SQLSTATE HYT00 and sends an abort (legacy client cancellation was 200005 / 57014). (snowflakedb/drivers#4098)
