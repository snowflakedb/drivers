---
category: bugfix
---

- Fixed OAuth authorization-code login so tokens from a fresh browser sign-in are saved only after Snowflake accepts them. If that sign-in is rejected, including an invalid or expired token (`390303`, `390318`) or a username or role mismatch (`390309`, `390321`), the browser is not opened again, whether or not credential caching is enabled. An invalid or expired fresh browser token is not reported as requiring reauthentication. A mismatch also removes any cached access token, DPoP bundle, and refresh token for that login. (snowflakedb/drivers#3723)
