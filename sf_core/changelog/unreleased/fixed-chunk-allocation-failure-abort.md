---
category: bugfix
---

- Fixed the process aborting when memory for a large result chunk could not be allocated while downloading, decompressing, or base64-decoding the chunk. The query now fails with an error that names the size that could not be allocated. (snowflakedb/drivers#4235)
