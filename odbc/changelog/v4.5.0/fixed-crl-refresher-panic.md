---
category: bugfix
---

- Fixed the background refresh of cached certificate revocation lists (CRLs) stopping after its first scheduled refresh with an "invalid key" panic, which left cached CRLs to expire; background refresh now restarts when the driver next sets up a new HTTPS client with CRL checking enabled. (snowflakedb/drivers#3496)
