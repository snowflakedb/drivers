---
category: bugfix
---
- Fixed re-entrancy crashes and infinite logging loops when Java log handlers call back into the JDBC driver by delivering core log callbacks asynchronously. (snowflakedb/drivers#4089)
