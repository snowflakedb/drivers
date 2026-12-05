---
category: bugfix
---

- Fixed a failed `connect()` leaving the core database and connection handles allocated for the rest of the process, which grew native memory by about 13 KiB per failed login. The handles are now released when the login fails, and when an async `connect()` is cancelled.
