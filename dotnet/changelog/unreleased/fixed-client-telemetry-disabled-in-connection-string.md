---
category: bugfix
behavior_differences: [BD#client-telemetry-disabled-in-connection-string-overrides-server]
---

- Fixed `CLIENT_TELEMETRY_ENABLED=false` in the connection string not disabling telemetry when the server reports the session parameter as true. (snowflakedb/drivers#4291)
