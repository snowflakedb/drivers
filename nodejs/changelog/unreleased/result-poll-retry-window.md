---
category: bugfix
---

- Fixed `getResultsFromQueryId()` and multi-statement child results failing when Snowflake held a result request after about two minutes of retries. (snowflakedb/drivers#4108)
