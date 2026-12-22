---
category: change
---
- Changed driver log delivery to JUL and SLF4J handlers to run asynchronously on the `sf-log-drain` thread, so records no longer carry the caller's thread name, context classloader or `MDC`, and may arrive after the driver call returns. (snowflakedb/drivers#4089)
