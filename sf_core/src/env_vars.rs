/// Snowflake home directory override — if set, replaces `~/.snowflake/`.
pub const SNOWFLAKE_HOME: &str = "SNOWFLAKE_HOME";

/// Name of the connection profile to use when no explicit connection details
/// are provided. Overrides `default_connection_name` in `config.toml`.
pub const SNOWFLAKE_DEFAULT_CONNECTION_NAME: &str = "SNOWFLAKE_DEFAULT_CONNECTION_NAME";

/// Set by Snowpark Container Services (SPCS) to signal the process is running
/// inside a container. Presence (any value) enables the SPCS auth side-channel
/// and auto-reading of the connection env vars below.
pub const SNOWFLAKE_RUNNING_INSIDE_SPCS: &str = "SNOWFLAKE_RUNNING_INSIDE_SPCS";

/// Set by Snowflake's execution platform (XP) to signal the process is running
/// inside a stored-procedure sandbox. Presence, including an empty value, enables
/// the backend XP registers; it is never read from connection parameters.
pub const SNOWFLAKE_RUNNING_INSIDE_XP: &str = "SNOWFLAKE_RUNNING_INSIDE_XP";

/// Connection parameters injected by SPCS into the container environment.
/// Only read when `SNOWFLAKE_RUNNING_INSIDE_SPCS` is set.
pub const SNOWFLAKE_ACCOUNT: &str = "SNOWFLAKE_ACCOUNT";
pub const SNOWFLAKE_HOST: &str = "SNOWFLAKE_HOST";
pub const SNOWFLAKE_DATABASE: &str = "SNOWFLAKE_DATABASE";
pub const SNOWFLAKE_SCHEMA: &str = "SNOWFLAKE_SCHEMA";

/// Local port for the EXTERNALBROWSER login callback. Read by the Python
/// wrapper only, as `browser_redirect_port` below connection profiles and
/// explicit settings.
pub const SF_AUTH_SOCKET_PORT: &str = "SF_AUTH_SOCKET_PORT";

/// Suppress the permissions warning when reading config files with loose
/// filesystem permissions. Useful in CI environments.
pub const SF_SKIP_WARNING_FOR_READ_PERMISSIONS_ON_CONFIG_FILE: &str =
    "SF_SKIP_WARNING_FOR_READ_PERMISSIONS_ON_CONFIG_FILE";

/// Override path to the ODBC `sf.odbc.ini` configuration file, taking
/// precedence over the default search path when it names an existing file.
pub const SF_ODBC_INI: &str = "SF_ODBC_INI";

/// Override directory for the token credential cache file.
pub const SF_TEMPORARY_CREDENTIAL_CACHE_DIR: &str = "SF_TEMPORARY_CREDENTIAL_CACHE_DIR";

/// Override filename (not path) for the token credential cache file.
pub const SF_TEMPORARY_CREDENTIAL_CACHE_FILE_NAME: &str = "SF_TEMPORARY_CREDENTIAL_CACHE_FILE_NAME";

/// XDG base directory for user-specific cache data, used as a fallback for
/// the credential cache path when `SF_TEMPORARY_CREDENTIAL_CACHE_DIR` is unset.
pub const XDG_CACHE_HOME: &str = "XDG_CACHE_HOME";

/// User home directory, used as a final fallback for the credential cache path.
pub const HOME: &str = "HOME";

/// Disable automatic platform / cloud-provider detection.
/// Only the literal `true`, case-insensitive, turns detection off.
pub const SNOWFLAKE_DISABLE_PLATFORM_DETECTION: &str = "SNOWFLAKE_DISABLE_PLATFORM_DETECTION";

/// When `true` (case-insensitive) or `1`, every connection builds a new REST
/// HTTP client instead of reusing the driver's most recent one. Read once when
/// the driver is created.
pub const SNOWFLAKE_DISABLE_HTTP_CLIENT_CACHE: &str = "SNOWFLAKE_DISABLE_HTTP_CLIENT_CACHE";

/// Per-detector platform-detection timeout in milliseconds.
/// Used when the connection setting is unset.
pub const SNOWFLAKE_PLATFORM_DETECTION_TIMEOUT_MS: &str = "SNOWFLAKE_PLATFORM_DETECTION_TIMEOUT_MS";

/// Test-only override for the browser opener used during external-browser auth.
/// Set to `"noop"` to suppress actual browser launches in tests.
pub const SF_TEST_BROWSER_OPENER: &str = "SF_TEST_BROWSER_OPENER";

/// Enable diagnostic file logging (layer-file) with no level filter.
/// When `"true"`, all log events (core and wrapper) are written to a file.
pub const SNOWFLAKE_TROUBLESHOOTING_ENABLED: &str = "SNOWFLAKE_TROUBLESHOOTING_ENABLED";

/// Directory for diagnostic log files when troubleshooting is enabled.
/// Defaults to the current working directory if unset.
pub const SNOWFLAKE_TROUBLESHOOTING_REPORT_PATH: &str = "SNOWFLAKE_TROUBLESHOOTING_REPORT_PATH";

