---
category: feature
behavior_differences: [BD#session-telemetry-flush-counts-records]
---

- Added `SessionTelemetryModuleFacade.SetFlushSize` and `SetFlushInterval`, which set when buffered telemetry is sent for connections opened afterwards, and the `telemetry_flush_size` and `telemetry_flush_interval_ms` connection string options, which override them for one connection. (snowflakedb/drivers#4291)
