---
category: bugfix
---

- Fixed results fetched by query ID, multi-statement child results, and metadata query results failing when Snowflake held a result request after about two minutes of retries. (snowflakedb/drivers#4108)
