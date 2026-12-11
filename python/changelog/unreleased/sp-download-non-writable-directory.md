---
category: bugfix
---

- Fixed `cursor._download()` in a stored procedure raising `OperationalError` instead of `ValueError("Only /tmp is writable, received <path>")` when the destination directory is not writable, as the previous major version did. (snowflakedb/drivers#4136)
