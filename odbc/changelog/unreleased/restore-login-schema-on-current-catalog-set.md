---
category: bugfix
---

- Fixed `SQLSetConnectAttr` with `SQL_ATTR_CURRENT_CATALOG` dropping the schema selected at login when the catalog is set to the connection's own database, so the schema from the DSN or connection string is restored as in 3.x. (snowflakedb/drivers#3789)
