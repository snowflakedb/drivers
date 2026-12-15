---
category: bugfix
---
- Fixed `SQLColumns` treating a catalog name as a search pattern, which returned
  columns from other databases whose names matched it and scanned every column
  in the account. (snowflakedb/drivers#4173)
