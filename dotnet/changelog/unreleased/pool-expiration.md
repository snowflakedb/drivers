---
category: feature
---
- Added expiration of pooled sessions after `ExpirationTimeout`, and removal of connection pool partitions that hold no open session and have not been used for `ExpirationTimeout`, or for one hour when it is infinite. (snowflakedb/drivers#3774)
