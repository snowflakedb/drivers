---
category: bugfix
---
- Fixed `SQLFetch` failing with SQLSTATE 22002 on a NULL in a column whose ARD record has a type but no data, length or indicator pointer, which pyodbc 5.4 and later set up for NUMBER columns. (snowflakedb/drivers#1422)
