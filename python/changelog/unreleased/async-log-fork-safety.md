---
category: internal
---
- Kept async log delivery fork-safe in `python_bridge` by routing pre-runtime logs synchronously through `CallbackLayer` and falling back to stdlib logging after a post-runtime fork. (snowflakedb/drivers#4454)
