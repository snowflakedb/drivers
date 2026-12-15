---
category: bugfix
---

- Fixed JSON query results to reject malformed NUMBER values, preserve exact NUMBER values that are too large for a 64-bit integer after scaling, and reject out-of-range TIME values or DATE and TIMESTAMP values that would overflow. (snowflakedb/drivers#1416)
