---
category: feature
---

- Added `Snowflake.Data.SfCore` Activity source (`SnowflakeActivityStarter.CoreActivitySourceName`): while an `ActivityListener` or OpenTelemetry listens to it, the driver publishes one `Activity` per driver operation. (snowflakedb/drivers#4289)
