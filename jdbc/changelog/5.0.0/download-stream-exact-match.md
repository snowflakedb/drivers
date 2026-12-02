---
category: bugfix
---
- Fixed `downloadStream` returning a different stage file whose name starts with the requested name; a request that matches more than one stage file now fails with error 200065 as in snowflake-jdbc. (snowflakedb/drivers#3714)
