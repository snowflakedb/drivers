---
category: change
---

- Changed invalid UTF-8 in a JSON result chunk from failing the fetch to being replaced with U+FFFD, matching gosnowflake. Each affected chunk logs one warning with the number of rows changed. (snowflakedb/drivers#1398)
