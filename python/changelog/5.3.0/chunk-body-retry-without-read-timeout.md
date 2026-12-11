---
category: bugfix
---
- Fixed result chunk downloads failing on the first interrupted response body when `chunk_download_read_timeout` is disabled or unset; the download is now retried up to `retry_max_attempts` total attempts. (snowflakedb/drivers#3739)
- Fixed result chunk download errors omitting the underlying network cause, such as a TLS, connection, or truncated-response failure. (snowflakedb/drivers#3739)
