---
category: bugfix
---

- Fixed connections failing when workload identity properties such as `workloadIdentityProvider` are set with an authenticator other than `WORKLOAD_IDENTITY`. The options are ignored, as the previous major version did, and a warning names each ignored option. (snowflakedb/drivers#4298)
