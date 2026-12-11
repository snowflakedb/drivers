---
category: bugfix
---

- Fixed `import snowflake.connector` starting native worker threads, which made `connect()` hang in a process forked after the import, such as a gunicorn worker with `preload_app=True`. (snowflakedb/drivers#3647)
