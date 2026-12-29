---
category: change
---

- Changed in-band telemetry of dotnet connections to also be sent every 60 seconds while the connection stays open, so a mostly idle connection no longer holds buffered telemetry until it closes. (snowflakedb/drivers#4288)
