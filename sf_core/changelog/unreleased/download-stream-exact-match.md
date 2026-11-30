---
category: bugfix
---

- Fixed `ConnectionDownloadStreamBegin` streaming the first file listed by GET instead of the file with the requested name, and added `ERROR_KIND_AMBIGUOUS_REMOTE_FILE` for a request that matches more than one stage file. (snowflakedb/drivers#3714)
