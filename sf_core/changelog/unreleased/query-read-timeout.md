---
category: bugfix
---

- Fixed query submissions and result polls failing after a single interrupted response body by retrying within the existing HTTP retry budget. (snowflakedb/drivers#4099)
- Fixed stalled query submissions and result polls by retrying after 60 seconds of inactivity and allowing active responses to continue past 300 seconds when no per-attempt timeout is set. (snowflakedb/drivers#4099)
