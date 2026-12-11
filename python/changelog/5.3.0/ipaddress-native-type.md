---
category: feature
---

- Added native IPADDRESS support: results are returned as `ipaddress.IPv4Address` / `IPv6Address`, `cursor.description` reports the `IPADDRESS` type code, and IP address objects can be bound as parameters. (snowflakedb/drivers#2907)
