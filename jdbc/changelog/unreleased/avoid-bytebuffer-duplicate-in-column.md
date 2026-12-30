---
category: internal
---

- Avoided per-cell `ByteBuffer.duplicate()` allocations in `Column.getBytes`. (snowflakedb/drivers#4523)
