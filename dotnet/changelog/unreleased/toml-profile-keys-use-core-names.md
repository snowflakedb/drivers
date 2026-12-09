---
category: breaking
behavior_differences: [BD#toml-profile-keys-use-core-names]
---

- Changed `connections.toml` profiles to accept only the shared core's parameter names, such as `database`, `protocol` and `proxy_host`, so .NET connection string keys such as `DB`, `SCHEME`, `PRIVATE_KEY_PWD` and `PROXYHOST` are ignored, and the pool settings, `CONNECTION_TIMEOUT` and `RETRY_TIMEOUT` can no longer be set from a profile. (snowflakedb/drivers#3823)
