---
category: dependency
---

- Bumped `url` to 2.5.9 so a nested `blob:` URL fails the connection origin check when its inner scheme is not `http`, `https`, or `file`. (snowflakedb/drivers#3816)
