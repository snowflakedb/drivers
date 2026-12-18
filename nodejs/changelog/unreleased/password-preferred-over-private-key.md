---
category: bugfix
---

- Fixed connections that set `password` and `privateKey` or `privateKeyPath` without `authenticator` logging in with the key; they now log in with the password, as the old driver does. (snowflakedb/drivers#4303)
