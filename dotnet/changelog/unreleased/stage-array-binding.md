---
category: feature
---
- Added uploading of large array bindings to a temporary stage when they reach `CLIENT_STAGE_ARRAY_BINDING_THRESHOLD`, falling back to inline bindings if the upload fails. (snowflakedb/drivers#3703)
