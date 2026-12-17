---
category: change
---

- Changed connecting with `workload_identity_provider`, `workload_identity_entra_resource`, `workload_identity_impersonation_path` or another workload identity option under an authenticator other than `WORKLOAD_IDENTITY` to ignore the option and log a warning naming it, instead of raising `ProgrammingError` errno 251017. (snowflakedb/drivers#4298)
