---
category: change
---

- Changed `ConnectionSendHttp` inside a stored procedure to serve `POST /queries/v1/query-request`, `POST /queries/v1/abort-request` and `GET /monitoring/queries/<id>` through the registered XP backend, returning the host's JSON, and to reject any other request there instead of sending it over HTTP. (snowflakedb/drivers#3563)
