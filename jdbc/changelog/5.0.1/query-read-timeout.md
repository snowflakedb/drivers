---
category: change
---

- Changed `HTTP_CLIENT_SOCKET_TIMEOUT` to apply only to query submission and result polling, where it limits the wait for response headers and gaps between body reads, with a default of 60,000 ms. (snowflakedb/drivers#4099)
- Changed query submission and result polling to retry interrupted response bodies and allow active responses to continue past 300 seconds when no per-attempt timeout is set. (snowflakedb/drivers#4099)
