---
category: feature
---

- Added the `browser_redirect_port` connection parameter, which sets the local port that `EXTERNALBROWSER` login listens on for the browser redirect. It can also be set in a `connections.toml` profile, and both take precedence over `SF_AUTH_SOCKET_PORT`. Omitted or `0` picks a free port; a value outside 0 to 65535 is rejected.
