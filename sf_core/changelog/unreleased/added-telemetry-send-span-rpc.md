---
category: feature
---

- Added a `TelemetrySendSpan` call that lets a wrapper send a span it recorded itself, such as a dotnet `Activity`; the span is buffered and sent to `/telemetry/send` together with the connection's own spans and in the same format. (snowflakedb/drivers#4286)
