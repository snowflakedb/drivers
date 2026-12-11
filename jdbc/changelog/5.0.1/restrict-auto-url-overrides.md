---
category: feature
---
- Added the `SNOWFLAKE_JDBC_RESTRICT_AUTO_URL_OVERRIDES` environment variable and `net.snowflake.jdbc.restrict_auto_url_overrides` system property, which make a `jdbc:snowflake:auto` URL reject parameters such as `host`, `authenticator` and `proxyHost`. (snowflakedb/drivers#4065)
