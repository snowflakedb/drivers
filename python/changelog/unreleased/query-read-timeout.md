---
category: change
---
- Changed query submission and result polling to retry interrupted response bodies and retry after 60 seconds without headers or body data. (snowflakedb/drivers#4099)
- Changed query submission and result polling to allow active responses to continue past 300 seconds when no per-attempt timeout is set. (snowflakedb/drivers#4099)
