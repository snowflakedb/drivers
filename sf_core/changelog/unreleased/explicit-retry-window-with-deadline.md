---
category: internal
---

- Kept an explicit internal retry window alongside `query_timeout` or a statement timeout, so it can only shorten statement submission retries, and made asynchronous statement submission use the same retry policy as synchronous submission. (snowflakedb/drivers#4108)
