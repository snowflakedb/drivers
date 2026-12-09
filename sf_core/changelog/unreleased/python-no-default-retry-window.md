---
category: change
---

- Changed Python connections to have no retry window unless one is set, so statement submission and login retry until a deadline, cancellation, or `retry_max_attempts` stops them, as in the legacy Python connector. (snowflakedb/drivers#4108)
