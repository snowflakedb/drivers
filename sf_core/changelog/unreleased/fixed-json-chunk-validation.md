---
category: bugfix
---

- Fixed JSON chunks silently dropping truncated rows or accepting garbage, missing row separators, leading commas, or repeated commas between rows. Downloaded JSON chunks now reject a row count that differs from the advertised one, and a JSON chunk that has rows but no column metadata is rejected instead of decoding to an empty result. `ResultChunk.row_count` is now `optional`: `DatabaseFetchChunk` checks the count only when the caller sets it. (snowflakedb/drivers#1398)
- Fixed a result chunk that downloads completely but fails to decode failing the query at once: it is now downloaded and decoded one more time first. (snowflakedb/drivers#1398)
- Fixed malformed numeric values in JSON chunks decoding to wrong numbers. A `FIXED`, `TIME` or timestamp value that contains a non-digit or has no digits is now an error; fractional digits past the column's scale are still dropped. A `FIXED` value whose magnitude exceeds the column's precision is now an error, and a short `FIXED` value that needs more than 64 bits once scaled is returned as a decimal. (snowflakedb/drivers#1398)
- Fixed an empty JSON chunk failing to decode when the result has a `FIXED` column. (snowflakedb/drivers#1398)
- Fixed `ResultSetGetChunks` reporting an inline chunk's `row_count` from the statement's update count. It is now the number of rows in the inline payload, and unset when that is not known. (snowflakedb/drivers#1398)
