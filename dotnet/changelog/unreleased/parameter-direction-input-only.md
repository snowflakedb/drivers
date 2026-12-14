---
category: change
---

- Changed `SnowflakeDbParameter.Direction` to throw `SnowflakeNotSupportedException` for a direction other than `Input` instead of binding the value as input. (snowflakedb/drivers#3929)
