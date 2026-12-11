---
category: change
---
- Changed a client-side query timeout to report what its abort-request achieved: the timeout error (`ERROR_KIND_TIMEOUT`, `HYT00`) now carries `DriverException.cancellation_abort_outcome` (`ABORTED`, `NOT_RUNNING`, or `NOT_CONFIRMED`) as a cancellation does, and is reported once the abort answers or `cleanup_wait` (default 5 seconds) ends, instead of at the deadline while the abort ran unobserved. (snowflakedb/drivers#4156)
