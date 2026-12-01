---
category: feature
---

- Added `client_tls_post_quantum_hello_retry` telemetry and a once-per-process `INFO` log when the server forces a post-quantum TLS HelloRetryRequest, along with `prefer_post_quantum` and `post_quantum_hello_retry` fields on `client_tcp_retransmits` and an updated retransmit warning when retransmits also occur. (snowflakedb/drivers#3625)
