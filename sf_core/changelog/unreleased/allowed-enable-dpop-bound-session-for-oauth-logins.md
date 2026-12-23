---
category: feature
---

- Allowed the `enable_dpop_bound_session` connection option for OAuth logins (`OAUTH`, `OAUTH_AUTHORIZATION_CODE` and `OAUTH_CLIENT_CREDENTIALS`). The driver reuses an available OAuth proof key or generates one at login, and the session is bound to it, so a copied session token can't be used without that key. (snowflakedb/drivers#4148)
