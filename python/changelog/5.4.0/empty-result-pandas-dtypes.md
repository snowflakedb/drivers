---
category: bugfix
---

- Fixed empty results so `fetch_pandas_all()`, `fetch_arrow_all()` and `ResultBatch.to_pandas()`/`to_arrow()` return the column types of the previous major version (naive `datetime64[ns]` timestamps, `date64`, `time64[ns]`, `int64` intervals), `get_result_batches()` returns one batch, and `create_iter()` yields no table for an empty batch. (snowflakedb/drivers#3872)
