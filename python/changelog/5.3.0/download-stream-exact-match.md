---
category: bugfix
---

- Fixed `Cursor.download_stream` returning a different stage file whose name starts with the requested name; a request that matches more than one stage file now raises `OperationalError`. (snowflakedb/drivers#3714)
