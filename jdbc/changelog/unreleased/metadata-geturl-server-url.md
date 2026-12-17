---
category: bugfix
---
- Fixed `DatabaseMetaData.getURL()` to return `jdbc:snowflake://<host>:<port>/` without the connection properties passed in the URL (also for `jdbc:snowflake:auto` connections), and made `ssl` decide the scheme and default port (`ssl=off` uses HTTP on port 80, otherwise HTTPS on port 443). (snowflakedb/drivers#4312)
