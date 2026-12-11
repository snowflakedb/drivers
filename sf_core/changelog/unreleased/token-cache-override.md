---
category: internal
---
- Added `DatabaseDriverV1::set_token_cache_override` and `BackendTokenCache`, which the Python bridge uses to send token cache reads, writes, and removals to a wrapper-supplied store, and a `WrapperPresets` flag that lets a wrapper log in without caching when the default cache cannot be opened. (snowflakedb/drivers#3291)
