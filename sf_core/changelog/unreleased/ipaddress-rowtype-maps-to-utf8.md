---
category: feature
---

- JSON and schema-only results with an `ipaddress` rowtype no longer fail with "Unsupported column type". The column maps to a Utf8 Arrow field with `logicalType` `IPADDRESS`, the same shape as Arrow results. (snowflakedb/drivers#2907)
