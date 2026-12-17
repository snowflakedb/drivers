---
category: internal
---

- Added `AsyncCallbackLayer` and `LogFlushHandle` in `sf_core` to deliver wrapper log callbacks asynchronously through a bounded FIFO queue and single lazily-spawned drain thread. (snowflakedb/drivers#4073)
