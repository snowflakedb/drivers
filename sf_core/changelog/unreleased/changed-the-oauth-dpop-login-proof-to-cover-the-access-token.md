---
category: change
---

- Changed the DPoP login proof of an OAuth flow with `oauth_enable_dpop` to cover the access token (`ath`, RFC 9449), which Snowflake requires for an access token bound to a DPoP key. (snowflakedb/drivers#4143)
