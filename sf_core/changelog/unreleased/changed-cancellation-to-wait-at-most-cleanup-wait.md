---
category: change
---

- Changed cancellation so that a cancelled operation waits at most `cleanup_wait` for its registered cleanup before reporting the cancellation; this covers query aborts, PUT and stage upload multipart aborts, and get-objects. (snowflakedb/drivers#3912)
