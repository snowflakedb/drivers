---
category: bugfix
---
- Fixed a failed metadata `SHOW` delaying its error until the other `SHOW` queries of the same metadata call finished, or leaving them running on the server: the error now returns at once and the remaining queries are aborted, while a serialized session stays locked until those aborts answer or `cleanup_wait` passes. (snowflakedb/drivers#4199)
