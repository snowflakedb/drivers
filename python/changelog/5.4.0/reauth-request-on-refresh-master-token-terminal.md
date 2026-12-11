---
category: bugfix
---

- Fixed a master-token error (GS 390113/390114/390115) returned while renewing the session raising `DatabaseError` instead of `ReauthenticationRequest`. (snowflakedb/drivers#3815)
