---
category: feature
---

- Added the `telemetry_flush_size` (1 to 10000, default 100) and `telemetry_flush_interval_ms` (1000 to 86400000, default 60000) connection parameters for dotnet, which set how many buffered telemetry records of a connection trigger a flush and how often a connection flushes while idle; a value outside the range is rejected when the connection opens. (snowflakedb/drivers#4288)
