---
category: bugfix
---

- Fixed the CRL background refresher stopping when a cached CRL was valid for more than about four years; background refreshes are now between one minute and one day apart. (snowflakedb/drivers#3495)
- Fixed the driver repeatedly re-downloading a CRL that had not changed since its last download. (snowflakedb/drivers#3495)