// ---------------------------------------------------------------------------
// Azure Workload Identity Federation
//
// All of the variables below are set by the Azure runtime (App Service /
// Functions host, Azure ML, or the AKS Azure Workload Identity mutating webhook),
// not by the driver or the user.
// ---------------------------------------------------------------------------

/// Client ID of the user-assigned Managed Identity to request a token for.
/// Unset or empty ⇒ fall back to [`AZURE_CLIENT_ID`], then Azure ML's default
/// identity (MSI endpoints only) or the system-assigned identity.
pub const MANAGED_IDENTITY_CLIENT_ID: &str = "MANAGED_IDENTITY_CLIENT_ID";

/// Azure ML default Managed Identity client ID; fallback only for MSI endpoints.
pub const DEFAULT_IDENTITY_CLIENT_ID: &str = "DEFAULT_IDENTITY_CLIENT_ID";

/// Local Managed Identity token endpoint exposed by the Azure App Service /
/// Functions host. Paired with [`IDENTITY_HEADER`].
pub const IDENTITY_ENDPOINT: &str = "IDENTITY_ENDPOINT";

/// Shared secret required by the [`IDENTITY_ENDPOINT`] token endpoint, sent in
/// the `X-IDENTITY-HEADER` request header.
pub const IDENTITY_HEADER: &str = "IDENTITY_HEADER";

/// Local token endpoint exposed by Azure ML and legacy Azure Functions.
/// Paired with [`MSI_SECRET`], using the `2017-09-01` MSI protocol.
pub const MSI_ENDPOINT: &str = "MSI_ENDPOINT";

/// Shared secret for [`MSI_ENDPOINT`], sent in the `secret` request header.
pub const MSI_SECRET: &str = "MSI_SECRET";

/// AKS Workload Identity: client ID of the Entra ID application registration
/// that the pod's federated identity credential is bound to.
pub const AZURE_CLIENT_ID: &str = "AZURE_CLIENT_ID";

/// AKS Workload Identity: Entra ID tenant that issues the access token.
pub const AZURE_TENANT_ID: &str = "AZURE_TENANT_ID";

/// AKS Workload Identity: path to the projected Kubernetes service-account
/// token that is exchanged with Entra ID for an access token.
pub const AZURE_FEDERATED_TOKEN_FILE: &str = "AZURE_FEDERATED_TOKEN_FILE";

/// Additive escape hatch for the WORKLOAD_IDENTITY host allowlist: a
/// comma-separated list of extra hostname suffixes recognized alongside the
/// built-in `snowflakecomputing.com`/`.cn`/`.mil` suffixes. Read only from
/// the process environment, never from the DSN or connection parameters, so
/// connection configuration cannot influence the allowlist. Entries are
/// additive: they extend the recognized-host list and cannot disable it.
pub const SNOWFLAKE_WIF_ALLOWED_HOST_SUFFIXES: &str = "SNOWFLAKE_WIF_ALLOWED_HOST_SUFFIXES";

/// Colon-separated TLS cipher allow-list for every client this process builds.
///
/// Read only from the process environment, never from the DSN or connection
/// parameters. A name that starts with `TLS_` selects a TLS 1.3 suite
/// (`TLS_AES_128_GCM_SHA256`). Any other name selects a TLS 1.2 suite
/// (`ECDHE-RSA-AES256-GCM-SHA384`). Names for one version do not change the
/// suites of the other. Empty or whitespace is the same as unset. An
/// unrecognized name, a suite this build does not offer, or an enabled
/// protocol version left with no suite makes the connection fail with an
/// error. The process keeps running.
pub const SNOWFLAKE_TLS_CIPHERS: &str = "SNOWFLAKE_TLS_CIPHERS";

/// AWS SDK convention for retargeting the EC2 metadata service in tests.
/// Unset or empty keeps `http://169.254.169.254`.
pub const AWS_EC2_METADATA_SERVICE_ENDPOINT: &str = "AWS_EC2_METADATA_SERVICE_ENDPOINT";

/// AWS region used for AWS Workload Identity Federation attestation.
pub const AWS_REGION: &str = "AWS_REGION";

/// Fallback AWS region environment variable checked when `AWS_REGION` is unset.
pub const AWS_DEFAULT_REGION: &str = "AWS_DEFAULT_REGION";

/// OTLP export timeout in milliseconds. Applies when the signal-specific
/// timeout below is unset. The OpenTelemetry default is 10000.
pub const OTEL_EXPORTER_OTLP_TIMEOUT: &str = "OTEL_EXPORTER_OTLP_TIMEOUT";

/// Trace-export timeout in milliseconds. Overrides `OTEL_EXPORTER_OTLP_TIMEOUT`
/// for the OTLP trace client.
pub const OTEL_EXPORTER_OTLP_TRACES_TIMEOUT: &str = "OTEL_EXPORTER_OTLP_TRACES_TIMEOUT";

/// Metrics-export timeout in milliseconds. Overrides `OTEL_EXPORTER_OTLP_TIMEOUT`
/// for the OTLP metrics client.
pub const OTEL_EXPORTER_OTLP_METRICS_TIMEOUT: &str = "OTEL_EXPORTER_OTLP_METRICS_TIMEOUT";
