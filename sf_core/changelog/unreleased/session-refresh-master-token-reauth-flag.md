---
category: bugfix
---

- Fixed a session refresh that fails with a master-token code (GS 390113/390114/390115) not setting `reauthentication_required` on the error. (snowflakedb/drivers#3815)
