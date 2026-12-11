---
category: bugfix
---

- Fixed `get_results_from_sfqid()` and `query_result()` failing when Snowflake held a result request after about two minutes of retries. (snowflakedb/drivers#4108)
