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
| `SNOWFLAKE_PLATFORM_DETECTION_TIMEOUT_MS` | integer (milliseconds) | `2000` | Time limit for each cloud platform check |
| `SF_CHUNK_DOWNLOAD_IDLE_TIMEOUT` | integer (seconds) | unset (no timeout) | Stops a result chunk download that receives no data for this long |
| `SNOWFLAKE_DISABLE_HTTP_CLIENT_CACHE` | boolean | `false` | Builds a new HTTP client for every connection |
| `SNOWFLAKE_RUNNING_INSIDE_XP` | any value | unset | Routes queries through a host-provided backend instead of HTTP |
| `SNOWFLAKE_TROUBLESHOOTING_ENABLED` | boolean | `false` | Writes a diagnostic log file and runs connection diagnostics |
| `SNOWFLAKE_TROUBLESHOOTING_REPORT_PATH` | path | current directory | Folder for the diagnostic log file |
| `SF_SKIP_WARNING_FOR_READ_PERMISSIONS_ON_CONFIG_FILE` | any value | unset | Silences the warning for a config file readable by other users |
| `SF_TEMPORARY_CREDENTIAL_CACHE_DIR` | path | unset | Folder for the file-based credential cache |
| `SF_TEMPORARY_CREDENTIAL_CACHE_FILE_NAME` | file name | `credential_cache_v2.json` | Name of the file-based credential cache |
| `AWS_EC2_METADATA_SERVICE_ENDPOINT` | URL | `http://169.254.169.254` | Address of the AWS metadata service used for region discovery |
| `AWS_REGION`, `AWS_DEFAULT_REGION` | string | unset | AWS region for Workload Identity, checked before the metadata service |
| `SNOWFLAKE_ACCOUNT`, `SNOWFLAKE_HOST`, `SNOWFLAKE_DATABASE`, `SNOWFLAKE_SCHEMA` | string | unset | Connection defaults inside Snowpark Container Services, set by the platform |
| `HTTP_PROXY`, `HTTPS_PROXY`, `NO_PROXY` | URL, URL, host list | unset | Proxy settings, read only when `use_proxy_env` is `true` |
| `XDG_CACHE_HOME`, `HOME` | path | set by the system | Root of the default file-based credential cache folder |
| `AZURE_CLIENT_ID`, `AZURE_TENANT_ID`, `AZURE_FEDERATED_TOKEN_FILE` | string, string, path | unset | Azure Kubernetes Service workload identity, set by the Azure runtime |
| `IDENTITY_ENDPOINT`, `IDENTITY_HEADER` | URL, secret | unset | Azure Functions and App Service managed identity, set by the Azure runtime |
| `MSI_ENDPOINT`, `MSI_SECRET` | URL, secret | unset | Azure ML and legacy managed identity, set by the Azure runtime |
| `MANAGED_IDENTITY_CLIENT_ID`, `DEFAULT_IDENTITY_CLIENT_ID` | string | unset | Client ID of the user-assigned Azure managed identity |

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

When it is set, the driver also fills the account, host, database and schema from `SNOWFLAKE_ACCOUNT`, `SNOWFLAKE_HOST`, `SNOWFLAKE_DATABASE` and `SNOWFLAKE_SCHEMA`, which the platform injects into the container. The connection string and connection configuration files take precedence over these values. Empty values are ignored.

### Azure managed identity variables

The Azure runtime sets these variables. Nothing needs to set them by hand, except `MANAGED_IDENTITY_CLIENT_ID` to choose a user-assigned identity. They apply when the Workload Identity provider is `AZURE`. The driver tries these sources in order and uses the first one that applies:

1. **Azure Kubernetes Service workload identity.** `AZURE_CLIENT_ID`, `AZURE_TENANT_ID` and `AZURE_FEDERATED_TOKEN_FILE` are all set and non-empty, and the file named by `AZURE_FEDERATED_TOKEN_FILE` can be read. The driver exchanges that token with Entra ID directly. A missing file means this is not AKS, and the next source is tried. A file that exists but cannot be read fails the connection. A workload identity impersonation path is not supported here and fails the connection.
2. **Azure Functions and App Service.** `IDENTITY_ENDPOINT` is set and non-empty. `IDENTITY_HEADER` must also be set, otherwise the connection fails.
3. **Azure ML and legacy managed identity.** `MSI_ENDPOINT` and `MSI_SECRET` are both set and non-empty.
4. **Azure instance metadata service (IMDS)**, when none of the above applies.

The managed identity client ID is taken from the `workload_identity_azure_client_id` connection-string parameter, then `MANAGED_IDENTITY_CLIENT_ID`, then `AZURE_CLIENT_ID`. For the Azure ML source, `DEFAULT_IDENTITY_CLIENT_ID` is the last fallback. When none is set, the system-assigned identity is used. Empty values count as unset.

`IDENTITY_HEADER` and `MSI_SECRET` are secrets.

### AWS_EC2_METADATA_SERVICE_ENDPOINT

The address of the AWS instance metadata service that Workload Identity uses to discover the region.

- **Type:** URL
- **Default:** `http://169.254.169.254`

This is the convention used by the AWS SDKs for redirecting the metadata service, for example to a test double. An empty value counts as unset.

### AWS_REGION, AWS_DEFAULT_REGION

