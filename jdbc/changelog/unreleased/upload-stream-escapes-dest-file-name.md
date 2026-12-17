---
category: bugfix
---
- Fixed `uploadStream` failing or altering its PUT statement when `destFileName` contains a single quote or a backslash. (snowflakedb/drivers#4307)
- Fixed `uploadStream` dropping the directory part of `destFileName` and, with `compressData`, leaving a `.gz` or `.parquet` destination uncompressed. (snowflakedb/drivers#4307)
