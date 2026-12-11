---
category: internal
---

- Added `extTypeUnderlyingType` field metadata to GEOGRAPHY and GEOMETRY result-stream fields, carrying the rowtype `type` (`object` for GeoJSON, `text` for WKT and EWKT, `binary` for WKB and EWKB). (snowflakedb/drivers#3870)
