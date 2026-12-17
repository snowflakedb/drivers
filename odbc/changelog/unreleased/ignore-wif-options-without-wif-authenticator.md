---
category: bugfix
---

- Fixed connections failing when workload identity attributes such as `WORKLOAD_IDENTITY_PROVIDER` are set with an authenticator other than `WORKLOAD_IDENTITY`. The options are ignored, as the previous major version did, and a warning names each ignored option. (snowflakedb/drivers#4298)
