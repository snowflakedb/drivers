---
category: internal
---

- Cached fixed-offset `TimeZone` instances in `ArrowResultUtil.convertTimezoneIndexToTimeZone` and reused the static `NTZ` timezone in Arrow `TIMESTAMP_NTZ` converters. (snowflakedb/drivers#4520)
