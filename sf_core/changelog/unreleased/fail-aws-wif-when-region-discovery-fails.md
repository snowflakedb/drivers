---
category: bugfix
---
- Fixed AWS Workload Identity Federation authentication to fail when region discovery (`AWS_REGION`, `AWS_DEFAULT_REGION`, and EC2 instance metadata) finds no region, instead of falling back to `us-east-1`. (snowflakedb/drivers#4335)
