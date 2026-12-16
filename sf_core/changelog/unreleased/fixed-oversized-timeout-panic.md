---
category: bugfix
---

- Fixed a panic when `login_timeout` was set to a value too large to express as a deadline; such a timeout is now treated as unlimited. (snowflakedb/drivers#1419)
