---
category: bugfix
---
- Fixed login with `authenticator=OAUTH` failing with a missing-token error when the access token is passed in the `password` property, as connection pools such as HikariCP do. (snowflakedb/drivers#4326)
