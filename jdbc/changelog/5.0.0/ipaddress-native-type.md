---
category: feature
---

- Added native IPADDRESS support: results are returned as `java.net.InetAddress`, `ResultSetMetaData` reports `Types.OTHER` with type name `IPADDRESS`, and `InetAddress` values can be bound with `setObject`. (snowflakedb/drivers#2920)
