---
category: internal
---

- Added `sf_core_token_cache_configure`, which selects the default keyring, the file token cache, or custom callbacks that sf_core calls synchronously on its blocking login thread with no timeout. (snowflakedb/drivers#3764)
