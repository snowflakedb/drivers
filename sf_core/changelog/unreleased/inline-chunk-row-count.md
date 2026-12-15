---
category: bugfix
---

- Fixed incorrect inline result batch row counts, including when a statement affects more rows than it returns, when the server omits a total for JSON results, and when results exceed 2 billion rows. (snowflakedb/drivers#1418)
