---
category: feature
---
- Added REAL result getters that keep the double's invariant round-trip digits and return an integer only when the value is integral and in range, with SNOWFLAKE_DOTNET_ENFORCE_OLD_CONVERSIONS=1 returning the previous driver's values for each result format. (snowflakedb/drivers#3761)