The AWS region that Workload Identity signs its attestation for.

- **Type:** String
- **Default:** unset

The driver takes the region from `AWS_REGION`, then `AWS_DEFAULT_REGION`, and asks the instance metadata service only when neither is set. When the metadata service gives no region either, the driver uses `us-east-1`. Empty values count as unset.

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

### SNOWFLAKE_PLATFORM_DETECTION_TIMEOUT_MS

The time limit for each cloud platform check that platform detection runs.

- **Type:** Integer, in milliseconds
- **Default:** `2000`

The `platform_detection_timeout_ms` connection-string parameter takes precedence. A value that is blank or not a whole number is ignored and the default applies. A negative value counts as `0`, which skips the network checks. A value above `5000` is lowered to `5000`. Both adjustments are logged as warnings.

## HTTP client

### SNOWFLAKE_DISABLE_HTTP_CLIENT_CACHE

Makes every connection build its own HTTP client instead of reusing the driver's most recent one.

- **Type:** Boolean. `true` (any letter case) or `1` enables it. Any other value leaves it off.
- **Default:** `false`

The driver reads the variable once, when it starts, so changing it later in the same process has no effect.

### HTTP_PROXY, HTTPS_PROXY, NO_PROXY

The standard proxy variables, in upper or lower case.

- **Type:** URL for `HTTP_PROXY` and `HTTPS_PROXY`, comma-separated hosts for `NO_PROXY`
- **Default:** unset

The driver reads them only when the `use_proxy_env` connection-string parameter is `true` and the connection string sets no proxy. `use_proxy_env` defaults to `false`.

## Result chunks

### SF_CHUNK_DOWNLOAD_IDLE_TIMEOUT

The time a result chunk download may receive no data before it is retried.

- **Type:** Integer, in seconds. `0` or a negative value disables the timeout.
- **Default:** unset. The driver applies no timeout to chunk downloads.

The `chunk_download_read_timeout` connection-string parameter, in seconds, takes precedence. A value that is not a whole number is ignored.

## Snowflake execution platform

### SNOWFLAKE_RUNNING_INSIDE_XP

Tells the driver that it runs in a Snowflake execution platform sandbox that has no outbound network access. The platform supplies query and login transport through a host-provided backend.

- **Type:** Any value. Setting the variable to an empty value also counts.
- **Default:** unset

The driver reads the variable once, when it starts. When it is set, the driver does not fall back to HTTP: opening a connection fails if the host has not registered a backend. The setting cannot come from connection parameters. Without the variable, a registered host backend is ignored with a warning.

## Troubleshooting

### SNOWFLAKE_TROUBLESHOOTING_ENABLED

Turns on troubleshooting mode: the driver writes all of its log events to a file and runs connection diagnostics before each connection.

- **Type:** Boolean. `true`, `1`, `yes` or `on`, in any letter case, enables it. Any other value leaves it off.
- **Default:** `false`

The driver reads the variable once, when it starts. The log file is named `sf_driver_troubleshooting.log`.

### SNOWFLAKE_TROUBLESHOOTING_REPORT_PATH

The folder that receives the troubleshooting log file.

- **Type:** Path
- **Default:** unset. The driver uses the current working directory.

The driver reads the variable once, when it starts, and creates the folder if it does not exist. An empty value is a relative path, so the file also goes to the current working directory. If the folder cannot be created, the driver prints a message to standard error and writes no troubleshooting log file. The variable has no effect unless `SNOWFLAKE_TROUBLESHOOTING_ENABLED` enables troubleshooting.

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

When this variable is unset, the folder is chosen in this order: `$XDG_CACHE_HOME/snowflake`, then `$HOME/.cache/snowflake`. The root folder, `$XDG_CACHE_HOME` or `$HOME`, must already exist, and the driver creates the subfolders.

### SF_TEMPORARY_CREDENTIAL_CACHE_FILE_NAME

The name of the file-based credential cache. It is a file name, not a path.

- **Type:** String
- **Default:** `credential_cache_v2.json`

An empty value counts as unset. The variable only matters when the file cache is used (see `SF_TEMPORARY_CREDENTIAL_CACHE_DIR`).

## Not supported

These variables from earlier driver versions have no effect in this driver.

- **`SF_CLIENT_CONFIG_FILE`:** Easy Logging is not supported. Configure logging through the logging providers of your application.
- **`SF_PUT_DISABLE_IN_MEMORY_COMPRESS`:** the driver chooses how PUT compression is buffered. The uploaded bytes are the same.
- **`SF_CHUNK_DOWNLOAD_READ_TIMEOUT`:** the driver has no limit on a single read of a chunk download. The inactivity timeout is `SF_CHUNK_DOWNLOAD_IDLE_TIMEOUT`.

## Notes

- **Integer parsing:** Values that overflow `int` or contain decimals are treated as invalid and fall back to the default. `SNOWFLAKE_PLATFORM_DETECTION_TIMEOUT_MS` is the exception: it is read as a 64-bit integer, so a value such as `3000000000` is lowered to `5000` rather than ignored. Only a value outside the 64-bit range falls back to the default.
- **Read timing:** The driver reads `SF_CRL_VALIDITY_TIME` and `SF_CRL_CACHE_REMOVAL_DELAY` on first use and keeps the values for the life of the process. Changing them after that has no effect.
