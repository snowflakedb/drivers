---
category: feature
---
- Added reuse of idle sessions in connection pool partitions, oldest first, with `MaxPoolSize` and `WaitingForIdleSessionTimeout` enforced, the legacy wait-timeout error, `Clear` and `ClearAllPools` closing idle sessions, pooling off by default for `token_file_path`, and sessions opened from a `connections.toml` profile or a token file never reused. (snowflakedb/drivers#3772)
