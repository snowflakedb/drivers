---
category: internal
---

- Added `DatabaseDriverV1::result_set_take_stream`, which deregisters a result-set handle before building its Arrow stream, and moved `statement_prepare` onto it so a failed stream build no longer leaves the result set registered. (snowflakedb/drivers#4129)
