---
category: bugfix
---

- Fixed empty JSON result chunks so NUMBER columns no longer fail to decode and DAY TO SECOND interval columns keep the same type as in non-empty results. (snowflakedb/drivers#1417)
