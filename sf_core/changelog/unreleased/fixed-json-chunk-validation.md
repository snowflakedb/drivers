---
category: bugfix
---

- Fixed JSON chunks silently dropping truncated rows or accepting garbage, missing row separators, leading commas, or repeated commas between rows. Downloaded JSON chunks now reject a row count that differs from the advertised one, and a JSON chunk that has rows but no column metadata is rejected instead of decoding to an empty result. `ResultChunk.row_count` is now `optional`: `DatabaseFetchChunk` checks the count only when the caller sets it. (snowflakedb/drivers#1398)
- Fixed a result chunk that downloads completely but does not inflate or does not parse as its format failing the query at once: it is now downloaded and decoded one more time first. For chunks fetched over HTTP that download waits for the configured retry backoff and is skipped when `retry_max_attempts` leaves no attempt for it. (snowflakedb/drivers#1398)
- Fixed an HTTP result chunk download issuing more than `retry_max_attempts` requests when status failures and interrupted bodies were mixed: all requests for a chunk now count against the one limit. (snowflakedb/drivers#1398)
