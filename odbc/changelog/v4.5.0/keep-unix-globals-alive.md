---
category: change
---

- Changed the Linux and macOS ODBC driver to keep its runtime and cached HTTP client alive after the last environment handle is freed so sequential connections reuse pooled sockets, root certificates, and the in-memory CRL cache. (snowflakedb/drivers#3827)
