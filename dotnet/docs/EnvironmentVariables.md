# Environment Variables

The Snowflake .NET driver reads some environment variables to control its behavior. None of these are required, and sensible defaults are used when they are not set.

## Quick Reference

| Variable | Type | Default | Description |
|----------|------|-------|-------------|
| `SF_CRL_VALIDITY_TIME` | integer (days) | `1` | How long a downloaded CRL stays valid |
| `SF_CRL_CACHE_REMOVAL_DELAY` | integer (days) | `7` | How long an expired CRL stays in the disk cache |
| `SNOWFLAKE_HOME` | path | `~/.snowflake`, else the platform config directory | Folder that holds `connections.toml` and `config.toml` |
| `SNOWFLAKE_DEFAULT_CONNECTION_NAME` | string | `default` | Connection profile used when none is named |
| `SNOWFLAKE_WIF_ALLOWED_HOST_SUFFIXES` | comma-separated suffixes | empty | Extra host suffixes that Workload Identity may send attestations to |
| `SNOWFLAKE_ENABLE_AWS_WIF_OUTBOUND_TOKEN` | boolean | `false` | Uses the outbound AWS identity token for Workload Identity |
| `SNOWFLAKE_RUNNING_INSIDE_SPCS` | any value | unset | Marks a Snowpark Container Services session, which reads its token from a file |
| `SNOWFLAKE_TLS_CIPHERS` | colon-separated names | unset (built-in suites) | Restricts the TLS cipher suites offered |
| `SNOWFLAKE_DISABLE_PLATFORM_DETECTION` | boolean | `false` | Turns off cloud platform detection in telemetry |
| `SF_SKIP_WARNING_FOR_READ_PERMISSIONS_ON_CONFIG_FILE` | any value | unset | Silences the warning for a config file readable by other users |
| `SF_TEMPORARY_CREDENTIAL_CACHE_DIR` | path | unset | Folder for the file-based credential cache |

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

## Connection configuration files

### SNOWFLAKE_HOME

The folder that holds `connections.toml` and `config.toml`.

- **Type:** Path. A leading `~` expands to the user's home directory.
- **Default:** `~/.snowflake`, or the platform config directory when that folder does not exist

The driver uses the folder named by the variable, or `~/.snowflake` when the variable is unset, if that folder exists. Otherwise it reads both files from the platform config directory:

- Linux: `$XDG_CONFIG_HOME/snowflake`, or `~/.config/snowflake` when `XDG_CONFIG_HOME` is unset
- macOS: `~/Library/Application Support/snowflake`
- Windows: `snowflake` under the local AppData folder

A value that is empty or names a missing folder therefore does not turn configuration files off. The driver reads the platform config directory in that case, and does not fall back to `~/.snowflake`.

### SNOWFLAKE_DEFAULT_CONNECTION_NAME

The connection profile that a connection uses when it names none.

- **Type:** String
- **Default:** `default`

The variable takes precedence over the `default_connection_name` key in `config.toml`. An empty value counts as unset.

## Workload Identity

### SNOWFLAKE_WIF_ALLOWED_HOST_SUFFIXES

Extra host suffixes that Workload Identity may send an attestation to, in addition to the built-in `snowflakecomputing.com`, `.cn` and `.mil`.

- **Type:** Comma-separated list of host suffixes
- **Default:** empty

The list adds to the built-in suffixes and cannot remove them. Each suffix matches a host that equals it or ends with `.` followed by it. Matching ignores case, a trailing dot, and a port. Blank entries are ignored. The variable is read only from the process environment, so a connection string cannot change it.

### SNOWFLAKE_ENABLE_AWS_WIF_OUTBOUND_TOKEN

Makes AWS Workload Identity use an outbound identity token instead of the pre-signed `GetCallerIdentity` attestation.

- **Type:** Boolean. `true` (any letter case) or `1` enables it. Any other value leaves it off.
- **Default:** `false`

The outbound path is on when this variable is enabled or the outbound-token setting in the connection configuration is `true`. The setting can enable the outbound path but cannot turn it off while the variable enables it.

### SNOWFLAKE_RUNNING_INSIDE_SPCS

Marks a Snowpark Container Services session, where the platform supplies a session token in a file.

- **Type:** Any value. Setting the variable to an empty value also counts.
- **Default:** unset

When it is set, the driver reads the token from `/snowflake/session/spcs_token`. If that file is missing or unreadable, the driver logs a warning and continues without the token.

## TLS

### SNOWFLAKE_TLS_CIPHERS

Restricts the TLS cipher suites the driver offers.

- **Type:** Colon-separated cipher suite names, for example `TLS_AES_256_GCM_SHA384:ECDHE-RSA-AES128-GCM-SHA256`
- **Default:** unset (built-in suites)

A name that starts with `TLS_` applies to TLS 1.3. Every other name applies to TLS 1.2. A TLS version with no names in the list keeps its built-in suites. A blank value counts as unset. The variable is read only from the process environment, so a connection string cannot change it.

The connection fails to open in these cases:

- A name is not a known suite, for example `NOT_A_CIPHER_SUITE`.
- A known suite is not offered by this build.
- The list contains no names at all, for example a value of only `:`.
- The value is not valid Unicode.

## Telemetry

### SNOWFLAKE_DISABLE_PLATFORM_DETECTION

Turns off cloud platform detection, which adds the hosting platform to telemetry.

- **Type:** Boolean. `true` (any letter case) or `1` disables detection. `false` (any letter case) or `0` leaves it on. Surrounding whitespace is ignored. Any other non-empty value is ignored with a warning, and detection stays on.
- **Default:** `false`

The `disable_platform_detection` connection-string parameter, when set, takes precedence over the variable.

## Logging

### SF_SKIP_WARNING_FOR_READ_PERMISSIONS_ON_CONFIG_FILE

Silences the warning about a configuration file that other users can read.

- **Type:** Any value. Setting the variable to an empty value also counts.
- **Default:** unset

A configuration file that other users can write to is still rejected.

## Credential cache

### SF_TEMPORARY_CREDENTIAL_CACHE_DIR

The folder for the file-based credential cache.

- **Type:** Path. The folder must already exist.
- **Default:** unset. The driver picks a folder under the user's cache directory.

The driver uses the operating system keystore when one is available: macOS Keychain, Windows Credential Manager, or the Linux Secret Service or keyutils. The file cache is used only on Linux when neither is reachable. An empty value counts as unset.

## Notes

- **Integer parsing:** Values that overflow `int` or contain decimals are treated as invalid and fall back to the default.
- **Read timing:** The driver reads `SF_CRL_VALIDITY_TIME` and `SF_CRL_CACHE_REMOVAL_DELAY` on first use and keeps the values for the life of the process. Changing them after that has no effect.
