---
category: bugfix
---

- Fixed session renewal and ISSUE token requests to retry transient network errors and retryable HTTP responses using the connection retry policy, keeping the same `requestId` across attempts. (snowflakedb/drivers#3976)

