---
category: bugfix
---

- Fixed snowflake-core (Snowflake Python API) failing every request on a connection after its session token expired, by adding the missing `connection.rest._renew_session()`; requests that hit the expiry at the same time share one renewal. (snowflakedb/drivers#3815)
