---
category: bugfix
---

- Fixed `connect()` hanging in a process forked after the connector was used; the child now raises `ProgrammingError` that says fork() has to happen before the connector is first used. (snowflakedb/drivers#3650)
