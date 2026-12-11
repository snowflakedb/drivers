---
category: feature
---

- Added a warning, and a `client_tcp_retransmits` telemetry event, when the TCP connections opened for the first login in a process on Linux or macOS retransmitted data, which points to packet loss on the network path. (snowflakedb/drivers#3593)
