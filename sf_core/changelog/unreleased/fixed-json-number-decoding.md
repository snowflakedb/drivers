---
category: bugfix
---

- Fixed JSON query results to reject malformed NUMBER and temporal values, numeric overflow, out-of-range TIME values, and TIME or TIMESTAMP column scales outside 0–9. NUMBER values too large for a 64-bit integer after scaling are preserved exactly. (snowflakedb/drivers#1416)
