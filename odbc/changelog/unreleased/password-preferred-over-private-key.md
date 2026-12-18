---
category: bugfix
---

- Fixed connection strings that set `PWD` and `PRIV_KEY_FILE` or `PRIV_KEY_BASE64` without `AUTHENTICATOR` logging in with the key; they now log in with the password, as the 3.x driver does. (snowflakedb/drivers#4303)
