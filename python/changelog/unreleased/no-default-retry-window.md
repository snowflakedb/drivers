---
category: change
---

- Changed statement submission, including `execute_async()`, and login to retry without a 300-second window by default, as the legacy connector does: unless `retry_max_attempts` is set, retries continue until they succeed or `query_timeout`, the `execute()` timeout, `login_timeout`, or cancellation stops them. (snowflakedb/drivers#4108)
