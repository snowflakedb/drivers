---
category: bugfix
---

- Fixed `Ctrl-C` and exceptions raised by signal handlers (for example a `SIGALRM` timeout or Celery's soft time limit) being ignored while `cursor.execute()` waits for a query; the exception is now raised promptly and the running query is aborted on the server. (snowflakedb/drivers#3544)
