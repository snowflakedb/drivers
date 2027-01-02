---
category: bugfix
---

- Fixed the `SF_AUTH_SOCKET_PORT` environment variable being ignored; `EXTERNALBROWSER` login again listens for the browser redirect on that local port instead of a random one. An invalid value makes `EXTERNALBROWSER` login fail with an error that shows the value.
