---
category: bugfix
---

- Fixed `cursor.execute(timeout=...)` being ignored; the query now runs with that statement timeout. (snowflakedb/drivers#3286)
