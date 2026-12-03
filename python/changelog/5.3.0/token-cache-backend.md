---
category: feature
---
- Added `snowflake.connector.token_cache.set_token_cache_backend()`, which stores cached SSO, MFA, and OAuth tokens through a keyring-style backend, such as one passed to `keyring.set_keyring()` in 4.x, on every OS. (snowflakedb/drivers#3291)
