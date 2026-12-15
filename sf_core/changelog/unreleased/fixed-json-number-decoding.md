---
category: bugfix
---

- Fixed JSON query results to reject malformed NUMBER values and preserve exact values that are too large for a 64-bit integer after scaling. (snowflakedb/drivers#1416)
