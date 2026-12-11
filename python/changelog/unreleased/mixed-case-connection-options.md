---
category: bugfix
---
- Fixed legacy connection options overriding explicit settings supplied
  with uppercase or mixed-case names. Legacy option names are also matched
  case-insensitively, including when one legacy option sets two newer
  options. (snowflakedb/drivers#4003)
