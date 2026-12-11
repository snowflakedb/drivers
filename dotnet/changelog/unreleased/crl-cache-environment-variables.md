---
category: feature
behavior_differences: [BD#crl-environment-variables-override-connection-profile, BD#crl-cache-cleanup-starts-with-removal-delay-variable, BD#crl-out-of-range-durations-rejected-or-ignored]
---
- Added support for the `SF_CRL_VALIDITY_TIME` and `SF_CRL_CACHE_REMOVAL_DELAY` environment variables, where `SF_CRL_CACHE_REMOVAL_DELAY` also starts the CRL cache cleanup. (snowflakedb/drivers#3862)
