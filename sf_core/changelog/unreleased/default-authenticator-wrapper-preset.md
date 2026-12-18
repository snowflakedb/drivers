---
category: change
---

- Added a `default_authenticator` wrapper preset that chooses the login method when `authenticator` is unset. Node.js, ODBC and .NET log in with the password when one is set and with the private key only when there is no password; other wrappers keep logging in with the private key whenever one is set. (snowflakedb/drivers#4303)
