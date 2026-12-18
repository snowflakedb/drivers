---
category: breaking
behavior_differences: [BD#credential-manager-builtin-direct-calls-unsupported, BD#credential-manager-callbacks-run-on-native-threads]
---

- Changed direct `GetCredentials`, `SaveCredentials`, and `RemoveCredentials` calls on the default or file manager returned by `SnowflakeCredentialManagerFactory.GetCredentialManager()` to throw `NotSupportedException`. (snowflakedb/drivers#3773)
- Changed custom `ISnowflakeCredentialManager` callbacks to run on native threads instead of on the calling thread. (snowflakedb/drivers#3773)
