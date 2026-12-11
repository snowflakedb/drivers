---
category: bugfix
---

- Fixed results fetched by query ID, including multi-statement child results, failing when Snowflake held a result request after about two minutes of retries. (snowflakedb/drivers#4108)
