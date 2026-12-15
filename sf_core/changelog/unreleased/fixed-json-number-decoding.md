---
category: bugfix
---

- Fixed JSON query results to reject malformed NUMBER and temporal values, numeric overflow, and out-of-range TIME values and TIMESTAMP_TZ offsets. NUMBER column scales above 38 and TIME or TIMESTAMP column scales above 9 are rejected even when there are no result rows. NUMBER values too large for a 64-bit integer after scaling are preserved exactly. JSON result decoding errors no longer include result values or column names. (snowflakedb/drivers#1416)
