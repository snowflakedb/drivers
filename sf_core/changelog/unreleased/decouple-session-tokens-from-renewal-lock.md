---
category: internal
---

- Decoupled `Session::tokens()` storage from the session renewal lock so token snapshot readers are not blocked during session renewal I/O. (snowflakedb/drivers#4481)
