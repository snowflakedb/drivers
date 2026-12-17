---
category: bugfix
---

- Fixed external browser and OAuth authorization code logins timing out after 120 seconds when no browser can open. The connector now prints the login link and asks for the URL the browser was redirected to, as connector 4 did. (snowflakedb/drivers#4274)
