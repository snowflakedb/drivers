---
category: feature
---
- Added TEXT result conversions to numbers, booleans, dates, and times, parsing exact integers, Snowflake true and false tokens, and ISO-8601 dates and times, with `SNOWFLAKE_DOTNET_ENFORCE_OLD_CONVERSIONS=1` returning the previous driver's values. (snowflakedb/drivers#3760)
