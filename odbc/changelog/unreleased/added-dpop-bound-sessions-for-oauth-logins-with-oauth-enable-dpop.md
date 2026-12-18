---
category: feature
---

- Added DPoP-bound sessions for OAuth logins with `oauth_enable_dpop`: when Snowflake binds the session to the key the identity provider bound the token to, the driver keeps that key and proves it on every later request on the session. (snowflakedb/drivers#4144)
