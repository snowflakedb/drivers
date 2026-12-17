---
category: bugfix
---

- Fixed the `X-Snowflake-Service` request header missing from session token, heartbeat, and logout requests, and stale on telemetry requests, so they reach the same HTAP cluster as queries. (snowflakedb/drivers#4145)
