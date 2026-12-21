---
category: bugfix
---

- Fixed `Statement.executeQuery` returning a result set when the statement was closed from another thread while the query was running; it now throws `STATEMENT_CLOSED`. (snowflakedb/drivers#4302)
