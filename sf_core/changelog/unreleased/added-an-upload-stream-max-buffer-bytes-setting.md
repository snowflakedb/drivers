---
category: feature
---

- Added an `upload_stream_max_buffer_bytes` connection setting that sets how many bytes of each upload stream stay in memory before it spills to a temporary file in `put_tempdir` (default 128 MiB; `0` keeps the default, `-1` never spills, and other negative or non-numeric values are rejected). (snowflakedb/drivers#4297)
