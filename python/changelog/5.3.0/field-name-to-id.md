---
category: feature
---

- Added the type-code constants (`FIXED`, `TEXT`, `VARIANT`, and the rest) and `FIELD_NAME_TO_ID`, the inverse of `FIELD_ID_TO_NAME`, to `snowflake.connector.constants`, so `converter_class` implementations can build `deserialized_types` and compare `column.type_code` without importing private modules. (snowflakedb/drivers#3857)
