---
category: bugfix
---

- Fixed `connection_request_token` with `RENEW` discarding the renewed tokens: the renewed session and master tokens now replace the connection's own, RENEW calls that overlap share one renewal, a RENEW failure now reads "Failed to refresh session: …" (or "Master token can never be renewed …" for GS 390113/390114/390115) instead of "Token request failed: …", and RENEW on a closed connection returns `ConnectionClosed`. (snowflakedb/drivers#3815)
