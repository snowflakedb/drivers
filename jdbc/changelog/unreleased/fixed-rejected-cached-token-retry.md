---
category: bugfix
---

- Fixed login resending a rejected cached MFA or SSO token when removing it from the token cache failed. (snowflakedb/drivers#3764)
- Fixed SSO login storing a fresh ID token after the browser flow declined caching, when retrying a rejected cached token. (snowflakedb/drivers#3764)
