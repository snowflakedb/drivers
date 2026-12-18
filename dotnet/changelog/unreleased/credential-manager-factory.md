---
category: feature
behavior_differences: [BD#credential-cache-native-keystore-default, BD#credential-cache-file-format-and-locking, BD#credential-cache-windows-entry-format, BD#credential-cache-errors-best-effort, BD#credential-manager-platform-guard-exception-type]
---

- Added unsealed `SnowflakeCredentialManagerFactory` in `Snowflake.Data.Client`, the same namespace as the previous driver, so an application can select the default credential cache, the file cache on macOS and Linux, an in-memory cache, or a custom `ISnowflakeCredentialManager`, with `PlatformNotSupportedException` when that cache is not supported on the operating system. (snowflakedb/drivers#3773)
