---
category: bugfix
---

- Fixed JSON query results to reject malformed NUMBER and temporal values, NUMBER, REAL, VECTOR, DATE, TIME, TIMESTAMP and INTERVAL values that overflow, and out-of-range TIME values and TIMESTAMP_TZ offsets. NUMBER column scales above 38 and TIME or TIMESTAMP column scales above 9 are rejected even when there are no result rows. NUMBER values too large for a 64-bit integer after scaling are preserved exactly. Errors raised while converting JSON result cells no longer include the cell value or the column name. (snowflakedb/drivers#1416)
