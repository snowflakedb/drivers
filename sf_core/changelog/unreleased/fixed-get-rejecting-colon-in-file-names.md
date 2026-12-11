---
category: bugfix
---

- Fixed GET rejecting files whose name contains `:` on Linux and macOS; `:` is now rejected only on Windows, where it can form drive-relative paths or alternate data streams. (snowflakedb/drivers#4172)
