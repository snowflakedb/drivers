---
category: internal
---

- Fixed the Snowflake login of an OAuth flow with `oauth_enable_dpop` dropping the DPoP key the identity provider bound the token to, so the login sends its `DPoP` proof again. The regression wasn't released. (snowflakedb/drivers#4111)
