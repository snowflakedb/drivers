---
category: change
---

- Changed PUT to resolve relative local source paths to an absolute, canonical form (resolving `..` segments and symlinks) before upload, matching legacy JDBC's `getCanonicalPath`. (snowflakedb/drivers#666) (snowflakedb/drivers#3859)
- Restricted `AUTHENTICATOR=WORKLOAD_IDENTITY` to recognized Snowflake hosts (`*.snowflakecomputing.com` / `.cn` / `.mil`); `SNOWFLAKE_WIF_ALLOWED_HOST_SUFFIXES` can extend the list. (snowflakedb/drivers#938) (snowflakedb/drivers#3859)
