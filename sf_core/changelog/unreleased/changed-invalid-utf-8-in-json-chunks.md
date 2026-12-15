---
category: change
---

- Changed invalid UTF-8 inside a text value of a remote JSON result chunk from failing the fetch to being replaced with one U+FFFD per invalid byte, matching gosnowflake. The inline rowset of a query response still rejects invalid UTF-8. A chunk that decodes with replaced bytes logs one warning with the number of rows changed. Invalid bytes in a numeric, boolean, binary, date, time or timestamp value still fail the fetch, and invalid bytes between rows, which were ignored, now fail it too. (snowflakedb/drivers#1398)
