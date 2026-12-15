---
category: bugfix
---

- Fixed incorrect inline result batch row counts, including for capped query results, locally generated metadata results, statements that affect more rows than they return, JSON results without a server-reported total, and results exceeding 2 billion rows. (snowflakedb/drivers#1418)
