---
category: bugfix
---

- Fixed the `workload_impersonation_path` and `workload_identity_host` connection string keys being ignored for workload identity federation. They are now read as `workload_identity_impersonation_path` and `wif_host`. (snowflakedb/drivers#3722)
