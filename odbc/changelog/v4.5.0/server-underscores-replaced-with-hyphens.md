---
category: change
---

- Added a note that the 4.0.0 release notes omitted: the driver replaces underscores (`_`) with hyphens (`-`) in the account part of the `SERVER` host name before connecting, while ODBC 3.x connects to `SERVER` as given, so when DNS resolves only the underscored name, for example in a private connectivity DNS zone, add the hyphenated record or set `preserve_underscores_in_hostname=true`. (snowflakedb/drivers#4071)
