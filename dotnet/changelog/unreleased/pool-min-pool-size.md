---
category: feature
---
- Added background opening of sessions up to `MinPoolSize` after every `Open` that returns a pooled session, except for authenticators that can prompt the user. (snowflakedb/drivers#3775)
