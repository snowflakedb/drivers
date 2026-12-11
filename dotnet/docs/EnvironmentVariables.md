# Environment Variables

The Snowflake .NET driver reads a number of environment variables to control its behavior. None of these are required — sensible defaults are used when they are not set.

## Quick Reference

| Variable | Type | Default | Description |
|----------|------|---------|-------------|
| `SF_CRL_VALIDITY_TIME` | integer (days) | unset (sf_core uses `1`) | How long a downloaded CRL stays valid |
| `SF_CRL_CACHE_REMOVAL_DELAY` | integer (days) | unset (sf_core uses `7`) | How long an expired CRL stays in the disk cache |

---

## Certificate revocation

### SF_CRL_VALIDITY_TIME

How long a downloaded certificate revocation list (CRL) stays valid before the driver downloads it again.

- **Type:** Integer from `0` to `36500`, in days
- **Default:** unset. The driver then sends no value, and sf_core uses its own default of `1` day.

The `crl_validity_time` connection-string parameter, in seconds, takes precedence over the variable; see [Precedence](#precedence). An empty `crl_validity_time` value counts as unset, and a value that is negative, above `3153600000` (36500 days), or not a whole number is rejected as an invalid connection string. A value of the variable that is negative or above `36500` is ignored and logged as a warning, and the connection opens with sf_core's default.

### SF_CRL_CACHE_REMOVAL_DELAY

How long an expired CRL stays in the disk cache before it is removed.

- **Type:** Integer from `0` to `36500`, in days
- **Default:** unset. The driver then sends no value, and sf_core uses its own default of `7` days.

sf_core removes expired CRL files only after its cache cleanup has started, and it does not start the cleanup by default. When the variable supplies the delay, the driver also sends `crl_cache_start_cleanup=true`; the cleanup interval stays at sf_core's default. sf_core applies that option over a `connections.toml` profile, so it also replaces a `crl_cache_start_cleanup=false` set in the profile. The driver does not send `crl_cache_start_cleanup` when the variable is unset, negative, or above `36500`, or when the connection string sets `crl_on_disk_cache_removal_delay`; a `crl_cache_start_cleanup` connection-string value is sent as written.

A connection string that sets `crl_on_disk_cache_removal_delay` therefore removes no expired CRL files unless it also sets `crl_cache_start_cleanup=true`. The old driver ran the cleanup whenever the in-memory or disk CRL cache was enabled, which it is by default.

The `crl_on_disk_cache_removal_delay` connection-string parameter, in seconds, takes precedence over the variable; see [Precedence](#precedence). An empty `crl_on_disk_cache_removal_delay` value counts as unset, and a value that is negative, above `3153600000` (36500 days), or not a whole number is rejected as an invalid connection string. A value of the variable that is negative or above `36500` is ignored and logged as a warning, and the connection opens with sf_core's default.

### Precedence

For `crl_validity_time` and `crl_on_disk_cache_removal_delay`, from highest to lowest:

1. The connection-string parameter.
2. The environment variable.
3. The value in a `connections.toml` profile, which the connection uses when it sets a `connection_name` or no connection details.
4. sf_core's default.

The driver sends the variable's value to sf_core as an explicit option, and sf_core applies explicit options over the profile, so a variable that is set replaces the profile's value.

## Notes

- **Integer parsing:** Values that overflow `int` or contain decimals are treated as invalid and fall back to the default.
- **Read timing:** The driver reads `SF_CRL_VALIDITY_TIME` and `SF_CRL_CACHE_REMOVAL_DELAY` on first use and keeps the values for the life of the process. Changing them after that has no effect.
