---
category: change
---

- Changed invalid UTF-8 inside a text value of a JSON result chunk from failing the fetch to being replaced with U+FFFD, matching gosnowflake. A chunk that decodes with replaced bytes logs one warning with the number of rows changed. Invalid bytes between rows or in a numeric or temporal value still fail the fetch. (snowflakedb/drivers#1398)
