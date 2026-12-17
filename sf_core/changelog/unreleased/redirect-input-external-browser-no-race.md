---
category: internal
---

- Changed the redirect-input provider to cover external browser login and to be awaited alone, with no authentication timeout, instead of racing the loopback listener. (snowflakedb/drivers#4274)
