---
category: change
---

- Added a `use_database_resolves_identifier` wrapper preset, on for .NET only. When on, `ConnectionUseDatabase` runs `USE DATABASE IDENTIFIER(?)` with the name as a bind, so an unquoted name matches case-insensitively and a quoted name matches exactly, as the legacy .NET driver does. (snowflakedb/drivers#3770)
