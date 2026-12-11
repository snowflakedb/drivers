---
category: change
---

- Changed the Arrow type of a `FIXED` column in a JSON result to follow its declared precision: `Int64` for a precision of at most 18 and `Decimal128` above that, whatever the values. It used to be `Int64` until a value needed more, chunk by chunk, so one result could mix both and fail while being read. A column such as `NUMBER(38,0)` that held small values is now returned as `Decimal128(38, 0)`. (snowflakedb/drivers#1398)
- Changed invalid UTF-8 inside a text value of a JSON result chunk from failing the fetch to being replaced with U+FFFD, matching gosnowflake. A chunk that decodes with replaced bytes logs one warning with the number of rows changed. Invalid bytes between rows or in a numeric or temporal value still fail the fetch. (snowflakedb/drivers#1398)
