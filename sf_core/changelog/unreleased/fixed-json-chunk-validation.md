---
category: bugfix
---

- Fixed JSON chunks silently dropping truncated rows or accepting garbage, missing row separators, leading commas, or repeated commas between rows. Downloaded JSON chunks now reject a row count that differs from the advertised one, and a JSON chunk that has rows but no column metadata is rejected instead of decoding to an empty result. `ResultChunk.row_count` is now `optional`: `DatabaseFetchChunk` checks the count only when the caller sets it. (snowflakedb/drivers#1398)
- Fixed a result chunk that downloads completely but fails to decode failing the query at once: it is now downloaded and decoded one more time first. (snowflakedb/drivers#1398)
- Fixed malformed numeric values in JSON chunks decoding to wrong numbers. A `FIXED`, `TIME` or timestamp value that contains a non-digit or has no digits is now an error; fractional digits past the column's scale are still dropped. A `FIXED` value whose magnitude exceeds the column's precision is now an error, and a short `FIXED` value that needs more than 64 bits once scaled is returned as a decimal. (snowflakedb/drivers#1398)
- Fixed `TIME`, `DATE`, timestamp and interval values in JSON results wrapping to a wrong value when they are out of range. A time of day outside 00:00:00 to 23:59:59.999999999, a timestamp that does not fit once scaled, and an integer with too many digits are now errors. (snowflakedb/drivers#1398)
- Fixed a JSON result that has rows or remote chunks but no `rowtype` being returned as an empty result; reading it is now an error. (snowflakedb/drivers#1398)
- Fixed column metadata with an unsupported precision or scale reaching the decoders: a `FIXED` precision outside 1 to 38, a `FIXED` scale above its precision, or a `TIME` or timestamp scale above 9 is now rejected. (snowflakedb/drivers#1398)
- Fixed an empty JSON chunk failing to decode when the result has a `FIXED` column. (snowflakedb/drivers#1398)
- Fixed `ResultSetGetChunks` reporting an inline chunk's `row_count` from the statement's update count. It is now the number of rows in the inline payload, and unset when that is not known. (snowflakedb/drivers#1398)
