---
category: bugfix
---

- Fixed the debug log written when underscores in the `server_url` hostname are normalized including the URL's password, query string and fragment. (snowflakedb/drivers#1420)
- Fixed `Debug` formatting of connection settings showing passwords, tokens and other sensitive or unrecognized values. (snowflakedb/drivers#1420)
