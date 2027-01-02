//! Canonical Snowflake connection-parameter registry.
//!
//! This crate is the single source of truth for the set of supported
//! configuration parameters (`PARAM_DEFS`), their metadata, aliases, scopes,
//! and default values. It is intentionally free of any `sf_core` dependency so
//! that both `sf_core` (the driver) and `sf_params_codegen` (the wrapper code
//! generator) can consume it without a dependency cycle.
//!
//! Default values are expressed as the [`DefaultValue`] IR rather than a
//! `sf_core` runtime type, keeping this crate std-only. `sf_core` converts a
//! `DefaultValue` into its own `Setting` at the boundary.

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::fmt;

use std::sync::LazyLock;

/// A parameter's static default value.
///
/// This is the crate-local, `sf_core`-independent representation of a default.
/// It mirrors the shape of `sf_core`'s `Setting` enum but stores only
/// compile-time-constant data (`&'static str` / `&'static [u8]`) so the whole
/// registry remains a `static` with no allocation and no external types.
/// `sf_core` provides `From<DefaultValue> for Setting` to materialize it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum DefaultValue {
    String(&'static str),
    Bytes(&'static [u8]),
    Int(i64),
    Double(f64),
    Bool(bool),
}

/// A strongly-typed wrapper around a canonical parameter name.
///
/// Provides compile-time safety over bare `&str` keys while remaining
/// zero-cost at runtime (it is `Copy` and stores a `&'static str`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ParamKey(pub(crate) &'static str);

impl ParamKey {
    /// Wrap a name that has no `param_names` constant, such as a synthetic
    /// [`ParamDef`] built in a test. Prefer the `param_names` constants.
    pub const fn new(name: &'static str) -> ParamKey {
        ParamKey(name)
    }

    pub const fn as_str(&self) -> &'static str {
        self.0
    }
}

impl fmt::Display for ParamKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.0)
    }
}

impl From<ParamKey> for String {
    fn from(key: ParamKey) -> String {
        key.0.to_owned()
    }
}

impl AsRef<str> for ParamKey {
    fn as_ref(&self) -> &str {
        self.0
    }
}

/// Canonical parameter name constants.
///
/// Use these instead of bare string literals when referencing parameter names
/// in production code.  This gives compile-time typo detection and
/// find-all-references support.
pub mod param_names {
    use super::ParamKey;

    pub const ACCOUNT: ParamKey = ParamKey("account");
    pub const HOST: ParamKey = ParamKey("host");
    pub const PORT: ParamKey = ParamKey("port");
    pub const PROTOCOL: ParamKey = ParamKey("protocol");
    pub const SSL: ParamKey = ParamKey("ssl");
    pub const SERVER_URL: ParamKey = ParamKey("server_url");
    pub const URL: ParamKey = ParamKey("url");
    pub const PRESERVE_UNDERSCORES_IN_HOSTNAME: ParamKey =
        ParamKey("preserve_underscores_in_hostname");
    pub const USER: ParamKey = ParamKey("user");
    pub const PASSWORD: ParamKey = ParamKey("password");
    pub const AUTHENTICATOR: ParamKey = ParamKey("authenticator");
    pub const PRIVATE_KEY: ParamKey = ParamKey("private_key");
    pub const PRIVATE_KEY_FILE: ParamKey = ParamKey("private_key_file");
    pub const PRIVATE_KEY_PASSWORD: ParamKey = ParamKey("private_key_password");
    pub const JWT_TIMEOUT: ParamKey = ParamKey("jwt_timeout");
    pub const ENABLE_DPOP_BOUND_SESSION: ParamKey = ParamKey("enable_dpop_bound_session");
    pub const TOKEN: ParamKey = ParamKey("token");
    pub const TOKEN_FILE_PATH: ParamKey = ParamKey("token_file_path");
    pub const EXTERNAL_SESSION_ID: ParamKey = ParamKey("external_session_id");
    pub const PASSCODE: ParamKey = ParamKey("passcode");
    pub const PASSCODE_IN_PASSWORD: ParamKey = ParamKey("passcodeInPassword");
    pub const CLIENT_STORE_TEMPORARY_CREDENTIAL: ParamKey =
        ParamKey("client_store_temporary_credential");
    pub const DATABASE: ParamKey = ParamKey("database");
    pub const SCHEMA: ParamKey = ParamKey("schema");
    pub const WAREHOUSE: ParamKey = ParamKey("warehouse");
    pub const ROLE: ParamKey = ParamKey("role");
    pub const TIMEZONE: ParamKey = ParamKey("timezone");
    pub const AUTOCOMMIT: ParamKey = ParamKey("autocommit");
    pub const CLIENT_TIMESTAMP_TYPE_MAPPING: ParamKey = ParamKey("client_timestamp_type_mapping");
    pub const CLIENT_METADATA_REQUEST_USE_CONNECTION_CTX: ParamKey =
        ParamKey("client_metadata_request_use_connection_ctx");
    pub const SERVICE_NAME: ParamKey = ParamKey("service_name");
    pub const GCS_USE_DOWNSCOPED_CREDENTIAL: ParamKey = ParamKey("gcs_use_downscoped_credential");
    pub const CLIENT_OUT_OF_BAND_TELEMETRY_ENABLED: ParamKey =
        ParamKey("client_out_of_band_telemetry_enabled");
    pub const ODBC_QUERY_RESULT_FORMAT: ParamKey = ParamKey("odbc_query_result_format");
    pub const DOTNET_QUERY_RESULT_FORMAT: ParamKey = ParamKey("dotnet_query_result_format");
    pub const SECONDARY_ROLES: ParamKey = ParamKey("secondary_roles");
    pub const CONNECTION_NAME: ParamKey = ParamKey("connection_name");
    pub const CUSTOM_ROOT_STORE_PATH: ParamKey = ParamKey("custom_root_store_path");
    pub const EXTRA_ROOT_STORE_PATH: ParamKey = ParamKey("extra_root_store_path");
    pub const VERIFY_HOSTNAME: ParamKey = ParamKey("verify_hostname");
    pub const VERIFY_CERTIFICATES: ParamKey = ParamKey("verify_certificates");
    pub const TLS_SKIP_VERIFY: ParamKey = ParamKey("tls_skip_verify");
    pub const MIN_TLS_VERSION: ParamKey = ParamKey("min_tls_version");
    pub const MAX_TLS_VERSION: ParamKey = ParamKey("max_tls_version");
    pub const TLS_PREFER_POST_QUANTUM: ParamKey = ParamKey("tls_prefer_post_quantum");
    pub const CRL_CHECK_MODE: ParamKey = ParamKey("crl_check_mode");
    pub const CRL_ENABLE_DISK_CACHING: ParamKey = ParamKey("crl_enable_disk_caching");
    pub const CRL_ENABLE_MEMORY_CACHING: ParamKey = ParamKey("crl_enable_memory_caching");
    pub const CRL_CACHE_DIR: ParamKey = ParamKey("crl_cache_dir");
    pub const CRL_ALLOW_CERTIFICATES_WITHOUT_CRL_URL: ParamKey =
        ParamKey("crl_allow_certificates_without_crl_url");
    pub const CRL_MAX_DOWNLOAD_SIZE: ParamKey = ParamKey("crl_max_download_size");
    pub const CRL_VALIDITY_TIME: ParamKey = ParamKey("crl_validity_time");
    pub const CRL_ON_DISK_CACHE_REMOVAL_DELAY: ParamKey =
        ParamKey("crl_on_disk_cache_removal_delay");
    pub const CRL_CACHE_CLEANUP_INTERVAL: ParamKey = ParamKey("crl_cache_cleanup_interval");
    pub const CRL_CACHE_START_CLEANUP: ParamKey = ParamKey("crl_cache_start_cleanup");
    pub const CRL_UNSAFE_SKIP_FILE_PERMISSIONS_CHECK: ParamKey =
        ParamKey("crl_unsafe_skip_file_permissions_check");
    pub const CRL_HTTP_TIMEOUT: ParamKey = ParamKey("crl_http_timeout");
    pub const CRL_CONNECTION_TIMEOUT: ParamKey = ParamKey("crl_connection_timeout");
    pub const ASYNC_EXECUTION: ParamKey = ParamKey("async_execution");
    pub const MULTI_STATEMENT_COUNT: ParamKey = ParamKey("multi_statement_count");
    pub const QUERY_TAG: ParamKey = ParamKey("query_tag");
    pub const SKIP_UPLOAD_ON_CONTENT_MATCH: ParamKey = ParamKey("skip_upload_on_content_match");
    pub const CWD: ParamKey = ParamKey("cwd");
    pub const PUT_FASTFAIL: ParamKey = ParamKey("put_fastfail");
    pub const GET_FASTFAIL: ParamKey = ParamKey("get_fastfail");
    pub const PUT_COMPRESS_LEVEL: ParamKey = ParamKey("put_compress_level");
    pub const PUT_TEMPDIR: ParamKey = ParamKey("put_tempdir");
    pub const AUTHENTICATION_TIMEOUT: ParamKey = ParamKey("authentication_timeout");
    /// Local `EXTERNALBROWSER` callback port. `0` and omitted both bind an
    /// ephemeral port. Node-only: other wrappers have no equivalent option.
    pub const BROWSER_REDIRECT_PORT: ParamKey = ParamKey("browser_redirect_port");
    pub const OKTA_USERNAME: ParamKey = ParamKey("okta_username");
    pub const DISABLE_SAML_URL_CHECK: ParamKey = ParamKey("disable_saml_url_check");
    pub const DISABLE_PARALLEL_USER_PROMPT: ParamKey = ParamKey("disable_parallel_user_prompt");
    pub const DISABLE_QUERY_CONTEXT_CACHE: ParamKey = ParamKey("disable_query_context_cache");
    pub const INCLUDE_RETRY_REASON: ParamKey = ParamKey("include_retry_reason");
    pub const SERIALIZE_SESSION_OPERATIONS: ParamKey = ParamKey("serialize_session_operations");
    pub const LOG_MAX_QUERY_LENGTH: ParamKey = ParamKey("log_max_query_length");
    pub const LOG_QUERY_TEXT: ParamKey = ParamKey("log_query_text");
    pub const LOG_QUERY_PARAMETERS: ParamKey = ParamKey("log_query_parameters");
    pub const CLIENT_TELEMETRY_ENABLED: ParamKey = ParamKey("CLIENT_TELEMETRY_ENABLED");
    /// Client-side telemetry opt-out. Distinct from the server session parameter
    /// [`CLIENT_TELEMETRY_ENABLED`].
    pub const CLIENT_TELEMETRY_OPTIN: ParamKey = ParamKey("client_telemetry_optin");
    pub const CLIENT_SESSION_KEEP_ALIVE: ParamKey = ParamKey("CLIENT_SESSION_KEEP_ALIVE");
    pub const CLIENT_SESSION_KEEP_ALIVE_HEARTBEAT_FREQUENCY: ParamKey =
        ParamKey("CLIENT_SESSION_KEEP_ALIVE_HEARTBEAT_FREQUENCY");
    // ── OAuth (cross-driver configuration matrix) ─────────────────────────
    pub const OAUTH_CLIENT_ID: ParamKey = ParamKey("oauth_client_id");
    pub const OAUTH_CLIENT_SECRET: ParamKey = ParamKey("oauth_client_secret");
    pub const OAUTH_AUTHORIZATION_URL: ParamKey = ParamKey("oauth_authorization_url");
    pub const OAUTH_TOKEN_REQUEST_URL: ParamKey = ParamKey("oauth_token_request_url");
    pub const OAUTH_REDIRECT_URI: ParamKey = ParamKey("oauth_redirect_uri");
    pub const OAUTH_SCOPE: ParamKey = ParamKey("oauth_scope");
    pub const OAUTH_ENABLE_SINGLE_USE_REFRESH_TOKENS: ParamKey =
        ParamKey("oauth_enable_single_use_refresh_tokens");
    pub const OAUTH_DISABLE_PKCE: ParamKey = ParamKey("oauth_disable_pkce");
    pub const OAUTH_ENABLE_DPOP: ParamKey = ParamKey("oauth_enable_dpop");
    pub const OAUTH_CREDENTIALS_IN_BODY: ParamKey = ParamKey("oauth_credentials_in_body");
    // Logout configuration
    pub const SERVER_SESSION_KEEP_ALIVE: ParamKey = ParamKey("server_session_keep_alive");
    pub const ENABLE_SERVER_SESSION_KEEP_ALIVE_AUTO_DETECTION: ParamKey =
        ParamKey("enable_server_session_keep_alive_auto_detection");
    pub const LOGOUT_ERROR_STRATEGY: ParamKey = ParamKey("logout_error_strategy");
    pub const LOGOUT_TOTAL_TIMEOUT_SECONDS: ParamKey = ParamKey("logout_total_timeout_seconds");
    pub const LOGOUT_MAX_ATTEMPTS: ParamKey = ParamKey("logout_max_attempts");
    pub const LOGOUT_REQUEST_TIMEOUT_SECONDS: ParamKey = ParamKey("logout_request_timeout_seconds");
    // HTTP retry configuration
    pub const RETRY_MAX_ATTEMPTS: ParamKey = ParamKey("retry_max_attempts");
    pub const RETRY_WINDOW: ParamKey = ParamKey("retry_window");
    // Exponential-backoff curve, shared by the HTTP and PUT/GET retry
    // pipelines (a single set of knobs overrides both).
    pub const RETRY_BACKOFF_BASE_MS: ParamKey = ParamKey("retry_backoff_base_ms");
    pub const RETRY_BACKOFF_CAP_MS: ParamKey = ParamKey("retry_backoff_cap_ms");
    pub const RETRY_BACKOFF_FACTOR: ParamKey = ParamKey("retry_backoff_factor");
    pub const RETRY_BACKOFF_JITTER: ParamKey = ParamKey("retry_backoff_jitter");
    pub const RETRY_EXTRA_STATUS_CODES: ParamKey = ParamKey("retry_extra_status_codes");
    // PUT/GET file transfer configuration
    pub const PUT_GET_MAX_ATTEMPTS: ParamKey = ParamKey("put_get_max_attempts");
    pub const UPLOAD_STREAM_MAX_BUFFER_BYTES: ParamKey = ParamKey("upload_stream_max_buffer_bytes");
    /// JDBC-only. When `false`, client-side PUT/GET (file transfers) are
    /// rejected before dispatch with "File transfers have been disabled."
    /// Default `true`. Mirrors legacy snowflake-jdbc's `enablePutGet` client
    /// property and is only honored by wrappers that opt in via
    /// `WrapperPresets::honor_put_get_disable` (JDBC).
    pub const ENABLE_PUT_GET: ParamKey = ParamKey("enable_put_get");
    /// When `true`, skip file permission checks on `config.toml` and
    /// `connections.toml` during connection setup (SNOW-3548119). Use this
    /// in environments where file permissions cannot be controlled (shared CI
    /// runners, containers, mounted volumes). The `unsafe_` prefix signals that
    /// skipping the check weakens protection against local tampering. Default
    /// `false`. Unix-only; ignored on Windows.
    pub const UNSAFE_SKIP_CONFIG_FILE_PERMISSIONS_CHECK: ParamKey =
        ParamKey("unsafe_skip_config_file_permissions_check");
    pub const UNSAFE_FILE_WRITE: ParamKey = ParamKey("unsafe_file_write");
    // Application identity
    pub const CLIENT_APP_ID: ParamKey = ParamKey("client_app_id");
    pub const CLIENT_APP_VERSION: ParamKey = ParamKey("client_app_version");
    pub const APPLICATION: ParamKey = ParamKey("application");
    // Prefetch configuration
    pub const CLIENT_PREFETCH_THREADS: ParamKey = ParamKey("CLIENT_PREFETCH_THREADS");
    pub const CLIENT_MEMORY_LIMIT: ParamKey = ParamKey("CLIENT_MEMORY_LIMIT");
    // PUT/GET — S3 regional endpoint override. Server pushes this as the
    // session parameter `ENABLE_STAGE_S3_PRIVATELINK_FOR_US_EAST_1`; the
    // canonical name matches the field on `StageInfo` (and libsfclient's
    // `use_s3_regional_url` connection attribute).
    pub const USE_S3_REGIONAL_URL: ParamKey = ParamKey("use_s3_regional_url");
    pub const VALIDATE_DEFAULT_PARAMETERS: ParamKey = ParamKey("validate_default_parameters");
    pub const USE_CORE_ARROW: ParamKey = ParamKey("use_core_arrow");
    // ── Timeout configuration ──────────────────────────────────────────
    pub const CHUNK_DOWNLOAD_READ_TIMEOUT: ParamKey = ParamKey("chunk_download_read_timeout");
    pub const CONNECT_TIMEOUT: ParamKey = ParamKey("connect_timeout");
    pub const LOGIN_TIMEOUT: ParamKey = ParamKey("login_timeout");
    pub const PLATFORM_DETECTION_TIMEOUT_SECONDS: ParamKey =
        ParamKey("platform_detection_timeout_seconds");
    /// JDBC `platformDetectionTimeoutMs`. Milliseconds, not the Python seconds param.
    pub const PLATFORM_DETECTION_TIMEOUT_MS: ParamKey = ParamKey("platform_detection_timeout_ms");
    /// .NET `SessionTelemetryModuleFacade.SetFlushSize`. Records per connection that trigger a telemetry flush.
    pub const TELEMETRY_FLUSH_SIZE: ParamKey = ParamKey("telemetry_flush_size");
    /// .NET `SessionTelemetryModuleFacade.SetFlushInterval`. Milliseconds between periodic telemetry flushes.
    pub const TELEMETRY_FLUSH_INTERVAL_MS: ParamKey = ParamKey("telemetry_flush_interval_ms");
    /// JDBC `disablePlatformDetection`.
    pub const DISABLE_PLATFORM_DETECTION: ParamKey = ParamKey("disable_platform_detection");
    pub const QUERY_READ_TIMEOUT: ParamKey = ParamKey("query_read_timeout");
    pub const QUERY_TIMEOUT: ParamKey = ParamKey("query_timeout");
    pub const REQUEST_TIMEOUT: ParamKey = ParamKey("request_timeout");
    pub const RETRY_TIMEOUT: ParamKey = ParamKey("retry_timeout");
    pub const CLEANUP_WAIT: ParamKey = ParamKey("cleanup_wait");
    pub const ABORT_REQUEST_TIMEOUT: ParamKey = ParamKey("abort_request_timeout");
    // Proxy configuration
    pub const PROXY_HOST: ParamKey = ParamKey("proxy_host");
    pub const PROXY_PORT: ParamKey = ParamKey("proxy_port");
    pub const PROXY_SCHEME: ParamKey = ParamKey("proxy_scheme");
    pub const PROXY_USER: ParamKey = ParamKey("proxy_user");
    pub const PROXY_PASSWORD: ParamKey = ParamKey("proxy_password");
    pub const NO_PROXY: ParamKey = ParamKey("no_proxy");
    /// Full proxy URL `[scheme://][user:pass@]host[:port]`, accepted as the
    /// legacy ODBC `PROXY` connection string key.  Parsed in
    /// `build_proxy_config` and merged with the individual `proxy_*` fields,
    /// which override URL components when both are set.
    pub const PROXY: ParamKey = ParamKey("proxy");
    /// Whether to fall back to `HTTP_PROXY` / `HTTPS_PROXY` / `NO_PROXY`
    /// environment variables when no explicit proxy is configured.
    /// Default `false`: env detection is suppressed.
    pub const USE_PROXY_ENV: ParamKey = ParamKey("use_proxy_env");
    /// When `true` (default), an empty `PROXY` value explicitly disables the
    /// proxy and overrides config/env settings, mirroring legacy ODBC
    /// `AllowEmptyProxy=true`. When `false`, an empty value is ignored.
    pub const ALLOW_EMPTY_PROXY: ParamKey = ParamKey("allow_empty_proxy");
    /// ODBC-only. When `true`, a NULL `CatalogName` on catalog functions is
    /// replaced with the current database. When `false` (default, matching
    /// legacy snowflake-odbc `UseCurrentCatalog`), the catalog stays
    /// unconstrained unless `CLIENT_METADATA_REQUEST_USE_CONNECTION_CTX` fills
    /// it.
    pub const USE_CURRENT_CATALOG: ParamKey = ParamKey("use_current_catalog");
    /// ODBC-only. When 0 or greater, CHAR and VARCHAR columns whose
    /// `COLUMN_SIZE` is greater than this threshold are reported as
    /// `SQL_LONGVARCHAR`. Default `-1` leaves every string column as
    /// `SQL_VARCHAR`.
    pub const MAP_TO_LONG_VARCHAR: ParamKey = ParamKey("map_to_long_varchar");
    /// ODBC-only. Rewrites max-length TEXT `COLUMN_SIZE` (session max or
    /// 16 MiB) to this value before `MapToLongVarchar`. Default `-1` uses
    /// the session VARCHAR max.
    pub const DEFAULT_VARCHAR_SIZE: ParamKey = ParamKey("default_varchar_size");
    /// ODBC-only. Rewrites max-length BINARY `COLUMN_SIZE` (half the
    /// session VARCHAR max or 8 MiB) to this value. Default `-1` uses
    /// half the session VARCHAR max.
    pub const DEFAULT_BINARY_SIZE: ParamKey = ParamKey("default_binary_size");

    /// When `true`, run connectivity diagnostics during connect.
    /// Default `false`.
    pub const ENABLE_CONNECTION_DIAG: ParamKey = ParamKey("enable_connection_diag");
    /// Directory path where the diagnostic report file is written.
    /// Only used when `ENABLE_CONNECTION_DIAG` is `true`.
    pub const CONNECTION_DIAG_LOG_PATH: ParamKey = ParamKey("connection_diag_log_path");
    /// Path to a pre-fetched `allowlist.json` file used during diagnostics.
    /// When absent, the driver fetches the allowlist live via `system$allowlist()`.
    pub const CONNECTION_DIAG_ALLOWLIST_PATH: ParamKey = ParamKey("connection_diag_allowlist_path");
    // ── Session token authentication ────────────────────────────────────
    pub const SESSION_TOKEN: ParamKey = ParamKey("session_token");
    pub const MASTER_TOKEN: ParamKey = ParamKey("master_token");
    pub const MASTER_VALIDITY_IN_SECONDS: ParamKey = ParamKey("master_validity_in_seconds");

    // ── Workload Identity Federation (WIF) ────────────────────────────
    /// Cloud provider used for WIF attestation token acquisition.
    /// Required when authenticator = WORKLOAD_IDENTITY.
    /// Accepted values (case-insensitive): `AWS`, `AZURE`, `GCP`, `OIDC`.
    pub const WORKLOAD_IDENTITY_PROVIDER: ParamKey = ParamKey("workload_identity_provider");
    /// Override the Azure Entra resource URI for the managed-identity token
    /// request. Defaults to `api://fd3f753b-eed3-462c-b6a7-a4b5bb650aad`
    /// when absent.  Azure provider only.
    pub const WORKLOAD_IDENTITY_ENTRA_RESOURCE: ParamKey =
        ParamKey("workload_identity_entra_resource");
    /// Azure managed-identity client id (user-assigned MI). When absent, the
    /// driver falls back to `MANAGED_IDENTITY_CLIENT_ID` in the process
    /// environment, then `AZURE_CLIENT_ID`, then to the system-assigned identity.
    /// Azure provider only.
    pub const WORKLOAD_IDENTITY_AZURE_CLIENT_ID: ParamKey =
        ParamKey("workload_identity_azure_client_id");
    /// Comma-separated impersonation chain.
    /// AWS: IAM role ARNs to assume in order (e.g. `arn:aws:iam::123:role/A`).
    /// GCP: service account emails to impersonate in order.
    /// Not supported for AZURE or OIDC providers.
    pub const WORKLOAD_IDENTITY_IMPERSONATION_PATH: ParamKey =
        ParamKey("workload_identity_impersonation_path");
    /// When `true` (AWS provider only), acquire the WIF attestation via outbound
    /// STS `GetWebIdentityToken` instead of the default pre-signed
    /// `GetCallerIdentity` token. Takes precedence over
    /// `SNOWFLAKE_ENABLE_AWS_WIF_OUTBOUND_TOKEN`. Default `false`.
    pub const WORKLOAD_IDENTITY_AWS_USE_OUTBOUND_TOKEN: ParamKey =
        ParamKey("workload_identity_aws_use_outbound_token");
    /// AWS STS hostname for Workload Identity Federation. An http(s) URL keeps
    /// its scheme, host, port, and path. Unset or empty uses the regional STS host.
    pub const WIF_HOST: ParamKey = ParamKey("wif_host");
    /// Pre-acquired OIDC JWT forwarded directly to Snowflake.
    /// Required when `workload_identity_provider = OIDC`.
    /// Reuses the existing `token` param key for OIDC so callers that
    /// already set `token` do not need a separate key.
    pub const WORKLOAD_IDENTITY_TOKEN: ParamKey = ParamKey("token");

    // ── ODBC keywords the driver accepts and does not apply ───────────
    pub const DSN: ParamKey = ParamKey("dsn");
    pub const DRIVER: ParamKey = ParamKey("driver");
    pub const FILEDSN: ParamKey = ParamKey("filedsn");
    pub const SAVEFILE: ParamKey = ParamKey("savefile");
    pub const DESCRIPTION: ParamKey = ParamKey("description");
    pub const LOCALE: ParamKey = ParamKey("locale");
    pub const SETUP: ParamKey = ParamKey("setup");
    pub const DRIVER_ODBC_VER: ParamKey = ParamKey("driverodbcver");
    pub const API_LEVEL: ParamKey = ParamKey("apilevel");
    pub const SQL_LEVEL: ParamKey = ParamKey("sqllevel");
    pub const CONNECT_FUNCTIONS: ParamKey = ParamKey("connectfunctions");
    pub const TRACING: ParamKey = ParamKey("tracing");
    pub const CPTIMEOUT: ParamKey = ParamKey("cptimeout");
    // ── Deprecated ODBC connection-string keys ────────────────────────
    pub const TRANSLATE: ParamKey = ParamKey("translate");
    pub const LOG_LEVEL: ParamKey = ParamKey("log_level");
    pub const LOG_PATH: ParamKey = ParamKey("log_path");
    pub const LOG_FILE_SIZE: ParamKey = ParamKey("log_file_size");
    pub const LOG_FILE_COUNT: ParamKey = ParamKey("log_file_count");
    pub const CURL_VERBOSE_MODE: ParamKey = ParamKey("curl_verbose_mode");
    pub const ENABLE_PID_LOG_FILE_NAMES: ParamKey = ParamKey("enable_pid_log_file_names");
    pub const CLIENT_CONFIG_FILE: ParamKey = ParamKey("client_config_file");
    // ── Deprecated ODBC test-only connection-string knobs ─────────────
    pub const INJECT_CURL_TIMEOUT: ParamKey = ParamKey("inject_curl_timeout");
    pub const INJECT_INCIDENT1: ParamKey = ParamKey("inject_incident1");
    pub const CURL_NO_IDLE_CHECK: ParamKey = ParamKey("curl_no_idle_check");
    pub const DISABLE_STAGE_BIND_FALLBACK: ParamKey = ParamKey("disable_stage_bind_fallback");
    pub const STAGE_BIND_MAX_FILE_SIZE: ParamKey = ParamKey("stage_bind_max_file_size");
    pub const STAGE_BIND_THRESHOLD: ParamKey = ParamKey("stage_bind_threshold");
    // ── Deprecated ODBC CRL keys ──────────────────────────────────────
    pub const CRL_CHECK: ParamKey = ParamKey("crl_check");
    pub const CRL_ADVISORY: ParamKey = ParamKey("crl_advisory");
    // ── Deprecated ODBC OCSP keys (revocation is CRL) ─────────────────
    pub const DISABLE_OCSP_CHECK: ParamKey = ParamKey("disable_ocsp_check");
    pub const OCSP_FAIL_OPEN: ParamKey = ParamKey("ocsp_fail_open");
}

/// Default `retry_max_attempts` for general HTTP calls.
pub const DEFAULT_RETRY_MAX_ATTEMPTS: u32 = 16;
pub const DEFAULT_CHUNK_DOWNLOAD_MAX_ATTEMPTS: u32 = 6;
pub const DEFAULT_RETRY_WINDOW_SECS: u64 = 300;

/// Default `put_get_max_attempts` (mirrors the `ParamDef`).
pub const DEFAULT_PUT_GET_MAX_ATTEMPTS: u32 = 6;

/// Default `upload_stream_max_buffer_bytes`: legacy JDBC's
/// `FileBackedOutputStream.MAX_BUFFER_SIZE` (128 MiB, mirrors the `ParamDef`).
pub const DEFAULT_UPLOAD_STREAM_MAX_BUFFER_BYTES: u64 = 128 * 1024 * 1024;

/// Default `login_timeout` in seconds (mirrors the `ParamDef`).
pub const DEFAULT_LOGIN_TIMEOUT_SECS: u64 = 120;
pub const DEFAULT_JWT_TIMEOUT_SECS: i64 = 120;

/// Default `telemetry_flush_size`: buffered telemetry records that trigger a flush (mirrors the `ParamDef`).
pub const DEFAULT_TELEMETRY_FLUSH_SIZE: i64 = 100;
/// Largest accepted `telemetry_flush_size`.
pub const MAX_TELEMETRY_FLUSH_SIZE: i64 = 10_000;
/// Default `telemetry_flush_interval_ms` (mirrors the `ParamDef`).
pub const DEFAULT_TELEMETRY_FLUSH_INTERVAL_MS: i64 = 60_000;
/// Smallest accepted `telemetry_flush_interval_ms`.
pub const MIN_TELEMETRY_FLUSH_INTERVAL_MS: i64 = 1_000;
/// Largest accepted `telemetry_flush_interval_ms` (one day).
pub const MAX_TELEMETRY_FLUSH_INTERVAL_MS: i64 = 86_400_000;

pub const DEFAULT_CONNECT_TIMEOUT_SECS: u64 = 60;

/// ODBC's default `authentication_timeout` in seconds, matching the old
/// snowflake-odbc driver's `S_DEFAULT_LOGIN_TIMEOUT`. It replaces the registry
/// default for that wrapper only, and is applied underneath `connections.toml`
/// so a profile can still lower it.
pub const ODBC_DEFAULT_AUTHENTICATION_TIMEOUT_SECS: i64 = 300;

/// Default `query_timeout` in seconds. 0 = no timeout (queries can be long-running).
pub const DEFAULT_QUERY_TIMEOUT_SECS: u64 = 0;

/// Default `request_timeout` in seconds for non-login, non-query operations.
pub const DEFAULT_REQUEST_TIMEOUT_SECS: u64 = 120;

pub const DEFAULT_RETRY_TIMEOUT_SECS: u64 = 300;
pub const DEFAULT_QUERY_READ_TIMEOUT_SECS: u64 = 60;

/// Default `cleanup_wait` in seconds.
pub const DEFAULT_CLEANUP_WAIT_SECS: u64 = 5;

/// Default `abort_request_timeout` in seconds.
pub const DEFAULT_ABORT_REQUEST_TIMEOUT_SECS: u64 = 30;

/// Default `chunk_download_read_timeout` in seconds for wrappers that enable
/// the result chunk download inactivity timer by default.
pub const DEFAULT_CHUNK_DOWNLOAD_READ_TIMEOUT_SECS: u64 = 30;

/// Common exponential-backoff defaults shared by the HTTP and PUT/GET retry
/// pipelines. These are the single source of truth: both the `ParamDef`
/// defaults below and `RetryPolicy`'s backoff construction in
/// [`crate::config::retry`] reference them.
pub const DEFAULT_RETRY_BACKOFF_BASE_MS: u64 = 1000;
pub const DEFAULT_RETRY_BACKOFF_CAP_MS: u64 = 60_000;
pub const DEFAULT_RETRY_BACKOFF_FACTOR: f64 = 2.0;
/// Default backoff jitter strategy (see `Jitter` in [`crate::config::retry`]).
pub const DEFAULT_RETRY_BACKOFF_JITTER: &str = "symmetric";

/// Which API layer owns writes for a parameter.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ParamScope {
    Connection,
    Session,
    Statement,
}

/// The semantic type of a parameter's value, used for targeted log sanitization.
///
/// `Unspecified` — the value is a plain string and is either fully shown or
/// fully masked based on [`ParamDef::sensitive`].
///
/// `Url` — the value is expected to be a URL (or schemeless authority). The
/// logger keeps scheme, username, host, port, and path while masking any
/// embedded password and stripping query strings and fragments.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LogicalType {
    #[default]
    Unspecified,
    Url,
}

/// Identity of a language/protocol wrapper that talks to core.
///
/// Used by [`Alias`] scoping and [`ParamRegistry::resolve_for`] so the same
/// wire spelling can map to different canonicals depending on which wrapper
/// sent it (e.g. ODBC `LOGIN_TIMEOUT` vs JDBC `LOGIN_TIMEOUT`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Wrapper {
    Odbc,
    Jdbc,
    Python,
    NodeJs,
    DotNet,
}

/// How `config.toml` / `connections.toml` keys resolve for a wrapper.
///
/// `PythonKwargs` resolves under [`Wrapper::Python`] because the TOML format
/// originates in `snowflake-connector-python`; other wrappers' wire/DSN keys
/// (such as ODBC `server`, `uid`, `pwd`) are intentionally not accepted in
/// TOML profiles. `NodeJsNormalized` mirrors `snowflake-connector-nodejs`,
/// resolving `.toml_only()` aliases (`user`, `private_key_file`) and
/// converting lowercase `snake_case` keys to camelCase before connection-option
/// lookup.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TomlKeyStyle {
    PythonKwargs,
    NodeJsNormalized,
}

impl Wrapper {
    /// When true, connection options from this wrapper that do not resolve to a
    /// registered parameter are dropped instead of forwarded.
    pub const fn drops_unknown_options(self) -> bool {
        match self {
            Wrapper::NodeJs => true,
            Wrapper::Odbc | Wrapper::Jdbc | Wrapper::Python | Wrapper::DotNet => false,
        }
    }

    pub const fn toml_key_style(self) -> TomlKeyStyle {
        match self {
            Wrapper::NodeJs => TomlKeyStyle::NodeJsNormalized,
            Wrapper::Odbc | Wrapper::Jdbc | Wrapper::Python | Wrapper::DotNet => {
                TomlKeyStyle::PythonKwargs
            }
        }
    }
}

/// The unit a value supplied under an [`Alias`] is expressed in.
///
/// Core converts [`AliasUnit::Milliseconds`] values to the parameter's native
/// seconds before validation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AliasUnit {
    #[default]
    Native,
    Milliseconds,
}

/// Which wrappers may resolve a parameter's canonical name.
///
/// Shared core settings use [`VisibleTo::All`] so a newly added [`Wrapper`]
/// inherits them. Wrapper-owned settings use [`VisibleTo::Only`] so other
/// wrappers cannot resolve the canonical name — the same rule already applied
/// to scoped aliases. [`VisibleTo::AllExcept`] hides a shared setting from the
/// listed wrappers, for wrappers whose old driver never had it. `Only(&[])` is
/// a setting no wrapper resolves by name; a wrapper
/// sets it through internal options.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VisibleTo {
    All,
    Only(&'static [Wrapper]),
    AllExcept(&'static [Wrapper]),
}

/// An alternative accepted name for a parameter.
///
/// `wrapper: None` means the alias is accepted by every wrapper (global);
/// `Some(w)` means it is only visible when resolving in the context of `w`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Alias {
    pub name: &'static str,
    pub wrapper: Option<Wrapper>,
    pub unit: AliasUnit,
    pub toml_only: bool,
}

impl Alias {
    pub const fn global(name: &'static str) -> Self {
        Self {
            name,
            wrapper: None,
            unit: AliasUnit::Native,
            toml_only: false,
        }
    }

    pub const fn scoped(wrapper: Wrapper, name: &'static str) -> Self {
        Self {
            name,
            wrapper: Some(wrapper),
            unit: AliasUnit::Native,
            toml_only: false,
        }
    }

    pub const fn scoped_millis(wrapper: Wrapper, name: &'static str) -> Self {
        Self {
            name,
            wrapper: Some(wrapper),
            unit: AliasUnit::Milliseconds,
            toml_only: false,
        }
    }

    pub const fn toml_only(mut self) -> Self {
        self.toml_only = true;
        self
    }
}

#[derive(Clone, Copy)]
pub struct ResolvedOption<'a> {
    pub def: &'a ParamDef,
    pub unit: AliasUnit,
}

/// Builds the `aliases:` slice for a [`ParamDef`], in either global or
/// wrapper-scoped form:
///
/// * `aliases![]` — no aliases (the common case; a [`VisibleTo::All`]
///   canonical still resolves case-insensitively).
/// * `aliases!["A", "B"]` — global aliases visible to every wrapper via
///   [`ParamRegistry::resolve`]. **Do not use this form.** After the
///   per-wrapper migration no parameter has a global alias, and the
///   `every_alias_is_wrapper_scoped` test fails if one appears; the arm exists
///   only because the empty `aliases![]` above parses through it. Scope the
///   spelling to the wrapper(s) whose old driver accepted it instead — a
///   spelling every wrapper really shares belongs in that test's exception list
///   with a comment naming each driver.
/// * `aliases![Odbc; "A", "B"]` — each name scoped to one wrapper.
///
/// Scoped spellings resolve under [`ParamRegistry::resolve_for`] for the listed
/// wrappers only and are invisible to the wrapper-agnostic
/// [`ParamRegistry::resolve`]. An alias exists **only** where the old driver for
/// that wrapper actually accepted the spelling — UD is no more lenient than the
/// driver it replaces, so a convenience spelling nobody shipped is not added:
/// * SCREAMING/DSN spellings (`SERVER`, `PRIV_KEY_FILE`, …) are legacy ODBC
///   connection-string keys from snowflake-odbc's `Snowflake.h`. `CRL_MODE` /
///   `CRL_ENABLED` are UD-ODBC's current DSN keys for `crl_check_mode`; the 3.x
///   pair `CRL_CHECK` / `CRL_ADVISORY` is registered separately as ODBC-only
///   deprecated params the driver accepts and does not apply.
/// * camelCase spellings (`oauthClientId`, `allowUnderscoresInHost`, …) are JDBC
///   `SFSessionProperty` keys. JDBC also has lowercase-underscore properties that
///   differ from our canonical name (`private_key_base64`, `private_key_pwd`),
///   so those are `Jdbc`-scoped too — not ODBC keys despite the shape.
/// * `Python` scope covers two callers: the Python wrapper (whose `_ALIAS_MAP` is
///   generated from these aliases) and `config.toml`/`connections.toml` profiles,
///   which `config_manager` canonicalizes under `Wrapper::Python`. Every
///   `Python`-scoped spelling is a legacy `snowflake-connector-python` kwarg from
///   its `DEFAULT_CONFIGURATION`.
/// * `NodeJs` spellings are legacy snowflake-connector-nodejs connection options
///   (`lib/connection/connection_config.js`). Their parameters set
///   [`ParamDef::exclude_canonical_name_for`] for [`Wrapper::NodeJs`] so
///   Node.js does not accept the canonical name in their place.
///
/// A spelling that matches the canonical name case-insensitively (legacy ODBC's
/// `NO_PROXY`, legacy Python's `no_proxy`) needs no alias at all.
///
/// `aliases![Odbc; "KEY"]` == `&[Alias::scoped(Wrapper::Odbc, "KEY")]`.
///
/// Three cases are written with explicit [`Alias::scoped`] entries instead of
/// the macro: a spelling two or more wrappers share (one entry per wrapper),
/// wrappers that map *different* spellings to the same canonical (the ODBC
/// `PRIV_KEY_PWD` / JDBC `private_key_pwd` split), and the same spelling
/// mapping to different canonicals (the ODBC-only `LOGIN_TIMEOUT`).
#[macro_export]
macro_rules! aliases {
    // Global aliases (visible to every wrapper), including the empty list.
    ($($name:expr),* $(,)?) => {
        &[$($crate::Alias::global($name)),*]
    };
    // One wrapper, one or more names.
    ($wrapper:ident; $($name:expr),+ $(,)?) => {
        &[$($crate::Alias::scoped($crate::Wrapper::$wrapper, $name)),+]
    };
}

/// Builds a [`VisibleTo`] value for a [`ParamDef`].
///
/// * `visible_to!(All)` — every wrapper (the common case).
/// * `visible_to!(Odbc)` / `visible_to!(Odbc, Jdbc)` — listed wrappers only.
///
/// [`all_except!`] is the counterpart: every wrapper except the listed ones.
#[macro_export]
macro_rules! visible_to {
    (All) => {
        $crate::VisibleTo::All
    };
    ($($wrapper:ident),+ $(,)?) => {
        $crate::VisibleTo::Only(&[$($crate::Wrapper::$wrapper),+])
    };
}

/// `all_except!(NodeJs)` == `VisibleTo::AllExcept(&[Wrapper::NodeJs])`.
#[macro_export]
macro_rules! all_except {
    ($($wrapper:ident),+ $(,)?) => {
        $crate::VisibleTo::AllExcept(&[$($crate::Wrapper::$wrapper),+])
    };
}

/// Defines a single supported configuration parameter.
///
/// Construct with [`ParamDef::builder`]. Required setters have no default;
/// omitted optional setters keep empty aliases, `Required::Never`, and
/// `None` for the remaining fields.
pub struct ParamDef {
    /// The canonical key name used internally (e.g. [`param_names::HOST`]).
    pub canonical_name: ParamKey,

    /// Alternative names accepted from wrappers (case-insensitive lookup).
    /// Global aliases apply to every wrapper; scoped ones only when resolving
    /// via [`ParamRegistry::resolve_for`] for that wrapper.
    pub aliases: &'static [Alias],

    /// Primary expected value type.
    pub value_type: ValueType,

    /// Additional accepted value type when a wrapper legitimately sends a
    /// second representation for the same parameter.
    pub additional_value_type: Option<ValueType>,

    /// When this parameter is required.
    pub required: Required,

    /// Default value, if any.
    pub default: Option<DefaultValue>,

    /// Whether the value contains secrets (for log redaction).
    pub sensitive: bool,

    /// Whether the parameter participates in authentication (establishing the
    /// caller's identity). Wrappers use this to classify auth-time failures —
    /// e.g. the ODBC SQLSTATE mapper reports an invalid/missing value for an
    /// auth parameter as `28000` (invalid authorization specification) rather
    /// than the generic connection-string-attribute state. Covers the primary
    /// credential family (`user`, `password`, `authenticator`, key-pair,
    /// pre-acquired `token`), every OAuth parameter, and every WIF parameter.
    pub auth: bool,

    /// Human-readable description.
    pub description: &'static str,

    /// If set, the parameter is deprecated. [`Deprecation::ReplacedBy`] names
    /// the successor; [`Deprecation::Ignored`] carries guidance instead.
    pub deprecated: Option<Deprecation>,

    /// Which API layer(s) may write this parameter. A parameter may be valid at
    /// more than one level (e.g. `QUERY_TAG` is settable both at the
    /// session/connection level and per-statement).
    pub scopes: &'static [ParamScope],

    /// When false, connection-level setters must reject changes once connected.
    pub mutable_after_connect: bool,

    /// Wrappers that may resolve this parameter's canonical name. Restricted
    /// params are invisible to [`ParamRegistry::resolve`] and to
    /// [`ParamRegistry::resolve_for`] for wrappers not listed here.
    /// [`ParamRegistry::is_known`] still returns true for every canonical.
    pub visible_to: VisibleTo,

    /// Wrappers for which [`ParamRegistry::resolve_connection_option_for`] does
    /// not accept the canonical name (requiring a wrapper-scoped alias instead).
    pub exclude_canonical_name_for: &'static [Wrapper],

    /// Semantic type of the parameter's value, used for log sanitization.
    pub logical_type: LogicalType,

    /// When true, wrappers drop the key during option normalization. The
    /// parameter is registered so it is not an unknown session parameter, and
    /// its value is not applied.
    pub ignored: bool,

    pub send_as_session_parameter: Option<SendAsSessionParameter>,

    /// When true, a statement value is sent in the query-request `parameters`
    /// map under the uppercased canonical name. Requires statement scope;
    /// [`ParamDef::is_sent_as_query_parameter`] is false otherwise.
    pub send_as_query_parameter: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SendAsSessionParameter {
    Exact,
    Aliased { alias: &'static str },
    Clamped { min: u64, max: u64 },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ValueType {
    String,
    Int,
    Double,
    #[allow(dead_code)]
    Bytes,
    Bool,
    StringList,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Required {
    /// Always required (e.g. `account`).
    Always,
    /// Required only when the authenticator matches (e.g. `password` for
    /// `SNOWFLAKE_PASSWORD`).
    WhenAuthMethod(&'static str),
    /// Never required.
    Never,
}

/// Why a [`ParamDef`] is deprecated.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Deprecation {
    /// Superseded by the named parameter, which the driver still applies.
    ReplacedBy(&'static str),
    /// Accepted for compatibility and no longer applied. `guidance` is a
    /// sentence naming the supported way to get the behavior.
    Ignored { guidance: &'static str },
}

impl Deprecation {
    /// The diagnostic every wrapper reports for `parameter`.
    pub fn message_for(&self, parameter: &str) -> String {
        match self {
            Self::ReplacedBy(replacement) => {
                format!("Parameter '{parameter}' is deprecated, use '{replacement}' instead")
            }
            Self::Ignored { guidance } => {
                format!("Parameter '{parameter}' is deprecated and has no effect. {guidance}")
            }
        }
    }
}

impl ParamDef {
    pub const fn builder() -> ParamDefBuilder {
        ParamDefBuilder {
            canonical_name: None,
            value_type: None,
            description: None,
            scopes: None,
            mutable_after_connect: None,
            sensitive: None,
            auth: None,
            aliases: &[],
            additional_value_type: None,
            required: Required::Never,
            default: None,
            deprecated: None,
            visible_to: VisibleTo::All,
            exclude_canonical_name_for: &[],
            logical_type: LogicalType::Unspecified,
            ignored: false,
            send_as_session_parameter: None,
            send_as_query_parameter: false,
        }
    }

    /// Alias names visible to `wrapper`: globals plus that wrapper's scoped ones.
    pub fn alias_names_for(&self, wrapper: Wrapper) -> impl Iterator<Item = &'static str> + '_ {
        self.aliases
            .iter()
            .filter(move |a| !a.toml_only && (a.wrapper.is_none() || a.wrapper == Some(wrapper)))
            .map(|a| a.name)
    }

    /// True when the parameter can only be set per-statement (no connection or
    /// session scope).
    #[inline]
    pub fn is_statement_only(&self) -> bool {
        !self.scopes.contains(&ParamScope::Connection)
            && !self.scopes.contains(&ParamScope::Session)
    }

    /// True when the parameter may be overridden per-statement.
    #[inline]
    pub fn is_statement_scoped(&self) -> bool {
        self.scopes.contains(&ParamScope::Statement)
    }

    /// True when the parameter may be set at the session level (at connect or via
    /// a post-connect session override).
    #[inline]
    pub fn is_session_scoped(&self) -> bool {
        self.scopes.contains(&ParamScope::Session)
    }

    #[inline]
    pub fn is_sent_as_session_parameter(&self) -> bool {
        self.send_as_session_parameter.is_some() && !self.is_statement_only()
    }

    #[inline]
    pub fn is_sent_as_query_parameter(&self) -> bool {
        self.is_statement_scoped() && self.send_as_query_parameter
    }

    /// True when `wrapper` may resolve this parameter's canonical name.
    #[inline]
    pub fn is_visible_to(&self, wrapper: Wrapper) -> bool {
        match self.visible_to {
            VisibleTo::All => true,
            VisibleTo::Only(wrappers) => wrappers.contains(&wrapper),
            VisibleTo::AllExcept(wrappers) => !wrappers.contains(&wrapper),
        }
    }

    #[inline]
    pub fn excludes_canonical_name_for(&self, wrapper: Wrapper) -> bool {
        self.exclude_canonical_name_for.contains(&wrapper)
    }
}

/// Accumulates a [`ParamDef`]. Required setters have no default.
/// [`build`](Self::build) panics during const evaluation when one is missing.
pub struct ParamDefBuilder {
    canonical_name: Option<ParamKey>,
    value_type: Option<ValueType>,
    description: Option<&'static str>,
    scopes: Option<&'static [ParamScope]>,
    mutable_after_connect: Option<bool>,
    sensitive: Option<bool>,
    auth: Option<bool>,
    aliases: &'static [Alias],
    additional_value_type: Option<ValueType>,
    required: Required,
    default: Option<DefaultValue>,
    deprecated: Option<Deprecation>,
    visible_to: VisibleTo,
    exclude_canonical_name_for: &'static [Wrapper],
    logical_type: LogicalType,
    ignored: bool,
    send_as_session_parameter: Option<SendAsSessionParameter>,
    send_as_query_parameter: bool,
}

impl ParamDefBuilder {
    pub const fn canonical_name(mut self, value: ParamKey) -> Self {
        self.canonical_name = Some(value);
        self
    }

    pub const fn value_type(mut self, value: ValueType) -> Self {
        self.value_type = Some(value);
        self
    }

    pub const fn description(mut self, value: &'static str) -> Self {
        self.description = Some(value);
        self
    }

    pub const fn scopes(mut self, value: &'static [ParamScope]) -> Self {
        self.scopes = Some(value);
        self
    }

    pub const fn mutable_after_connect(mut self, value: bool) -> Self {
        self.mutable_after_connect = Some(value);
        self
    }

    pub const fn aliases(mut self, value: &'static [Alias]) -> Self {
        self.aliases = value;
        self
    }

    pub const fn additional_value_type(mut self, value: ValueType) -> Self {
        self.additional_value_type = Some(value);
        self
    }

    pub const fn required(mut self, value: Required) -> Self {
        self.required = value;
        self
    }

    pub const fn default(mut self, value: DefaultValue) -> Self {
        self.default = Some(value);
        self
    }

    pub const fn sensitive(mut self, value: bool) -> Self {
        self.sensitive = Some(value);
        self
    }

    pub const fn auth(mut self, value: bool) -> Self {
        self.auth = Some(value);
        self
    }

    pub const fn deprecated(mut self, value: Deprecation) -> Self {
        self.deprecated = Some(value);
        self
    }

    pub const fn deprecated_by(mut self, value: ParamKey) -> Self {
        self.deprecated = Some(Deprecation::ReplacedBy(value.as_str()));
        self
    }

    pub const fn visible_to(mut self, value: VisibleTo) -> Self {
        self.visible_to = value;
        self
    }

    pub const fn exclude_canonical_name_for(mut self, value: &'static [Wrapper]) -> Self {
        self.exclude_canonical_name_for = value;
        self
    }

    pub const fn logical_type(mut self, value: LogicalType) -> Self {
        self.logical_type = value;
        self
    }

    pub const fn ignored(mut self, value: bool) -> Self {
        self.ignored = value;
        self
    }

    pub const fn send_as_session_parameter(mut self, value: SendAsSessionParameter) -> Self {
        self.send_as_session_parameter = Some(value);
        self
    }

    pub const fn send_as_query_parameter(mut self, value: bool) -> Self {
        self.send_as_query_parameter = value;
        self
    }

    pub const fn build(self) -> ParamDef {
        ParamDef {
            canonical_name: match self.canonical_name {
                Some(value) => value,
                None => panic!("ParamDef::builder() requires canonical_name"),
            },
            value_type: match self.value_type {
                Some(value) => value,
                None => panic!("ParamDef::builder() requires value_type"),
            },
            description: match self.description {
                Some(value) => value,
                None => panic!("ParamDef::builder() requires description"),
            },
            scopes: match self.scopes {
                Some(value) => value,
                None => panic!("ParamDef::builder() requires scopes"),
            },
            mutable_after_connect: match self.mutable_after_connect {
                Some(value) => value,
                None => panic!("ParamDef::builder() requires mutable_after_connect"),
            },
            sensitive: match self.sensitive {
                Some(value) => value,
                None => panic!("ParamDef::builder() requires sensitive"),
            },
            auth: match self.auth {
                Some(value) => value,
                None => panic!("ParamDef::builder() requires auth"),
            },
            aliases: self.aliases,
            additional_value_type: self.additional_value_type,
            required: self.required,
            default: self.default,
            deprecated: self.deprecated,
            visible_to: self.visible_to,
            exclude_canonical_name_for: self.exclude_canonical_name_for,
            logical_type: self.logical_type,
            ignored: self.ignored,
            send_as_session_parameter: self.send_as_session_parameter,
            send_as_query_parameter: self.send_as_query_parameter,
        }
    }
}

static PARAM_DEFS: &[ParamDef] = &[
    // ── Server ──────────────────────────────────────────────────────────
    ParamDef::builder()
        .canonical_name(param_names::ACCOUNT)
        .value_type(ValueType::String)
        .required(Required::Always)
        .sensitive(false)
        .auth(false)
        .description("Snowflake account identifier")
        .scopes(&[ParamScope::Connection])
        .mutable_after_connect(false)
        .build(),
    ParamDef::builder()
        .canonical_name(param_names::HOST)
        // `HOST` is redundant with the canonical name (case-insensitive match).
        // `SERVER` is the ODBC DSN spelling (`Snowflake.h` `SF_HOST_KEY`) and is
        // ODBC-only: the legacy Python connector has no `server` kwarg, and JDBC
        // carries the host in the JDBC URL.
        .aliases(&[Alias::scoped(Wrapper::Odbc, "SERVER")])
        .value_type(ValueType::String)
        .sensitive(false)
        .auth(false)
        .description("Snowflake server hostname")
        .scopes(&[ParamScope::Connection])
        .mutable_after_connect(false)
        .build(),
    ParamDef::builder()
        .canonical_name(param_names::PORT)
        .value_type(ValueType::Int)
        .sensitive(false)
        .auth(false)
        .description("Server port number")
        .scopes(&[ParamScope::Connection])
        .mutable_after_connect(false)
        .build(),
    ParamDef::builder()
        .canonical_name(param_names::PROTOCOL)
        .aliases(&[Alias::scoped(Wrapper::DotNet, "SCHEME")])
        .value_type(ValueType::String)
        .sensitive(false)
        .auth(false)
        .description("Connection protocol (http or https)")
        .scopes(&[ParamScope::Connection])
        .mutable_after_connect(false)
        .build(),
    ParamDef::builder()
        .canonical_name(param_names::SSL)
        .visible_to(all_except!(NodeJs))
        .value_type(ValueType::Bool)
        .sensitive(false)
        .auth(false)
        .description("Enable or disable SSL/TLS (sets protocol to https or http)")
        .deprecated_by(param_names::PROTOCOL)
        .scopes(&[ParamScope::Connection])
        .mutable_after_connect(false)
        .build(),
    ParamDef::builder()
        .canonical_name(param_names::SERVER_URL)
        .aliases(&[Alias::scoped(Wrapper::NodeJs, "accessUrl")])
        .exclude_canonical_name_for(&[Wrapper::NodeJs])
        .value_type(ValueType::String)
        .sensitive(false)
        .auth(false)
        .description("Full server URL (alternative to host/port/protocol)")
        .scopes(&[ParamScope::Connection])
        .mutable_after_connect(false)
        .logical_type(LogicalType::Url)
        .build(),
    ParamDef::builder()
        .canonical_name(param_names::URL)
        // JDBC stores the JDBC connection string so DatabaseMetaData.getURL()
        // can read it back from core. Not a Snowflake login/session parameter.
        .value_type(ValueType::String)
        .sensitive(true)
        .auth(false)
        .description(
            "JDBC-only. JDBC connection URL injected by the wrapper; not sent as a session parameter",
        )
        .scopes(&[ParamScope::Connection])
        .mutable_after_connect(false)
        .visible_to(visible_to!(Jdbc))
        .build(),
    ParamDef::builder()
        .canonical_name(param_names::PRESERVE_UNDERSCORES_IN_HOSTNAME)
        .visible_to(all_except!(NodeJs))
        // JDBC `allowUnderscoresInHost` property and the legacy dotnet
        // `ALLOWUNDERSCORESINHOST` key (case-insensitive).
        .aliases(&[
            Alias::scoped(Wrapper::Jdbc, "allowUnderscoresInHost"),
            Alias::scoped(Wrapper::DotNet, "ALLOWUNDERSCORESINHOST"),
        ])
        .value_type(ValueType::Bool)
        .default(DefaultValue::Bool(false))
        .sensitive(false)
        .auth(false)
        .description("Preserve underscores in the hostname derived from the account name")
        .scopes(&[ParamScope::Connection])
        .mutable_after_connect(false)
        .build(),
    // ── Auth ────────────────────────────────────────────────────────────
    ParamDef::builder()
        .canonical_name(param_names::USER)
        // ODBC DSN `UID` (`Snowflake.h`). ODBC-only: the legacy Python connector
        // has no `uid` kwarg.
        .aliases(&[
            Alias::scoped(Wrapper::Odbc, "UID"),
            Alias::scoped(Wrapper::NodeJs, "username"),
            Alias::scoped(Wrapper::NodeJs, "user").toml_only(),
        ])
        .exclude_canonical_name_for(&[Wrapper::NodeJs])
        .value_type(ValueType::String)
        .required(Required::Always)
        .sensitive(false)
        .auth(true)
        .description("Login username")
        .scopes(&[ParamScope::Connection])
        .mutable_after_connect(false)
        .build(),
    ParamDef::builder()
        .canonical_name(param_names::PASSWORD)
        // ODBC DSN `PWD` (`Snowflake.h`). ODBC-only: the legacy Python connector
        // has no `pwd` kwarg.
        .aliases(&[Alias::scoped(Wrapper::Odbc, "PWD")])
        .value_type(ValueType::String)
        .required(Required::WhenAuthMethod("SNOWFLAKE_PASSWORD"))
        .sensitive(true)
        .auth(true)
        .description("Login password")
        .scopes(&[ParamScope::Connection])
        .mutable_after_connect(false)
        .build(),
    ParamDef::builder()
        .canonical_name(param_names::AUTHENTICATOR)
        .value_type(ValueType::String)
        .sensitive(false)
        .auth(true)
        .description("Authenticator type for the connection")
        .scopes(&[ParamScope::Connection])
        .mutable_after_connect(false)
        .logical_type(LogicalType::Url)
        .build(),
    ParamDef::builder()
        .canonical_name(param_names::PRIVATE_KEY)
        // `PRIV_KEY_BASE64` is the legacy ODBC DSN key (`Snowflake.h`
        // `SF_PRIV_KEY_BASE64_KEY`); `private_key_base64` is the JDBC property
        // (`SFSessionProperty.PRIVATE_KEY_BASE64`) — legacy ODBC never accepted
        // the fully-underscored spelling.
        .aliases(&[
            Alias::scoped(Wrapper::Odbc, "PRIV_KEY_BASE64"),
            Alias::scoped(Wrapper::Jdbc, "PRIVATE_KEY_BASE64"),
            Alias::scoped(Wrapper::NodeJs, "privateKey"),
        ])
        .exclude_canonical_name_for(&[Wrapper::NodeJs])
        .value_type(ValueType::String)
        .additional_value_type(ValueType::Bytes)
        .required(Required::WhenAuthMethod("SNOWFLAKE_JWT"))
        .sensitive(true)
        .auth(true)
        .description(
            "Private key for key-pair authentication (PEM or base64 text, DER bytes, or an RSAPrivateKey or EllipticCurvePrivateKey)",
        )
        .scopes(&[ParamScope::Connection])
        .mutable_after_connect(false)
        .build(),
    ParamDef::builder()
        .canonical_name(param_names::PRIVATE_KEY_FILE)
        // ODBC DSN `PRIV_KEY_FILE`.
        .aliases(&[
            Alias::scoped(Wrapper::Odbc, "PRIV_KEY_FILE"),
            Alias::scoped(Wrapper::NodeJs, "privateKeyPath"),
            Alias::scoped(Wrapper::NodeJs, "private_key_file").toml_only(),
        ])
        .exclude_canonical_name_for(&[Wrapper::NodeJs])
        .value_type(ValueType::String)
        .sensitive(false)
        .auth(true)
        .description("Path to private key file for key-pair authentication")
        .scopes(&[ParamScope::Connection])
        .mutable_after_connect(false)
        .build(),
    ParamDef::builder()
        .canonical_name(param_names::PRIVATE_KEY_PASSWORD)
        // `PRIV_KEY_FILE_PWD` / `PRIV_KEY_PWD` are the legacy ODBC DSN
        // passphrase keys (`Snowflake.h`). `private_key_pwd` and
        // `private_key_file_pwd` are JDBC properties (`SFSessionProperty`);
        // `private_key_pwd` is also the legacy .NET `SFSessionProperty` key.
        // `private_key_file_pwd` is also a legacy snowflake-connector-python
        // kwarg, and needs `Python` scope for the TOML loader, which
        // canonicalizes through the registry under the Python flavor rather
        // than through the Python wrapper's generated `_ALIAS_MAP`.
        .aliases(&[
            Alias::scoped(Wrapper::Odbc, "PRIV_KEY_FILE_PWD"),
            Alias::scoped(Wrapper::Odbc, "PRIV_KEY_PWD"),
            Alias::scoped(Wrapper::Jdbc, "PRIVATE_KEY_PWD"),
            Alias::scoped(Wrapper::DotNet, "PRIVATE_KEY_PWD"),
            Alias::scoped(Wrapper::Jdbc, "PRIVATE_KEY_FILE_PWD"),
            Alias::scoped(Wrapper::Python, "PRIVATE_KEY_FILE_PWD"),
            Alias::scoped(Wrapper::NodeJs, "privateKeyPass"),
        ])
        .exclude_canonical_name_for(&[Wrapper::NodeJs])
        .value_type(ValueType::String)
        .sensitive(true)
        .auth(true)
        .description("Passphrase for encrypted private key")
        .scopes(&[ParamScope::Connection])
        .mutable_after_connect(false)
        .build(),
    ParamDef::builder()
        .canonical_name(param_names::TOKEN)
        .value_type(ValueType::String)
        .required(Required::WhenAuthMethod("PROGRAMMATIC_ACCESS_TOKEN"))
        .sensitive(true)
        .auth(true)
        .description("Pre-acquired bearer token (PAT, legacy OAUTH, or OIDC WIF). Alternative to token_file_path")
        .scopes(&[ParamScope::Connection])
        .mutable_after_connect(false)
        .build(),
    ParamDef::builder()
        .canonical_name(param_names::TOKEN_FILE_PATH)
        // `tokenFilePath` is legacy snowflake-connector-nodejs' option spelling
        // (`lib/connection/connection_config.js`). Legacy .NET and JDBC read the
        // snake_case `token_file_path`, which matches the canonical name
        // case-insensitively and so needs no alias. This alias is inert for any
        // wrapper that takes the `Default` presets — see
        // `WrapperPresets::default`.
        .aliases(&[Alias::scoped(Wrapper::NodeJs, "tokenFilePath")])
        .exclude_canonical_name_for(&[Wrapper::NodeJs])
        .value_type(ValueType::String)
        // The path is not itself a credential, but supplying it is how the
        // caller presents one — a bad path is an auth failure, not a bad
        // connection-string attribute.
        .sensitive(false)
        .auth(true)
        .description("Path to a file containing a pre-acquired bearer token (PAT, legacy OAUTH, or OIDC WIF). If both token and token_file_path are set, the file contents are used")
        .scopes(&[ParamScope::Connection])
        .mutable_after_connect(false)
        .build(),
    ParamDef::builder()
        .canonical_name(param_names::EXTERNAL_SESSION_ID)
        .visible_to(all_except!(NodeJs))
        .value_type(ValueType::String)
        .required(Required::WhenAuthMethod("PAT_WITH_EXTERNAL_SESSION"))
        .sensitive(true)
        .auth(true)
        .description("External session identifier used with authenticator=PAT_WITH_EXTERNAL_SESSION. Sent as X-Snowflake-External-Session-ID on every request; the server keys the session by (PAT, external_session_id)")
        .scopes(&[ParamScope::Connection])
        .mutable_after_connect(false)
        .build(),
    ParamDef::builder()
        .canonical_name(param_names::SESSION_TOKEN)
        .visible_to(all_except!(NodeJs))
        .value_type(ValueType::String)
        .sensitive(true)
        .auth(false)
        .description("Pre-acquired session token for session token authentication")
        .scopes(&[ParamScope::Connection])
        .mutable_after_connect(false)
        .build(),
    ParamDef::builder()
        .canonical_name(param_names::MASTER_TOKEN)
        .visible_to(all_except!(NodeJs))
        .value_type(ValueType::String)
        .sensitive(true)
        .auth(false)
        .description("Pre-acquired master token for session token authentication")
        .scopes(&[ParamScope::Connection])
        .mutable_after_connect(false)
        .build(),
    ParamDef::builder()
        .canonical_name(param_names::MASTER_VALIDITY_IN_SECONDS)
        .visible_to(all_except!(NodeJs))
        .value_type(ValueType::Int)
        .sensitive(false)
        .auth(false)
        .description("Remaining validity in seconds for the master token (session token auth)")
        .scopes(&[ParamScope::Connection])
        .mutable_after_connect(false)
        .build(),
    ParamDef::builder()
        .canonical_name(param_names::PASSCODE)
        .value_type(ValueType::String)
        .sensitive(true)
        .auth(false)
        .description("MFA passcode for USERNAME_PASSWORD_MFA authentication")
        .scopes(&[ParamScope::Connection])
        .mutable_after_connect(false)
        .build(),
    ParamDef::builder()
        .canonical_name(param_names::PASSCODE_IN_PASSWORD)
        // `PASSCODE_IN_PASSWORD` is the legacy snowflake-connector-python kwarg
        // spelling. It needs `Python` scope for the TOML loader: the canonical
        // camelCase name does *not* match `passcode_in_password`
        // case-insensitively (the underscores differ), so a
        // `config.toml`/`connections.toml` profile would otherwise fail to
        // canonicalize. Legacy ODBC's DSN key is `PASSCODEINPASSWORD` (no
        // separators) and is rewritten wrapper-side in
        // `odbc/src/api/connection.rs`, so no ODBC alias belongs here.
        .aliases(&[
            Alias::scoped(Wrapper::Python, "PASSCODE_IN_PASSWORD")
        ])
        .value_type(ValueType::Bool)
        .default(DefaultValue::Bool(false))
        .sensitive(false)
        .auth(false)
        .description("Whether the MFA passcode is appended to the password")
        .scopes(&[ParamScope::Connection])
        .mutable_after_connect(false)
        .build(),
    ParamDef::builder()
        .canonical_name(param_names::CLIENT_STORE_TEMPORARY_CREDENTIAL)
        // JDBC-only camelCase property.
        .aliases(&[
            Alias::scoped(Wrapper::Jdbc, "clientStoreTemporaryCredential"),
            Alias::scoped(Wrapper::NodeJs, "clientStoreTemporaryCredential"),
        ])
        .exclude_canonical_name_for(&[Wrapper::NodeJs])
        .value_type(ValueType::Bool)
        .default(DefaultValue::Bool(true))
        .sensitive(false)
        .auth(false)
        .description(
            "When true, persist ID, OAuth, and MFA tokens in the OS credential store. \
             Defaults to true. An explicit value always wins",
        )
        .scopes(&[ParamScope::Connection])
        .mutable_after_connect(false)
        .build(),
    ParamDef::builder()
        .canonical_name(param_names::ENABLE_PUT_GET)
        // JDBC `SFSessionProperty.ENABLE_PUT_GET`. `ParameterKeyNormalizer` does
        // not carry this key, so the spelling reaches core verbatim and this
        // alias is what resolves it.
        .aliases(aliases![Jdbc; "enablePutGet"])
        .value_type(ValueType::Bool)
        .default(DefaultValue::Bool(true))
        .sensitive(false)
        .auth(false)
        .description("JDBC-only. When false, client-side PUT/GET file transfers are disabled")
        .scopes(&[ParamScope::Connection])
        .mutable_after_connect(false)
        .visible_to(visible_to!(Jdbc))
        .build(),
    ParamDef::builder()
        .canonical_name(param_names::DISABLE_PARALLEL_USER_PROMPT)
        .visible_to(all_except!(NodeJs))
        .value_type(ValueType::Bool)
        .default(DefaultValue::Bool(true))
        .sensitive(false)
        .auth(false)
        .description("When true (default), enables process-global serialization of interactive auth \
                      prompts (external browser, MFA, OAuth) so that only one prompt is shown per \
                      <user, host> when clientStoreTemporaryCredential is enabled. Set to false to \
                      allow each concurrent connection to show its own prompt.")
        .scopes(&[ParamScope::Connection])
        .mutable_after_connect(false)
        .build(),
    ParamDef::builder()
        .canonical_name(param_names::DISABLE_QUERY_CONTEXT_CACHE)
        // Legacy ODBC (libsnowflakeclient `connection.c`) and legacy .NET
        // (`SFSessionProperty`) spell this `DISABLEQUERYCONTEXTCACHE`; legacy JDBC
        // (`SFSessionProperty`) and snowflake-connector-nodejs
        // (`connection_config.js`) spell it `disableQueryContextCache`. The two
        // differ only by case and resolve identically. Legacy Python's
        // `disable_query_context_cache` matches the canonical name, so `Python`
        // is absent here.
        .aliases(&[
            Alias::scoped(Wrapper::Odbc, "DISABLEQUERYCONTEXTCACHE"),
            Alias::scoped(Wrapper::DotNet, "DISABLEQUERYCONTEXTCACHE"),
            Alias::scoped(Wrapper::Jdbc, "disableQueryContextCache"),
            Alias::scoped(Wrapper::NodeJs, "disableQueryContextCache"),
        ])
        .exclude_canonical_name_for(&[Wrapper::NodeJs])
        .value_type(ValueType::Bool)
        .default(DefaultValue::Bool(false))
        .sensitive(false)
        .auth(false)
        .description("When true, disables the client-side query context cache. \
                      No context is sent in requests and server-returned context is ignored.")
        .scopes(&[ParamScope::Connection])
        .mutable_after_connect(false)
        .build(),
    ParamDef::builder()
        .canonical_name(param_names::SERIALIZE_SESSION_OPERATIONS)
        .visible_to(all_except!(NodeJs))
        .value_type(ValueType::Bool)
        .sensitive(false)
        .auth(false)
        .description(
            "When true, core holds a per-connection gate across every backend session \
             operation so only one is in flight at a time. When unset, defaults to the \
             wrapper's preset, client-only. Set at connect, cannot be changed after.",
        )
        .scopes(&[ParamScope::Connection])
        .mutable_after_connect(false)
        .build(),
    ParamDef::builder()
        .canonical_name(param_names::INCLUDE_RETRY_REASON)
        .aliases(&[
            Alias::scoped(Wrapper::Odbc, "includeRetryReason"),
            Alias::scoped(Wrapper::DotNet, "INCLUDERETRYREASON"),
            Alias::scoped(Wrapper::NodeJs, "includeRetryReason"),
            Alias::scoped(Wrapper::Python, "enable_retry_reason_in_query_response"),
        ])
        .exclude_canonical_name_for(&[Wrapper::NodeJs])
        .value_type(ValueType::Bool)
        .default(DefaultValue::Bool(true))
        .sensitive(false)
        .auth(false)
        .description("When true, appends retryReason (the HTTP status code that triggered \
                      the retry, or 0 for transport errors with no HTTP response) \
                      alongside retryCount on retried query requests.")
        .scopes(&[ParamScope::Connection])
        .mutable_after_connect(false)
        .build(),
    ParamDef::builder()
        .canonical_name(param_names::JWT_TIMEOUT)
        .aliases(&[Alias::scoped(Wrapper::NodeJs, "jwtTimeout")])
        .exclude_canonical_name_for(&[Wrapper::NodeJs])
        .value_type(ValueType::Int)
        .default(DefaultValue::Int(DEFAULT_JWT_TIMEOUT_SECS))
        .sensitive(false)
        .auth(false)
        .description(
            "Lifetime in seconds for each key-pair authentication JWT (0 uses the default; must not be negative)",
        )
        .scopes(&[ParamScope::Connection])
        .mutable_after_connect(false)
        .build(),
    ParamDef::builder()
        .canonical_name(param_names::ENABLE_DPOP_BOUND_SESSION)
        .value_type(ValueType::Bool)
        .default(DefaultValue::Bool(false))
        .sensitive(false)
        .auth(true)
        .description(
            "Bind the session to a DPoP key (RFC 9449), so every request carries a proof from that key: the key an OAuth identity provider bound the token to, or else one generated at login (SNOWFLAKE_JWT, WORKLOAD_IDENTITY and OAuth only). The login fails if Snowflake doesn't bind the session",
        )
        .visible_to(all_except!(NodeJs))
        .scopes(&[ParamScope::Connection])
        .mutable_after_connect(false)
        .build(),
    ParamDef::builder()
        .canonical_name(param_names::AUTHENTICATION_TIMEOUT)
        // ODBC's LOGIN_TIMEOUT historically means authentication_timeout (it is an
        // auth-retry budget, not a socket timeout); for the other wrappers
        // `LOGIN_TIMEOUT` keeps matching the canonical `login_timeout` parameter
        // below, case-insensitively.
        .aliases(&[
            Alias::scoped(Wrapper::Odbc, "LOGIN_TIMEOUT"),
            Alias::scoped_millis(Wrapper::NodeJs, "browserActionTimeout"),
        ])
        .exclude_canonical_name_for(&[Wrapper::NodeJs])
        .value_type(ValueType::Int)
        .default(DefaultValue::Int(120))
        .sensitive(false)
        .auth(false)
        .description("Timeout in seconds for native Okta SSO authentication")
        .scopes(&[ParamScope::Connection])
        .mutable_after_connect(false)
        .build(),
    ParamDef::builder()
        .canonical_name(param_names::BROWSER_REDIRECT_PORT)
        .aliases(&[Alias::scoped(Wrapper::NodeJs, "browserRedirectPort")])
        .exclude_canonical_name_for(&[Wrapper::NodeJs])
        .value_type(ValueType::Int)
        .sensitive(false)
        .auth(true)
        .description(
            "Local callback port for EXTERNALBROWSER login. 0 or omitted binds an ephemeral port on 127.0.0.1",
        )
        .scopes(&[ParamScope::Connection])
        .mutable_after_connect(false)
        .visible_to(visible_to!(NodeJs, Python))
        .build(),
    ParamDef::builder()
        .canonical_name(param_names::OKTA_USERNAME)
        .visible_to(all_except!(NodeJs))
        .value_type(ValueType::String)
        .sensitive(false)
        .auth(false)
        .description("Okta username (defaults to the Snowflake user if omitted)")
        .scopes(&[ParamScope::Connection])
        .mutable_after_connect(false)
        .build(),
    ParamDef::builder()
        .canonical_name(param_names::DISABLE_SAML_URL_CHECK)
        .aliases(&[Alias::scoped(Wrapper::NodeJs, "disableSamlURLCheck")])
        .exclude_canonical_name_for(&[Wrapper::NodeJs])
        .value_type(ValueType::Bool)
        .default(DefaultValue::Bool(false))
        .sensitive(false)
        .auth(false)
        .description("Skip the Okta SAML URL host-match safety check")
        .scopes(&[ParamScope::Connection])
        .mutable_after_connect(false)
        .build(),
    // ── OAuth ───────────────────────────────────────────────────────────
    // Cross-driver canonical naming follows JDBC `SFSessionProperty.OAUTH_*`.
    // All OAuth params are connect-time and immutable for the life of the
    // connection.
    //
    // The camelCase `oauth*` aliases below — and `allowUnderscoresInHost` — are
    // also rewritten to these canonical names Java-side, by the JDBC bridge's
    // `ParameterKeyNormalizer.LEGACY_KEY_ALIASES`, which
    // `SnowflakeConnectionImpl.setOptions` applies to every key. sf_core
    // therefore sees the camelCase spelling only from a direct `resolve_for`
    // caller, never from a real JDBC connection; the aliases stay so the
    // registry remains an accurate record of what JDBC accepts until that
    // mapping moves wrapper-side wholesale. The other `Jdbc`-scoped aliases
    // (`clientStoreTemporaryCredential`, `enablePutGet`,
    // `oauthEnableSingleUseRefreshTokens`, `PRIVATE_KEY_*`) have no Java-side
    // entry and resolve here only.
    //
    // The separator-less `OAUTH*` aliases are legacy .NET `SFSessionProperty`
    // keys (`OAUTHCLIENTID`, ...). They differ from the JDBC camelCase keys only
    // by case, but each wrapper resolves its own scoped spelling.
    ParamDef::builder()
        .canonical_name(param_names::OAUTH_CLIENT_ID)
        // `OAUTH_CLIENT_ID` is the canonical spelling (case-insensitive match);
        // the camelCase form is the JDBC `SFSessionProperty` key.
        .aliases(&[
            Alias::scoped(Wrapper::Jdbc, "oauthClientId"),
            Alias::scoped(Wrapper::DotNet, "OAUTHCLIENTID"),
            Alias::scoped(Wrapper::NodeJs, "oauthClientId"),
        ])
        .exclude_canonical_name_for(&[Wrapper::NodeJs])
        .value_type(ValueType::String)
        .sensitive(false)
        .auth(true)
        .description("OAuth client identifier (LOCAL_APPLICATION when Snowflake is the IdP)")
        .scopes(&[ParamScope::Connection])
        .mutable_after_connect(false)
        .build(),
    ParamDef::builder()
        .canonical_name(param_names::OAUTH_CLIENT_SECRET)
        .aliases(&[
            Alias::scoped(Wrapper::Jdbc, "oauthClientSecret"),
            Alias::scoped(Wrapper::DotNet, "OAUTHCLIENTSECRET"),
            Alias::scoped(Wrapper::NodeJs, "oauthClientSecret"),
        ])
        .exclude_canonical_name_for(&[Wrapper::NodeJs])
        .value_type(ValueType::String)
        .sensitive(true)
        .auth(true)
        .description("OAuth client secret (redacted from logs)")
        .scopes(&[ParamScope::Connection])
        .mutable_after_connect(false)
        .build(),
    ParamDef::builder()
        .canonical_name(param_names::OAUTH_AUTHORIZATION_URL)
        .aliases(&[
            Alias::scoped(Wrapper::Jdbc, "oauthAuthorizationUrl"),
            Alias::scoped(Wrapper::DotNet, "OAUTHAUTHORIZATIONURL"),
            Alias::scoped(Wrapper::NodeJs, "oauthAuthorizationUrl"),
        ])
        .exclude_canonical_name_for(&[Wrapper::NodeJs])
        .value_type(ValueType::String)
        .sensitive(false)
        .auth(true)
        .description("IdP authorization endpoint (defaults to https://{host}/oauth/authorize)")
        .scopes(&[ParamScope::Connection])
        .mutable_after_connect(false)
        .logical_type(LogicalType::Url)
        .build(),
    ParamDef::builder()
        .canonical_name(param_names::OAUTH_TOKEN_REQUEST_URL)
        // `OAUTH_TOKEN_REQUEST_URL` matches the canonical name case-insensitively,
        // which is also the legacy Python kwarg and the legacy ODBC DSN key
        // (`Snowflake.h` `SF_OAUTH_TOKEN_REQUEST_URL_KEY`). The camelCase JDBC
        // property and the separator-less .NET key need aliases; the shorter
        // `OAUTH_TOKEN_URL` was UD-only leniency (no such kwarg in the legacy
        // connector) and is gone.
        .aliases(&[
            Alias::scoped(Wrapper::Jdbc, "oauthTokenRequestUrl"),
            Alias::scoped(Wrapper::DotNet, "OAUTHTOKENREQUESTURL"),
            Alias::scoped(Wrapper::NodeJs, "oauthTokenRequestUrl"),
        ])
        .exclude_canonical_name_for(&[Wrapper::NodeJs])
        .value_type(ValueType::String)
        .required(Required::WhenAuthMethod("OAUTH_CLIENT_CREDENTIALS"))
        .sensitive(false)
        .auth(true)
        .description("IdP token endpoint (CC only; defaults to https://{host}/oauth/token-request for AC)")
        .scopes(&[ParamScope::Connection])
        .mutable_after_connect(false)
        .logical_type(LogicalType::Url)
        .build(),
    ParamDef::builder()
        .canonical_name(param_names::OAUTH_REDIRECT_URI)
        .aliases(&[
            Alias::scoped(Wrapper::Jdbc, "oauthRedirectUri"),
            Alias::scoped(Wrapper::DotNet, "OAUTHREDIRECTURI"),
            Alias::scoped(Wrapper::NodeJs, "oauthRedirectUri"),
        ])
        .exclude_canonical_name_for(&[Wrapper::NodeJs])
        .value_type(ValueType::String)
        .sensitive(false)
        .auth(true)
        .description("Loopback redirect URI advertised to the IdP (defaults to http://127.0.0.1:<random>)")
        .scopes(&[ParamScope::Connection])
        .mutable_after_connect(false)
        .logical_type(LogicalType::Url)
        .build(),
    ParamDef::builder()
        .canonical_name(param_names::OAUTH_SCOPE)
        .aliases(&[
            Alias::scoped(Wrapper::Jdbc, "oauthScope"),
            Alias::scoped(Wrapper::DotNet, "OAUTHSCOPE"),
            Alias::scoped(Wrapper::NodeJs, "oauthScope"),
        ])
        .exclude_canonical_name_for(&[Wrapper::NodeJs])
        .value_type(ValueType::String)
        .sensitive(false)
        .auth(true)
        .description("OAuth scope (space-separated; defaults to session:role:<role>)")
        .scopes(&[ParamScope::Connection])
        .mutable_after_connect(false)
        .build(),
    ParamDef::builder()
        .canonical_name(param_names::OAUTH_ENABLE_SINGLE_USE_REFRESH_TOKENS)
        .aliases(&[
            Alias::scoped(Wrapper::Jdbc, "oauthEnableSingleUseRefreshTokens"),
            Alias::scoped(Wrapper::DotNet, "OAUTHENABLESINGLEUSEREFRESHTOKENS"),
            Alias::scoped(Wrapper::NodeJs, "oauthEnableSingleUseRefreshTokens"),
        ])
        .exclude_canonical_name_for(&[Wrapper::NodeJs])
        .value_type(ValueType::Bool)
        .default(DefaultValue::Bool(false))
        .sensitive(false)
        .auth(true)
        .description("Request single-use refresh-token rotation (Snowflake-IdP only)")
        .scopes(&[ParamScope::Connection])
        .mutable_after_connect(false)
        .build(),
    ParamDef::builder()
        .canonical_name(param_names::OAUTH_DISABLE_PKCE)
        .visible_to(all_except!(NodeJs))
        .value_type(ValueType::Bool)
        .default(DefaultValue::Bool(false))
        .sensitive(false)
        .auth(true)
        .description("Disable PKCE S256 challenge for OAUTH_AUTHORIZATION_CODE (Python-compatible escape hatch)")
        .scopes(&[ParamScope::Connection])
        .mutable_after_connect(false)
        .build(),
    ParamDef::builder()
        .canonical_name(param_names::OAUTH_ENABLE_DPOP)
        .visible_to(all_except!(NodeJs))
        .value_type(ValueType::Bool)
        .default(DefaultValue::Bool(false))
        .sensitive(false)
        .auth(true)
        .description(
            "Ask the OAuth identity provider for an access token bound to a DPoP key (RFC 9449) and prove that key at login (OAUTH_AUTHORIZATION_CODE and OAUTH_CLIENT_CREDENTIALS only, JDBC-compatible). On accounts where DPoP-bound sessions are enabled, Snowflake binds the session to that key; to require that, also set enable_dpop_bound_session",
        )
        .scopes(&[ParamScope::Connection])
        .mutable_after_connect(false)
        .build(),
    ParamDef::builder()
        .canonical_name(param_names::OAUTH_CREDENTIALS_IN_BODY)
        .visible_to(all_except!(NodeJs))
        .value_type(ValueType::Bool)
        .default(DefaultValue::Bool(false))
        .sensitive(false)
        .auth(true)
        .description("Send client_id/client_secret in the OAUTH_CLIENT_CREDENTIALS token request body (client_secret_post) instead of the HTTP Basic header")
        .scopes(&[ParamScope::Connection])
        .mutable_after_connect(false)
        .build(),
    // ── Session ─────────────────────────────────────────────────────────
    ParamDef::builder()
        .canonical_name(param_names::DATABASE)
        .aliases(&[Alias::scoped(Wrapper::DotNet, "DB")])
        .value_type(ValueType::String)
        .sensitive(false)
        .auth(false)
        .description("Default database to use")
        .scopes(&[ParamScope::Session])
        .mutable_after_connect(true)
        .build(),
    ParamDef::builder()
        .canonical_name(param_names::SCHEMA)
        .value_type(ValueType::String)
        .sensitive(false)
        .auth(false)
        .description("Default schema to use")
        .scopes(&[ParamScope::Session])
        .mutable_after_connect(true)
        .build(),
    ParamDef::builder()
        .canonical_name(param_names::WAREHOUSE)
        .value_type(ValueType::String)
        .sensitive(false)
        .auth(false)
        .description("Default warehouse to use")
        .scopes(&[ParamScope::Session])
        .mutable_after_connect(true)
        .build(),
    ParamDef::builder()
        .canonical_name(param_names::ROLE)
        .value_type(ValueType::String)
        .sensitive(false)
        .auth(false)
        .description("Default role to use")
        .scopes(&[ParamScope::Session])
        .mutable_after_connect(true)
        .build(),
    ParamDef::builder()
        .canonical_name(param_names::TIMEZONE)
        .value_type(ValueType::String)
        .sensitive(false)
        .auth(false)
        .description("Session timezone, overridable per statement")
        .scopes(&[ParamScope::Session, ParamScope::Statement])
        .mutable_after_connect(true)
        .send_as_session_parameter(SendAsSessionParameter::Exact)
        .send_as_query_parameter(true)
        .build(),
    ParamDef::builder()
        .canonical_name(param_names::AUTOCOMMIT)
        .visible_to(all_except!(NodeJs))
        .value_type(ValueType::Bool)
        .sensitive(false)
        .auth(false)
        .description("Session autocommit mode")
        .scopes(&[ParamScope::Session])
        .mutable_after_connect(true)
        .send_as_session_parameter(SendAsSessionParameter::Exact)
        .build(),
    ParamDef::builder()
        .canonical_name(param_names::CLIENT_TIMESTAMP_TYPE_MAPPING)
        .visible_to(all_except!(NodeJs))
        .value_type(ValueType::String)
        .sensitive(false)
        .auth(false)
        .description("Timestamp type used for generic timestamp values")
        .scopes(&[ParamScope::Session])
        .mutable_after_connect(true)
        .send_as_session_parameter(SendAsSessionParameter::Exact)
        .build(),
    ParamDef::builder()
        .canonical_name(param_names::CLIENT_METADATA_REQUEST_USE_CONNECTION_CTX)
        .visible_to(all_except!(NodeJs))
        .value_type(ValueType::Bool)
        .sensitive(false)
        .auth(false)
        .description("Use the connection context for metadata requests")
        .scopes(&[ParamScope::Session])
        .mutable_after_connect(true)
        .send_as_session_parameter(SendAsSessionParameter::Exact)
        .build(),
    ParamDef::builder()
        .canonical_name(param_names::SERVICE_NAME)
        .visible_to(all_except!(NodeJs))
        .value_type(ValueType::String)
        .sensitive(false)
        .auth(false)
        .description("Snowflake service name")
        .scopes(&[ParamScope::Session])
        .mutable_after_connect(true)
        .send_as_session_parameter(SendAsSessionParameter::Exact)
        .build(),
    ParamDef::builder()
        .canonical_name(param_names::GCS_USE_DOWNSCOPED_CREDENTIAL)
        .visible_to(all_except!(NodeJs))
        .value_type(ValueType::Bool)
        .sensitive(false)
        .auth(false)
        .description("Use downscoped credentials for GCS")
        .scopes(&[ParamScope::Session])
        .mutable_after_connect(true)
        .send_as_session_parameter(SendAsSessionParameter::Exact)
        .build(),
    ParamDef::builder()
        .canonical_name(param_names::CLIENT_OUT_OF_BAND_TELEMETRY_ENABLED)
        .visible_to(all_except!(NodeJs))
        .value_type(ValueType::Bool)
        .sensitive(false)
        .auth(false)
        .description("Enable out-of-band client telemetry")
        .scopes(&[ParamScope::Session])
        .mutable_after_connect(true)
        .send_as_session_parameter(SendAsSessionParameter::Exact)
        .build(),
    ParamDef::builder()
        .canonical_name(param_names::ODBC_QUERY_RESULT_FORMAT)
        .value_type(ValueType::String)
        .sensitive(false)
        .auth(false)
        .description("Session query result format (JSON or ARROW)")
        .scopes(&[ParamScope::Session])
        .mutable_after_connect(true)
        .visible_to(visible_to!(Odbc))
        .send_as_session_parameter(SendAsSessionParameter::Exact)
        .build(),
    ParamDef::builder()
        .canonical_name(param_names::DOTNET_QUERY_RESULT_FORMAT)
        .value_type(ValueType::String)
        .sensitive(false)
        .auth(false)
        .description("Session query result format (JSON or ARROW)")
        .scopes(&[ParamScope::Session])
        .mutable_after_connect(true)
        .visible_to(visible_to!(DotNet))
        .send_as_session_parameter(SendAsSessionParameter::Exact)
        .build(),
    ParamDef::builder()
        .canonical_name(param_names::SECONDARY_ROLES)
        .visible_to(all_except!(NodeJs))
        // Legacy ODBC's `SecondaryRoles` connection attribute has no separator,
        // so the connection-string parser uppercases it to `SECONDARYROLES`
        // (not `SECONDARY_ROLES`); scope that spelling to ODBC so the wrapper
        // canonicalizes it to `secondary_roles`.
        .aliases(&[Alias::scoped(Wrapper::Odbc, "SECONDARYROLES")])
        .value_type(ValueType::String)
        .sensitive(false)
        .auth(false)
        .description("Secondary-roles activation mode sent at login (e.g. ALL or NONE)")
        .scopes(&[ParamScope::Connection])
        .mutable_after_connect(false)
        .build(),
    // ── TLS ─────────────────────────────────────────────────────────────
    ParamDef::builder()
        .canonical_name(param_names::CUSTOM_ROOT_STORE_PATH)
        .visible_to(all_except!(NodeJs))
        // No alias: legacy ODBC had no custom-root-store DSN key (only `SSL`), and
        // the `TLS_`-prefixed spelling had no users — the canonical name resolves
        // for every wrapper case-insensitively.
        .value_type(ValueType::String)
        .sensitive(false)
        .auth(false)
        .description("Path to custom root certificate store")
        .scopes(&[ParamScope::Connection])
        .mutable_after_connect(false)
        .build(),
    ParamDef::builder()
        .canonical_name(param_names::EXTRA_ROOT_STORE_PATH)
        .value_type(ValueType::String)
        .sensitive(false)
        .auth(false)
        .description("Path to root certificates added to the default root store")
        .scopes(&[ParamScope::Connection])
        .mutable_after_connect(false)
        .visible_to(VisibleTo::Only(&[]))
        .build(),
    ParamDef::builder()
        .canonical_name(param_names::VERIFY_HOSTNAME)
        .visible_to(all_except!(NodeJs))
        // No alias: no legacy TLS-verification DSN key existed, and the
        // `TLS_VERIFY_HOSTNAME` spelling had no users.
        .value_type(ValueType::Bool)
        .default(DefaultValue::Bool(true))
        .sensitive(false)
        .auth(false)
        .description("Whether to verify the server hostname in TLS")
        .scopes(&[ParamScope::Connection])
        .mutable_after_connect(false)
        .build(),
    ParamDef::builder()
        .canonical_name(param_names::VERIFY_CERTIFICATES)
        .visible_to(all_except!(NodeJs))
        // No alias: see `verify_hostname` above.
        .value_type(ValueType::Bool)
        .default(DefaultValue::Bool(true))
        .sensitive(false)
        .auth(false)
        .description("Whether to verify TLS certificates")
        .scopes(&[ParamScope::Connection])
        .mutable_after_connect(false)
        .build(),
    ParamDef::builder()
        .canonical_name(param_names::TLS_SKIP_VERIFY)
        .visible_to(all_except!(NodeJs))
        .value_type(ValueType::Bool)
        .default(DefaultValue::Bool(false))
        .sensitive(false)
        .auth(false)
        .description("Skip all TLS verification with a single switch: disables both certificate and hostname checks (and, since certificate verification is off, CRL revocation checks are bypassed too). Insecure; intended for testing only")
        .scopes(&[ParamScope::Connection])
        .mutable_after_connect(false)
        .build(),
    // TLS protocol-version window.
    ParamDef::builder()
        .canonical_name(param_names::MIN_TLS_VERSION)
        .aliases(&[
            Alias::scoped(Wrapper::DotNet, "MINTLS"),
        ])
        .visible_to(all_except!(NodeJs))
        .value_type(ValueType::String)
        .default(DefaultValue::String("tls12"))
        .sensitive(false)
        .auth(false)
        .description("Minimum TLS protocol version to negotiate (tls12 or tls13)")
        .scopes(&[ParamScope::Connection])
        .mutable_after_connect(false)
        .build(),
    ParamDef::builder()
        .canonical_name(param_names::MAX_TLS_VERSION)
        .aliases(&[
            Alias::scoped(Wrapper::DotNet, "MAXTLS"),
        ])
        .visible_to(all_except!(NodeJs))
        .value_type(ValueType::String)
        .default(DefaultValue::String("tls13"))
        .sensitive(false)
        .auth(false)
        .description("Maximum TLS protocol version to negotiate (tls12 or tls13)")
        .scopes(&[ParamScope::Connection])
        .mutable_after_connect(false)
        .build(),
    ParamDef::builder()
        .canonical_name(param_names::TLS_PREFER_POST_QUANTUM)
        .value_type(ValueType::Bool)
        .default(DefaultValue::Bool(false))
        .sensitive(false)
        .auth(false)
        .description("Prefer the post-quantum X25519MLKEM768 key exchange over a classical group (X25519, or P-256 in FIPS builds), in FIPS builds too. The preferred group is listed first and its key share is sent in the ClientHello; servers that honor the client's order negotiate it, others pick their own. Applies to the connection's clients: login, queries, stage transfers and workload identity during login. CRL downloads, platform detection and the standalone workload identity attestation call prefer a classical group")
        .visible_to(all_except!(NodeJs))
        .scopes(&[ParamScope::Connection])
        .mutable_after_connect(false)
        .build(),
    // ── CRL ─────────────────────────────────────────────────────────────
    ParamDef::builder()
        .canonical_name(param_names::CRL_CHECK_MODE)
        // Current ODBC DSN spellings. The 3.x pair `CRL_CHECK` / `CRL_ADVISORY`
        // cannot 1:1-alias this enum (two keys, last write wins), so those are
        // ODBC-only deprecated params the driver accepts and does not apply.
        // Python uses the `cert_revocation_check_mode` legacy kwarg, rewritten
        // wrapper-side by `_LEGACY_REWRITES`.
        .aliases(&[
            Alias::scoped(Wrapper::Odbc, "CRL_MODE"),
            Alias::scoped(Wrapper::Odbc, "CRL_ENABLED"),
            Alias::scoped(Wrapper::NodeJs, "certRevocationCheckMode"),
            Alias::scoped(Wrapper::DotNet, "CERTREVOCATIONCHECKMODE"),
        ])
        .exclude_canonical_name_for(&[Wrapper::NodeJs])
        // Free-form string in core: the ODBC wrapper maps its `CRL_MODE` /
        // `CRL_ENABLED` wire spellings to the `DISABLED` / `ENABLED` / `ADVISORY`
        // tokens that `CrlConfig::from_settings` accepts before the value
        // reaches core.
        .value_type(ValueType::String)
        .default(DefaultValue::String("DISABLED"))
        .sensitive(false)
        .auth(false)
        .description("Certificate revocation check mode (DISABLED, ENABLED, ADVISORY)")
        .scopes(&[ParamScope::Connection])
        .mutable_after_connect(false)
        .build(),
    ParamDef::builder()
        .canonical_name(param_names::CRL_ENABLE_DISK_CACHING)
        .aliases(&[
            Alias::scoped(Wrapper::Odbc, "CRL_DISK_CACHING"),
            Alias::scoped(Wrapper::NodeJs, "crlOnDiskCache"),
            Alias::scoped(Wrapper::DotNet, "ENABLECRLDISKCACHING"),
        ])
        .exclude_canonical_name_for(&[Wrapper::NodeJs])
        .value_type(ValueType::Bool)
        .default(DefaultValue::Bool(true))
        .sensitive(false)
        .auth(false)
        .description("Enable disk caching for CRL responses")
        .scopes(&[ParamScope::Connection])
        .mutable_after_connect(false)
        .build(),
    ParamDef::builder()
        .canonical_name(param_names::CRL_ENABLE_MEMORY_CACHING)
        .aliases(&[
            Alias::scoped(Wrapper::Odbc, "CRL_MEMORY_CACHING"),
            Alias::scoped(Wrapper::NodeJs, "crlInMemoryCache"),
            Alias::scoped(Wrapper::DotNet, "ENABLECRLINMEMORYCACHING"),
        ])
        .exclude_canonical_name_for(&[Wrapper::NodeJs])
        .value_type(ValueType::Bool)
        .default(DefaultValue::Bool(true))
        .sensitive(false)
        .auth(false)
        .description("Enable in-memory caching for CRL responses")
        .scopes(&[ParamScope::Connection])
        .mutable_after_connect(false)
        .build(),
    ParamDef::builder()
        .canonical_name(param_names::CRL_CACHE_DIR)
        .aliases(&[Alias::scoped(Wrapper::NodeJs, "crlCacheDir")])
        .exclude_canonical_name_for(&[Wrapper::NodeJs])
        .value_type(ValueType::String)
        .sensitive(false)
        .auth(false)
        .description("Directory for CRL cache files")
        .scopes(&[ParamScope::Connection])
        .mutable_after_connect(false)
        .build(),
    ParamDef::builder()
        .canonical_name(param_names::CRL_MAX_DOWNLOAD_SIZE)
        .aliases(&[
            Alias::scoped(Wrapper::NodeJs, "crlDownloadMaxSize"),
            Alias::scoped(Wrapper::DotNet, "CRLDOWNLOADMAXSIZE"),
        ])
        .exclude_canonical_name_for(&[Wrapper::NodeJs])
        .value_type(ValueType::Int)
        .default(DefaultValue::Int(20 * 1024 * 1024))
        .sensitive(false)
        .auth(false)
        .description("Maximum CRL download size in bytes before the download is aborted")
        .scopes(&[ParamScope::Connection])
        .mutable_after_connect(false)
        .build(),
    ParamDef::builder()
        .canonical_name(param_names::CRL_VALIDITY_TIME)
        .aliases(&[Alias::scoped_millis(Wrapper::NodeJs, "crlCacheValidityTime")])
        .exclude_canonical_name_for(&[Wrapper::NodeJs])
        .value_type(ValueType::Int)
        .default(DefaultValue::Int(86400))
        .sensitive(false)
        .auth(false)
        .description("Maximum age in seconds of a cached CRL before it is re-fetched")
        .scopes(&[ParamScope::Connection])
        .mutable_after_connect(false)
        .build(),
    ParamDef::builder()
        .canonical_name(param_names::CRL_ON_DISK_CACHE_REMOVAL_DELAY)
        .visible_to(all_except!(NodeJs))
        .value_type(ValueType::Int)
        .default(DefaultValue::Int(604800))
        .sensitive(false)
        .auth(false)
        .description("Delay in seconds after a CRL's nextUpdate before it is purged from the on-disk cache")
        .scopes(&[ParamScope::Connection])
        .mutable_after_connect(false)
        .build(),
    ParamDef::builder()
        .canonical_name(param_names::CRL_CACHE_CLEANUP_INTERVAL)
        .visible_to(all_except!(NodeJs))
        .value_type(ValueType::Int)
        .default(DefaultValue::Int(3600))
        .sensitive(false)
        .auth(false)
        .description("Interval in seconds between background CRL cache cleanup passes")
        .scopes(&[ParamScope::Connection])
        .mutable_after_connect(false)
        .build(),
    ParamDef::builder()
        .canonical_name(param_names::CRL_CACHE_START_CLEANUP)
        .visible_to(all_except!(NodeJs))
        .value_type(ValueType::Bool)
        .default(DefaultValue::Bool(false))
        .sensitive(false)
        .auth(false)
        .description("Run the background CRL cache cleanup task")
        .scopes(&[ParamScope::Connection])
        .mutable_after_connect(false)
        .build(),
    ParamDef::builder()
        .canonical_name(param_names::CRL_UNSAFE_SKIP_FILE_PERMISSIONS_CHECK)
        .visible_to(all_except!(NodeJs))
        .value_type(ValueType::Bool)
        .default(DefaultValue::Bool(false))
        .sensitive(false)
        .auth(false)
        .description("Skip verification that on-disk CRL cache files and directory are owner-only (0600/0700)")
        .scopes(&[ParamScope::Connection])
        .mutable_after_connect(false)
        .build(),
    ParamDef::builder()
        .canonical_name(param_names::CRL_ALLOW_CERTIFICATES_WITHOUT_CRL_URL)
        .aliases(&[
            Alias::scoped(Wrapper::Odbc, "CRL_ALLOW_NO_CRL"),
            Alias::scoped(Wrapper::NodeJs, "crlAllowCertificatesWithoutCrlURL"),
            Alias::scoped(Wrapper::DotNet, "ALLOWCERTIFICATESWITHOUTCRLURL"),
        ])
        .exclude_canonical_name_for(&[Wrapper::NodeJs])
        .value_type(ValueType::Bool)
        .default(DefaultValue::Bool(false))
        .sensitive(false)
        .auth(false)
        .description("Allow certificates that do not include a CRL distribution URL")
        .scopes(&[ParamScope::Connection])
        .mutable_after_connect(false)
        .build(),
    ParamDef::builder()
        .canonical_name(param_names::CRL_HTTP_TIMEOUT)
        .aliases(&[
            Alias::scoped(Wrapper::Odbc, "CRL_DOWNLOAD_TIMEOUT"),
            Alias::scoped_millis(Wrapper::NodeJs, "crlDownloadTimeout"),
            Alias::scoped(Wrapper::DotNet, "CRLDOWNLOADTIMEOUT"),
        ])
        .exclude_canonical_name_for(&[Wrapper::NodeJs])
        .value_type(ValueType::Int)
        .default(DefaultValue::Int(10))
        .sensitive(false)
        .auth(false)
        .description("HTTP timeout in seconds for CRL endpoint requests")
        .scopes(&[ParamScope::Connection])
        .mutable_after_connect(false)
        .build(),
    ParamDef::builder()
        .canonical_name(param_names::CRL_CONNECTION_TIMEOUT)
        .visible_to(all_except!(NodeJs))
        .value_type(ValueType::Int)
        .default(DefaultValue::Int(10))
        .sensitive(false)
        .auth(false)
        .description("Connection timeout in seconds for CRL endpoints")
        .scopes(&[ParamScope::Connection])
        .mutable_after_connect(false)
        .build(),
    // ── Client ──────────────────────────────────────────────────────────
    ParamDef::builder()
        .canonical_name(param_names::CONNECTION_NAME)
        .aliases(&[Alias::scoped(Wrapper::NodeJs, "connectionName")])
        .exclude_canonical_name_for(&[Wrapper::NodeJs])
        .value_type(ValueType::String)
        .sensitive(false)
        .auth(false)
        .description("Named connection to load from TOML configuration files")
        .scopes(&[ParamScope::Connection])
        .mutable_after_connect(false)
        .build(),
    ParamDef::builder()
        .canonical_name(param_names::LOG_MAX_QUERY_LENGTH)
        .visible_to(all_except!(NodeJs))
        .value_type(ValueType::Int)
        .default(DefaultValue::Int(80))
        .sensitive(false)
        .auth(false)
        .description("Maximum number of characters of a query string to include in log messages")
        .scopes(&[ParamScope::Connection])
        .mutable_after_connect(false)
        .build(),
    ParamDef::builder()
        .canonical_name(param_names::LOG_QUERY_TEXT)
        .visible_to(all_except!(NodeJs))
        .value_type(ValueType::Bool)
        .additional_value_type(ValueType::String)
        .default(DefaultValue::Bool(false))
        .sensitive(false)
        .auth(false)
        .description("Include the (truncated) SQL text in INFO query logs")
        .scopes(&[ParamScope::Connection])
        .mutable_after_connect(false)
        .build(),
    ParamDef::builder()
        .canonical_name(param_names::LOG_QUERY_PARAMETERS)
        .visible_to(all_except!(NodeJs))
        .value_type(ValueType::Bool)
        .additional_value_type(ValueType::String)
        .default(DefaultValue::Bool(false))
        .sensitive(false)
        .auth(false)
        .description("Include the (truncated) JSON bindings in INFO query logs (requires log_query_text)")
        .scopes(&[ParamScope::Connection])
        .mutable_after_connect(false)
        .build(),
    // ── Logout ────────────────────────────────────────────────────────
    ParamDef::builder()
        .canonical_name(param_names::SERVER_SESSION_KEEP_ALIVE)
        .aliases(&[Alias::scoped(Wrapper::NodeJs, "serverSessionKeepAlive")])
        .exclude_canonical_name_for(&[Wrapper::NodeJs])
        .value_type(ValueType::Bool)
        .sensitive(false)
        .auth(false)
        .description("Control server session lifecycle: true=keep alive, false=always logout, null=auto-detect")
        .scopes(&[ParamScope::Connection])
        .mutable_after_connect(false)
        .build(),
    ParamDef::builder()
        .canonical_name(param_names::ENABLE_SERVER_SESSION_KEEP_ALIVE_AUTO_DETECTION)
        .visible_to(all_except!(NodeJs))
        .value_type(ValueType::Bool)
        .sensitive(false)
        .auth(false)
        .description("Enable auto-detection of async queries before logout (SNOW-2314152)")
        .scopes(&[ParamScope::Connection])
        .mutable_after_connect(false)
        .build(),
    ParamDef::builder()
        .canonical_name(param_names::LOGOUT_ERROR_STRATEGY)
        .visible_to(all_except!(NodeJs))
        .value_type(ValueType::String)
        .sensitive(false)
        .auth(false)
        .description("Error handling strategy for logout: 'best_effort' or 'strict'")
        .scopes(&[ParamScope::Connection])
        .mutable_after_connect(true)
        .build(),
    ParamDef::builder()
        .canonical_name(param_names::LOGOUT_TOTAL_TIMEOUT_SECONDS)
        .visible_to(all_except!(NodeJs))
        .value_type(ValueType::Int)
        .sensitive(false)
        .auth(false)
        .description("Total timeout budget for logout operation including retries")
        .scopes(&[ParamScope::Connection])
        .mutable_after_connect(true)
        .build(),
    ParamDef::builder()
        .canonical_name(param_names::LOGOUT_MAX_ATTEMPTS)
        .visible_to(all_except!(NodeJs))
        .value_type(ValueType::Int)
        .sensitive(false)
        .auth(false)
        .description("Maximum total attempts for logout (1 = no retry, 3 = 2 retries)")
        .scopes(&[ParamScope::Connection])
        .mutable_after_connect(true)
        .build(),
    ParamDef::builder()
        .canonical_name(param_names::LOGOUT_REQUEST_TIMEOUT_SECONDS)
        .visible_to(all_except!(NodeJs))
        .value_type(ValueType::Int)
        .sensitive(false)
        .auth(false)
        .description("Per-request socket timeout for individual logout attempts")
        .scopes(&[ParamScope::Connection])
        .mutable_after_connect(true)
        .build(),
    ParamDef::builder()
        .canonical_name(param_names::RETRY_MAX_ATTEMPTS)
        .visible_to(all_except!(NodeJs))
        .aliases(&[Alias::scoped(Wrapper::Odbc, "MaxHttpRetries")])
        .value_type(ValueType::Int)
        .sensitive(false)
        .auth(false)
        .description("Maximum total attempts for general HTTP calls, query submission, and result chunk downloads. Defaults to 16 per 300 seconds of retry window for HTTP and 6 for chunks. Without a retry window, as in Python by default, statement submission and login have no attempt limit and other HTTP calls default to 16. Set to 1 for a single attempt. Values below 1 keep the default. Polls of an accepted query retry until query_timeout, a statement timeout, or cancellation. Logout has its own attempt limit")
        .scopes(&[ParamScope::Connection])
        .mutable_after_connect(false)
        .build(),
    ParamDef::builder()
        .canonical_name(param_names::RETRY_EXTRA_STATUS_CODES)
        .visible_to(all_except!(NodeJs))
        .value_type(ValueType::String)
        .sensitive(false)
        .auth(false)
        .description("Additional HTTP status codes (comma-separated) to retry on general HTTP and PUT/GET calls, beyond the built-in 408/429/307/308/5xx set")
        .scopes(&[ParamScope::Connection])
        .mutable_after_connect(false)
        .build(),
    ParamDef::builder()
        .canonical_name(param_names::PUT_GET_MAX_ATTEMPTS)
        .visible_to(all_except!(NodeJs))
        // ODBC-only 3.x spellings (`Snowflake.h`). The ODBC wrapper resolves conflicts:
        // `PUT_GET_MAX_ATTEMPTS` wins when present; otherwise the maximum of any
        // supplied legacy alias values is used.
        .aliases(&[Alias::scoped(Wrapper::Odbc, "PUT_MAXRETRIES"), Alias::scoped(Wrapper::Odbc, "GET_MAXRETRIES")])
        .value_type(ValueType::Int)
        .default(DefaultValue::Int(DEFAULT_PUT_GET_MAX_ATTEMPTS as i64))
        .sensitive(false)
        .auth(false)
        .description("Maximum total attempts for a single PUT/GET file transfer (1 = no retry)")
        .scopes(&[ParamScope::Connection])
        .mutable_after_connect(true)
        .build(),
    ParamDef::builder()
        .canonical_name(param_names::UPLOAD_STREAM_MAX_BUFFER_BYTES)
        // ODBC and Node.js have no stream-upload API, so the setting would
        // have no effect there.
        .visible_to(all_except!(NodeJs, Odbc))
        .value_type(ValueType::Int)
        .default(DefaultValue::Int(DEFAULT_UPLOAD_STREAM_MAX_BUFFER_BYTES as i64))
        .sensitive(false)
        .auth(false)
        .description("Maximum bytes of one upload stream, counted before compression, held in memory before it spills to a temporary file in put_tempdir (or the system temp directory). 0 uses the default (128 MiB) and -1 never spills; other negative values are rejected. The limit applies to each concurrent upload separately. Client-only, never sent to the server")
        .scopes(&[ParamScope::Connection])
        .mutable_after_connect(true)
        .build(),
    // ── Retry backoff curve (shared by HTTP and PUT/GET pipelines) ──────
    ParamDef::builder()
        .canonical_name(param_names::RETRY_BACKOFF_BASE_MS)
        .visible_to(all_except!(NodeJs))
        .value_type(ValueType::Int)
        .sensitive(false)
        .auth(false)
        .description("Initial retry delay in milliseconds (absent = 1000 for ordinary HTTP requests, 250 for result chunks and PUT/GET)")
        .scopes(&[ParamScope::Connection])
        .mutable_after_connect(false)
        .build(),
    ParamDef::builder()
        .canonical_name(param_names::RETRY_BACKOFF_CAP_MS)
        .visible_to(all_except!(NodeJs))
        .value_type(ValueType::Int)
        .sensitive(false)
        .auth(false)
        .description("Maximum retry delay in milliseconds (absent = 60000 for ordinary HTTP requests, 16000 for result chunks and PUT/GET)")
        .scopes(&[ParamScope::Connection])
        .mutable_after_connect(false)
        .build(),
    ParamDef::builder()
        .canonical_name(param_names::RETRY_BACKOFF_FACTOR)
        .visible_to(all_except!(NodeJs))
        .value_type(ValueType::Double)
        .default(DefaultValue::Double(DEFAULT_RETRY_BACKOFF_FACTOR))
        .sensitive(false)
        .auth(false)
        .description("Multiplier applied to the backoff delay after each retry attempt")
        .scopes(&[ParamScope::Connection])
        .mutable_after_connect(false)
        .build(),
    ParamDef::builder()
        .canonical_name(param_names::RETRY_BACKOFF_JITTER)
        .visible_to(all_except!(NodeJs))
        .value_type(ValueType::String)
        .sensitive(false)
        .auth(false)
        .description("Retry jitter: 'symmetric' (plus or minus 50%), 'none', 'full', or 'decorrelated' (absent = symmetric for ordinary HTTP, decorrelated for result chunks and PUT/GET)")
        .scopes(&[ParamScope::Connection])
        .mutable_after_connect(false)
        .build(),
    // ── Timeout configuration ─────────────────────────────────────────
    ParamDef::builder()
        .canonical_name(param_names::RETRY_WINDOW)
        .visible_to(VisibleTo::Only(&[]))
        .value_type(ValueType::Int)
        .sensitive(false)
        .auth(false)
        .description("Internal HTTP retry window in seconds. Defaults to 300 seconds or a longer request_timeout; Python has no window unless one is set. Zero disables the window; unless retry_max_attempts is set, statement execution and login then retry until they succeed or query_timeout or login_timeout expires, while other requests keep 16 attempts. For query submission and login it limits when attempts may start. Results fetched by query ID and other HTTP calls use request_timeout instead; an explicit value only shortens it. query_timeout or a statement timeout replaces the default window for statement submission; an explicit value still applies, so it can only shorten those retries. Polls of an accepted query retry until query_timeout, a statement timeout, or cancellation")
        .scopes(&[ParamScope::Connection])
        .mutable_after_connect(false)
        .build(),
    ParamDef::builder()
        .canonical_name(param_names::LOGIN_TIMEOUT)
        // `LOGIN_TIMEOUT` matches this canonical case-insensitively for every
        // wrapper except ODBC, where it is scoped to `authentication_timeout`
        // (see that param's `Alias::scoped(Wrapper::Odbc, "LOGIN_TIMEOUT")`).
        // `retryTimeout` is the legacy Node.js option for this same clock, not
        // for `retry_timeout`.
        .aliases(&[Alias::scoped(Wrapper::NodeJs, "retryTimeout")])
        .exclude_canonical_name_for(&[Wrapper::NodeJs])
        .value_type(ValueType::Int)
        .default(DefaultValue::Int(DEFAULT_LOGIN_TIMEOUT_SECS as i64))
        .sensitive(false)
        .auth(false)
        .description("Wall-clock timeout in seconds for the entire login operation including retries (0 = no timeout)")
        .scopes(&[ParamScope::Connection])
        .mutable_after_connect(false)
        .build(),
    ParamDef::builder()
        .canonical_name(param_names::QUERY_READ_TIMEOUT)
        .aliases(&[Alias::scoped(Wrapper::Jdbc, "HTTP_CLIENT_SOCKET_TIMEOUT")])
        .visible_to(VisibleTo::Only(&[]))
        .value_type(ValueType::Int)
        .default(DefaultValue::Int(DEFAULT_QUERY_READ_TIMEOUT_SECS as i64))
        .sensitive(false)
        .auth(false)
        .description("Internal inactivity timeout in seconds for query submission and result polling, covering the wait for response headers and the gaps between body reads. Zero disables it")
        .scopes(&[ParamScope::Connection])
        .mutable_after_connect(false)
        .build(),
    ParamDef::builder()
        .canonical_name(param_names::QUERY_TIMEOUT)
        .visible_to(all_except!(NodeJs))
        .value_type(ValueType::Int)
        .default(DefaultValue::Int(DEFAULT_QUERY_TIMEOUT_SECS as i64))
        .sensitive(false)
        .auth(false)
        .description("Client-side wall-clock timeout in seconds for query execution, including submission and result polling for an accepted statement. When a positive statement timeout is also provided, the client uses the smaller of query_timeout and the statement timeout plus 60 seconds. Set to 0 for no connection-level query timeout")
        .scopes(&[ParamScope::Connection])
        .mutable_after_connect(false)
        .build(),
    ParamDef::builder()
        .canonical_name(param_names::REQUEST_TIMEOUT)
        .visible_to(all_except!(NodeJs))
        .aliases(&[Alias::scoped(Wrapper::Jdbc, "networkTimeout")])
        .value_type(ValueType::Int)
        .default(DefaultValue::Int(DEFAULT_REQUEST_TIMEOUT_SECS as i64))
        .sensitive(false)
        .auth(false)
        .description("Wall-clock timeout in seconds for all other operations (close session, heartbeat, etc.) including retries (0 = no timeout). Retries of a result fetched by query ID may start only within this time; an attempt that has started keeps its full retry_timeout")
        .scopes(&[ParamScope::Connection])
        .mutable_after_connect(false)
        .build(),
    ParamDef::builder()
        .canonical_name(param_names::RETRY_TIMEOUT)
        .aliases(&[Alias::scoped_millis(Wrapper::NodeJs, "timeout")])
        .exclude_canonical_name_for(&[Wrapper::NodeJs])
        .value_type(ValueType::Int)
        .sensitive(false)
        .auth(false)
        .description("Per-attempt HTTP wall-clock timeout in seconds. Set to 0 to disable it. Query requests use this limit only when explicitly set, alongside the inactivity timeout. Other ordinary HTTP attempts default to 300 seconds")
        .scopes(&[ParamScope::Connection])
        .mutable_after_connect(false)
        .build(),
    ParamDef::builder()
        .canonical_name(param_names::CLEANUP_WAIT)
        .visible_to(visible_to!(DotNet))
        .value_type(ValueType::Int)
        .default(DefaultValue::Int(DEFAULT_CLEANUP_WAIT_SECS as i64))
        .sensitive(false)
        .auth(false)
        .description("How long in seconds a cancelled or timed-out operation waits for its cleanup, such as the abort request of a query, before it reports the cancellation or timeout (0 = wait until the cleanup finishes, negative = do not wait)")
        .scopes(&[ParamScope::Connection])
        .mutable_after_connect(false)
        .build(),
    ParamDef::builder()
        .canonical_name(param_names::ABORT_REQUEST_TIMEOUT)
        .visible_to(visible_to!(DotNet))
        .value_type(ValueType::Int)
        .default(DefaultValue::Int(DEFAULT_ABORT_REQUEST_TIMEOUT_SECS as i64))
        .sensitive(false)
        .auth(false)
        .description("Wall-clock timeout in seconds for the request that aborts a cancelled or timed-out query (0 = no timeout)")
        .scopes(&[ParamScope::Connection])
        .mutable_after_connect(false)
        .build(),
    ParamDef::builder()
        .canonical_name(param_names::CONNECT_TIMEOUT)
        .visible_to(all_except!(NodeJs))
        .aliases(&[Alias::scoped(Wrapper::Jdbc, "HTTP_CLIENT_CONNECTION_TIMEOUT")])
        .value_type(ValueType::Int)
        .sensitive(false)
        .auth(false)
        .description("HTTP connect timeout in seconds for name lookup, TCP, and TLS (0 = no timeout, absent = 60)")
        .scopes(&[ParamScope::Connection])
        .mutable_after_connect(false)
        .build(),
    ParamDef::builder()
        .canonical_name(param_names::CHUNK_DOWNLOAD_READ_TIMEOUT)
        .aliases(aliases![Jdbc; "chunkDownloadReadTimeout"])
        .value_type(ValueType::Int)
        .sensitive(false)
        .auth(false)
        .description(
            "Seconds a result chunk download may receive no data, while waiting \
             for the response or between body reads, before the download is retried. \
             0 or a negative value disables the timer. \
             When unset, an explicit retry_timeout applies, otherwise 30.",
        )
        .scopes(&[ParamScope::Connection])
        .mutable_after_connect(false)
        .visible_to(visible_to!(Jdbc, Python, Odbc, DotNet))
        .build(),
    ParamDef::builder()
        .canonical_name(param_names::PLATFORM_DETECTION_TIMEOUT_SECONDS)
        .value_type(ValueType::Double)
        .sensitive(false)
        .auth(false)
        .description(
            "Python-only. Accepted for compatibility and ignored; each \
             cloud-metadata platform check is limited to 2 seconds.",
        )
        .scopes(&[ParamScope::Connection])
        .mutable_after_connect(false)
        .visible_to(visible_to!(Python))
        .build(),
    ParamDef::builder()
        .canonical_name(param_names::PLATFORM_DETECTION_TIMEOUT_MS)
        .aliases(aliases![Jdbc; "platformDetectionTimeoutMs"])
        .value_type(ValueType::Int)
        .sensitive(false)
        .auth(false)
        .description(
            "JDBC-only. Per-detector platform-detection timeout in milliseconds. \
             0 skips metadata and STS probes and keeps environment-variable checks. \
             A negative value is treated as 0. A value above 5000 is clamped to 5000. \
             A value that is not an integer is rejected. \
             When unset, SNOWFLAKE_PLATFORM_DETECTION_TIMEOUT_MS applies. Otherwise \
             each probe is limited to 2 seconds.",
        )
        .scopes(&[ParamScope::Connection])
        .mutable_after_connect(false)
        .visible_to(visible_to!(Jdbc))
        .build(),
    ParamDef::builder()
        .canonical_name(param_names::CLIENT_TELEMETRY_OPTIN)
        .value_type(ValueType::Bool)
        .sensitive(false)
        .auth(false)
        .description(
            "dotnet-only. Set to false to send no in-band telemetry for this connection, whatever \
             the server's CLIENT_TELEMETRY_ENABLED session parameter says. When unset or true, the \
             session parameter decides. Client-only, never forwarded to the server.",
        )
        .scopes(&[ParamScope::Connection])
        .mutable_after_connect(false)
        .visible_to(visible_to!(DotNet))
        .build(),
    ParamDef::builder()
        .canonical_name(param_names::TELEMETRY_FLUSH_SIZE)
        .value_type(ValueType::Int)
        .default(DefaultValue::Int(DEFAULT_TELEMETRY_FLUSH_SIZE))
        .sensitive(false)
        .auth(false)
        .description(
            "DotNet-only. Number of buffered in-band telemetry records of this connection that \
             triggers a flush to Snowflake. An integer from 1 to 10000. A value that is not an \
             integer in that range is rejected. Set at connect, cannot be changed after.",
        )
        .scopes(&[ParamScope::Connection])
        .mutable_after_connect(false)
        .visible_to(visible_to!(DotNet))
        .build(),
    ParamDef::builder()
        .canonical_name(param_names::TELEMETRY_FLUSH_INTERVAL_MS)
        .value_type(ValueType::Int)
        .default(DefaultValue::Int(DEFAULT_TELEMETRY_FLUSH_INTERVAL_MS))
        .sensitive(false)
        .auth(false)
        .description(
            "DotNet-only. Milliseconds between flushes of this connection's buffered in-band \
             telemetry while the connection stays open. An integer from 1000 to 86400000. A value \
             that is not an integer in that range is rejected. Set at connect, cannot be changed after.",
        )
        .scopes(&[ParamScope::Connection])
        .mutable_after_connect(false)
        .visible_to(visible_to!(DotNet))
        .build(),
    ParamDef::builder()
        .canonical_name(param_names::DISABLE_PLATFORM_DETECTION)
        .aliases(aliases![Jdbc; "disablePlatformDetection"])
        .value_type(ValueType::String)
        .additional_value_type(ValueType::Bool)
        .sensitive(false)
        .auth(false)
        .description(
            "JDBC-only. When true, platform detection reports [\"disabled\"] and \
             does not probe. The value is trimmed and accepts true, 1, and on, or false, \
             0, and off. When it is unset or another value, \
             SNOWFLAKE_DISABLE_PLATFORM_DETECTION applies, and that accepts only the \
             literal true.",
        )
        .scopes(&[ParamScope::Connection])
        .mutable_after_connect(false)
        .visible_to(visible_to!(Jdbc))
        .build(),
    ParamDef::builder()
        .canonical_name(param_names::UNSAFE_SKIP_CONFIG_FILE_PERMISSIONS_CHECK)
        .visible_to(all_except!(NodeJs))
        .value_type(ValueType::Bool)
        .default(DefaultValue::Bool(false))
        .sensitive(false)
        .auth(false)
        .description("When true, skip file permission checks on config.toml and connections.toml \
                      during connection setup. Use in environments where permissions cannot be \
                      controlled (CI runners, containers). Unix-only; ignored on Windows")
        .scopes(&[ParamScope::Connection])
        .mutable_after_connect(false)
        .build(),
    ParamDef::builder()
        .canonical_name(param_names::UNSAFE_FILE_WRITE)
        .visible_to(all_except!(NodeJs))
        .value_type(ValueType::Bool)
        .default(DefaultValue::Bool(false))
        .sensitive(false)
        .auth(false)
        .description("When true, GET downloads use the process umask permissions instead of owner-only \
                      (0600). Unix-only; ignored on Windows")
        .scopes(&[ParamScope::Connection])
        .mutable_after_connect(true)
        .build(),
    ParamDef::builder()
        .canonical_name(param_names::CLIENT_APP_ID)
        .visible_to(all_except!(NodeJs))
        .value_type(ValueType::String)
        .sensitive(false)
        .auth(false)
        .description("Driver identity sent as CLIENT_APP_ID in the login request (e.g. PythonConnector, SnowSQL)")
        .scopes(&[ParamScope::Connection])
        .mutable_after_connect(false)
        .build(),
    ParamDef::builder()
        .canonical_name(param_names::CLIENT_APP_VERSION)
        .visible_to(all_except!(NodeJs))
        .value_type(ValueType::String)
        .sensitive(false)
        .auth(false)
        .description("Driver version sent as CLIENT_APP_VERSION in the login request")
        .scopes(&[ParamScope::Connection])
        .mutable_after_connect(false)
        .build(),
    ParamDef::builder()
        .canonical_name(param_names::APPLICATION)
        .value_type(ValueType::String)
        .sensitive(false)
        .auth(false)
        .description("User-facing application name sent as CLIENT_ENVIRONMENT.APPLICATION (falls back to client_app_id)")
        .scopes(&[ParamScope::Connection])
        .mutable_after_connect(false)
        .build(),
    // ── Statement ──────────────────────────────────────────────────────
    ParamDef::builder()
        .canonical_name(param_names::ASYNC_EXECUTION)
        .visible_to(all_except!(NodeJs))
        .value_type(ValueType::Bool)
        .default(DefaultValue::Bool(false))
        .sensitive(false)
        .auth(false)
        .description("Execute queries asynchronously")
        .scopes(&[ParamScope::Statement])
        .mutable_after_connect(true)
        .build(),
    ParamDef::builder()
        .canonical_name(param_names::MULTI_STATEMENT_COUNT)
        .value_type(ValueType::Int)
        .sensitive(false)
        .auth(false)
        .description("Exact number of statements in a multi-statement query")
        .scopes(&[ParamScope::Statement])
        .mutable_after_connect(true)
        .send_as_query_parameter(true)
        .build(),
    ParamDef::builder()
        .canonical_name(param_names::QUERY_TAG)
        .aliases(&[Alias::scoped(Wrapper::NodeJs, "queryTag")])
        .exclude_canonical_name_for(&[Wrapper::NodeJs])
        .value_type(ValueType::String)
        .sensitive(false)
        .auth(false)
        .description("String label attached to queries and surfaced in QUERY_HISTORY. \
                      Settable at the session level (connection option or session override, \
                      forwarded as a login session parameter) and overridable per-statement.")
        // A session parameter that may also be overridden per-statement.
        .scopes(&[ParamScope::Session, ParamScope::Statement])
        .mutable_after_connect(true)
        .send_as_session_parameter(SendAsSessionParameter::Exact)
        .send_as_query_parameter(true)
        .build(),
    ParamDef::builder()
        .canonical_name(param_names::SKIP_UPLOAD_ON_CONTENT_MATCH)
        .visible_to(all_except!(NodeJs))
        .value_type(ValueType::Bool)
        .default(DefaultValue::Bool(false))
        .sensitive(false)
        .auth(false)
        .description("Skip re-uploading a PUT object when the remote stored digest (S3 x-amz-meta-sfc-digest / Azure x-ms-meta-sfcdigest / GCS x-goog-meta-sfc-digest) equals the local SHA-256. Optimization for racing concurrent uploaders; only meaningful when overwrite=true. Set per-statement via statement_set_options before each execute. Client-only, never forwarded to GS.")
        .scopes(&[ParamScope::Statement])
        .mutable_after_connect(true)
        .build(),
    ParamDef::builder()
        .canonical_name(param_names::CWD)
        .visible_to(all_except!(NodeJs))
        .value_type(ValueType::String)
        .sensitive(false)
        .auth(false)
        .description("Directory used to resolve relative local paths in PUT and GET. Set per-statement via statement_set_options before each execute. Client-only, never forwarded to GS.")
        .scopes(&[ParamScope::Statement])
        .mutable_after_connect(true)
        .build(),
    ParamDef::builder()
        .canonical_name(param_names::PUT_FASTFAIL)
        .value_type(ValueType::Bool)
        // No registry default: unset must resolve to `None` so the dispatch
        // site can fall back to `WrapperPresets::put_get_fastfail_default`
        // (true for Python/JDBC, false for ODBC) instead of a fixed value.
        .sensitive(false)
        .auth(false)
        .description("Controls whether a PUT batch stops at the first failing file (true, fail-fast) or attempts every file and reports failures as ERROR-status rows in the result set (false, collect-all). Defaults to the active wrapper's preset when unset. Mirrors old ODBC's PUT_FASTFAIL connection attribute. Set per-statement via statement_set_options before each execute. Client-only, never forwarded to GS.")
        .scopes(&[
            ParamScope::Connection,
            ParamScope::Session,
            ParamScope::Statement,
        ])
        .mutable_after_connect(true)
        .visible_to(visible_to!(Odbc))
        .build(),
    ParamDef::builder()
        .canonical_name(param_names::PUT_COMPRESS_LEVEL)
        .aliases(aliases![Odbc; "PUT_COMPRESSLV"])
        .value_type(ValueType::Int)
        // No registry default: unset must resolve to `None` so the dispatch
        // site can fall back to `WrapperPresets::put_compress_level_default`.
        .sensitive(false)
        .auth(false)
        .description("Gzip compression level (0–9) used when PUT AUTO_COMPRESS rewrites a file. Unset and out-of-range values use gzip default preset level. Client-only, never forwarded to GS.")
        .scopes(&[ParamScope::Connection])
        .mutable_after_connect(true)
        .visible_to(visible_to!(Odbc))
        .build(),
    ParamDef::builder()
        .canonical_name(param_names::PUT_TEMPDIR)
        .aliases(aliases![Odbc; "PUT_TEMPDIR"])
        .value_type(ValueType::String)
        .sensitive(false)
        .auth(false)
        .description("Directory used for gzip tempfiles created by PUT AUTO_COMPRESS. Unset uses the process temp directory. Nested directories are created. Mirrors old ODBC's PUT_TEMPDIR connection attribute. Client-only, never forwarded to GS.")
        .scopes(&[ParamScope::Connection])
        .mutable_after_connect(true)
        .visible_to(visible_to!(Odbc))
        .build(),
    ParamDef::builder()
        .canonical_name(param_names::GET_FASTFAIL)
        .value_type(ValueType::Bool)
        // See PUT_FASTFAIL above: `None` is load-bearing, not an oversight.
        .sensitive(false)
        .auth(false)
        .description("Controls whether a GET batch stops at the first failing file (true, fail-fast) or attempts every file and reports failures as ERROR-status rows in the result set (false, collect-all). Defaults to the active wrapper's preset when unset. Mirrors old ODBC's GET_FASTFAIL connection attribute. Set per-statement via statement_set_options before each execute. Client-only, never forwarded to GS.")
        .scopes(&[
            ParamScope::Connection,
            ParamScope::Session,
            ParamScope::Statement,
        ])
        .mutable_after_connect(true)
        .visible_to(visible_to!(Odbc))
        .build(),
    // ── Prefetch ───────────────────────────────────────────────────────
    ParamDef::builder()
        .canonical_name(param_names::CLIENT_PREFETCH_THREADS)
        .visible_to(all_except!(NodeJs))
        .value_type(ValueType::Int)
        .sensitive(false)
        .auth(false)
        .description("Number of concurrent chunk prefetch threads for result set downloading")
        .scopes(&[ParamScope::Session])
        .mutable_after_connect(true)
        .send_as_session_parameter(SendAsSessionParameter::Exact)
        .build(),
    ParamDef::builder()
        .canonical_name(param_names::CLIENT_MEMORY_LIMIT)
        .visible_to(all_except!(NodeJs))
        .value_type(ValueType::Int)
        .default(DefaultValue::Int(1536))
        .sensitive(false)
        .auth(false)
        .description("Memory budget in MB for chunk prefetch buffer (0 = unlimited)")
        .scopes(&[ParamScope::Session])
        .mutable_after_connect(true)
        .build(),
    // ── Session keep-alive ─────────────────────────────────────────────
    ParamDef::builder()
        .canonical_name(param_names::CLIENT_SESSION_KEEP_ALIVE)
        .aliases(&[Alias::scoped(Wrapper::NodeJs, "clientSessionKeepAlive")])
        .exclude_canonical_name_for(&[Wrapper::NodeJs])
        .value_type(ValueType::Bool)
        .sensitive(false)
        .auth(false)
        .description("Keep the session alive with periodic heartbeat requests")
        .scopes(&[ParamScope::Session])
        .mutable_after_connect(false)
        .send_as_session_parameter(SendAsSessionParameter::Exact)
        .build(),
    ParamDef::builder()
        .canonical_name(param_names::CLIENT_SESSION_KEEP_ALIVE_HEARTBEAT_FREQUENCY)
        .aliases(&[Alias::scoped(Wrapper::NodeJs, "clientSessionKeepAliveHeartbeatFrequency")])
        .exclude_canonical_name_for(&[Wrapper::NodeJs])
        .value_type(ValueType::Int)
        .sensitive(false)
        .auth(false)
        .description("Heartbeat frequency in seconds (clamped to interval master_token_validity/16..master_token_validity/4)")
        .scopes(&[ParamScope::Session])
        .mutable_after_connect(false)
        .send_as_session_parameter(SendAsSessionParameter::Clamped { min: 900, max: 3600 })
        .build(),
    // ── PUT/GET — S3 regional endpoint ─────────────────────────────────
    //
    // Forces the regional S3 endpoint (`s3.<region>.amazonaws.com[.cn]`) for
    // PUT/GET. Mirrors the OR-with-stage-info-flags semantics that the
    // Python connector, snowflake-jdbc, and libsnowflakeclient all implement.
    //
    // `ENABLE_STAGE_S3_PRIVATELINK_FOR_US_EAST_1` is the server-pushed
    // session-parameter key (read directly by
    // `read_use_s3_regional_url_session_param`, not via the registry).
    // As a connection alias it is the legacy Python kwarg name
    // (`enable_stage_s3_privatelink_for_us_east_1`), so it is Python-scoped;
    // the Python wrapper additionally rewrites it via `_DEPRECATED_REWRITES`.
    ParamDef::builder()
        .canonical_name(param_names::USE_S3_REGIONAL_URL)
        .visible_to(all_except!(NodeJs))
        .aliases(&[Alias::scoped(Wrapper::Python, "ENABLE_STAGE_S3_PRIVATELINK_FOR_US_EAST_1")])
        .value_type(ValueType::Bool)
        .default(DefaultValue::Bool(false))
        .sensitive(false)
        .auth(false)
        .description("Force the S3 regional endpoint for PUT/GET (PrivateLink-to-S3)")
        .scopes(&[ParamScope::Session])
        .mutable_after_connect(true)
        .build(),
    ParamDef::builder()
        .canonical_name(param_names::VALIDATE_DEFAULT_PARAMETERS)
        .visible_to(all_except!(NodeJs))
        .value_type(ValueType::Bool)
        .sensitive(false)
        .auth(false)
        .description("Validate that the default database, schema, and warehouse exist on the server at connect time")
        .scopes(&[ParamScope::Connection])
        .mutable_after_connect(false)
        .send_as_session_parameter(SendAsSessionParameter::Aliased {
            alias: "CLIENT_VALIDATE_DEFAULT_PARAMETERS",
        })
        .build(),
    ParamDef::builder()
        .canonical_name(param_names::USE_CORE_ARROW)
        .value_type(ValueType::Bool)
        .sensitive(false)
        .auth(false)
        .description("Python-only. Use the core Arrow converter for result fetches")
        .scopes(&[ParamScope::Connection])
        .mutable_after_connect(false)
        .send_as_session_parameter(SendAsSessionParameter::Exact)
        .visible_to(visible_to!(Python))
        .build(),
    // ── Proxy ──────────────────────────────────────────────────────────
    ParamDef::builder()
        .canonical_name(param_names::PROXY_HOST)
        .aliases(&[
            Alias::scoped(Wrapper::NodeJs, "proxyHost"),
            Alias::scoped(Wrapper::DotNet, "PROXYHOST"),
        ])
        .exclude_canonical_name_for(&[Wrapper::NodeJs])
        // The legacy ODBC `PROXY` DSN key uses a different *format* (full URL
        // with embedded creds), so it is registered as a distinct canonical
        // param `proxy` rather than aliased here. `build_proxy_config` parses
        // the URL and merges it with the fields below.
        .value_type(ValueType::String)
        .sensitive(false)
        .auth(false)
        .description("Proxy server hostname")
        .scopes(&[ParamScope::Connection])
        .mutable_after_connect(false)
        .build(),
    ParamDef::builder()
        .canonical_name(param_names::PROXY_PORT)
        .aliases(&[
            Alias::scoped(Wrapper::NodeJs, "proxyPort"),
            Alias::scoped(Wrapper::DotNet, "PROXYPORT"),
        ])
        .exclude_canonical_name_for(&[Wrapper::NodeJs])
        .value_type(ValueType::Int)
        .sensitive(false)
        .auth(false)
        .description("Proxy server port")
        .scopes(&[ParamScope::Connection])
        .mutable_after_connect(false)
        .build(),
    ParamDef::builder()
        .canonical_name(param_names::PROXY_SCHEME)
        .aliases(&[Alias::scoped(Wrapper::NodeJs, "proxyProtocol")])
        .exclude_canonical_name_for(&[Wrapper::NodeJs])
        .value_type(ValueType::String)
        .sensitive(false)
        .auth(false)
        .description("Scheme for the hop to the proxy: http (default) or https")
        .scopes(&[ParamScope::Connection])
        .mutable_after_connect(false)
        .build(),
    ParamDef::builder()
        .canonical_name(param_names::PROXY_USER)
        .aliases(&[
            Alias::scoped(Wrapper::NodeJs, "proxyUser"),
            Alias::scoped(Wrapper::DotNet, "PROXYUSER"),
        ])
        .exclude_canonical_name_for(&[Wrapper::NodeJs])
        .value_type(ValueType::String)
        .sensitive(false)
        .auth(false)
        .description("Proxy server username for Basic auth")
        .scopes(&[ParamScope::Connection])
        .mutable_after_connect(false)
        .build(),
    ParamDef::builder()
        .canonical_name(param_names::PROXY_PASSWORD)
        .aliases(&[
            Alias::scoped(Wrapper::NodeJs, "proxyPassword"),
            Alias::scoped(Wrapper::DotNet, "PROXYPASSWORD"),
        ])
        .exclude_canonical_name_for(&[Wrapper::NodeJs])
        .value_type(ValueType::String)
        .sensitive(true)
        .auth(false)
        .description("Proxy server password for Basic auth")
        .scopes(&[ParamScope::Connection])
        .mutable_after_connect(false)
        .build(),
    ParamDef::builder()
        .canonical_name(param_names::NO_PROXY)
        .aliases(&[Alias::scoped(Wrapper::NodeJs, "noProxy")])
        .exclude_canonical_name_for(&[Wrapper::NodeJs])
        // No alias: legacy ODBC's DSN key is `NO_PROXY` (`Snowflake.h`
        // `SF_NO_PROXY_KEY`) and legacy Python's kwarg is `no_proxy`, both of
        // which match the canonical name case-insensitively. The separator-less
        // `NOPROXY` was UD-only leniency and is no longer accepted.
        .value_type(ValueType::String)
        .sensitive(false)
        .auth(false)
        .description("Comma-separated list of hosts to bypass the proxy for")
        .scopes(&[ParamScope::Connection])
        .mutable_after_connect(false)
        .build(),
    // ── Workload Identity Federation (WIF) ────────────────────────────
    ParamDef::builder()
        .canonical_name(param_names::WORKLOAD_IDENTITY_PROVIDER)
        .aliases(&[
            Alias::scoped(Wrapper::Jdbc, "workloadIdentityProvider"),
            Alias::scoped(Wrapper::NodeJs, "workloadIdentityProvider"),
        ])
        .exclude_canonical_name_for(&[Wrapper::NodeJs])
        .value_type(ValueType::String)
        .required(Required::WhenAuthMethod("WORKLOAD_IDENTITY"))
        .sensitive(false)
        .auth(true)
        .description("Cloud provider for WIF attestation (AWS, AZURE, GCP, OIDC)")
        .scopes(&[ParamScope::Connection])
        .mutable_after_connect(false)
        .build(),
    ParamDef::builder()
        .canonical_name(param_names::WORKLOAD_IDENTITY_ENTRA_RESOURCE)
        .aliases(&[
            Alias::scoped(Wrapper::Jdbc, "workloadIdentityEntraResource"),
            Alias::scoped(Wrapper::NodeJs, "workloadIdentityAzureEntraIdResource"),
        ])
        .exclude_canonical_name_for(&[Wrapper::NodeJs])
        .value_type(ValueType::String)
        .sensitive(false)
        .auth(true)
        .description("Azure Entra resource URI for managed-identity token (Azure only; defaults to api://fd3f753b-eed3-462c-b6a7-a4b5bb650aad)")
        .scopes(&[ParamScope::Connection])
        .mutable_after_connect(false)
        .logical_type(LogicalType::Url)
        .build(),
    ParamDef::builder()
        .canonical_name(param_names::WORKLOAD_IDENTITY_AZURE_CLIENT_ID)
        .aliases(&[Alias::scoped(Wrapper::NodeJs, "workloadIdentityAzureClientId")])
        .exclude_canonical_name_for(&[Wrapper::NodeJs])
        .value_type(ValueType::String)
        .sensitive(false)
        .auth(true)
        .description("Azure user-assigned managed-identity client id (Azure only; falls back to MANAGED_IDENTITY_CLIENT_ID, then AZURE_CLIENT_ID)")
        .scopes(&[ParamScope::Connection])
        .mutable_after_connect(false)
        .visible_to(visible_to!(NodeJs))
        .build(),
    ParamDef::builder()
        .canonical_name(param_names::WORKLOAD_IDENTITY_IMPERSONATION_PATH)
        .aliases(&[
            Alias::scoped(Wrapper::Jdbc, "workloadIdentityImpersonationPath"),
            Alias::scoped(Wrapper::NodeJs, "workloadIdentityImpersonationPath"),
            Alias::scoped(Wrapper::DotNet, "workload_impersonation_path"),
        ])
        .exclude_canonical_name_for(&[Wrapper::NodeJs])
        .value_type(ValueType::String)
        .sensitive(false)
        .auth(true)
        .description("Comma-separated impersonation chain for WIF (AWS role ARNs or GCP service account emails)")
        .scopes(&[ParamScope::Connection])
        .mutable_after_connect(false)
        .build(),
    ParamDef::builder()
        .canonical_name(param_names::WORKLOAD_IDENTITY_AWS_USE_OUTBOUND_TOKEN)
        .aliases(&[
            Alias::scoped(Wrapper::Jdbc, "workloadIdentityAwsUseOutboundToken"),
            Alias::scoped(Wrapper::NodeJs, "workloadIdentityAwsUseOutboundToken"),
        ])
        .exclude_canonical_name_for(&[Wrapper::NodeJs])
        .value_type(ValueType::Bool)
        .default(DefaultValue::Bool(false))
        .sensitive(false)
        .auth(true)
        .description("Use outbound STS GetWebIdentityToken for AWS WIF (default: pre-signed GetCallerIdentity)")
        .scopes(&[ParamScope::Connection])
        .mutable_after_connect(false)
        .build(),
    ParamDef::builder()
        .canonical_name(param_names::WIF_HOST)
        .aliases(&[
            Alias::scoped(Wrapper::Jdbc, "wifHost"),
            Alias::scoped(Wrapper::Jdbc, "workloadIdentityHost"),
            Alias::scoped(Wrapper::Jdbc, "workload_identity_host"),
            Alias::scoped(Wrapper::Python, "workload_identity_host"),
            Alias::scoped(Wrapper::DotNet, "workload_identity_host"),
            Alias::scoped(Wrapper::NodeJs, "wifHost"),
            Alias::scoped(Wrapper::NodeJs, "workloadIdentityHost"),
        ])
        .exclude_canonical_name_for(&[Wrapper::NodeJs])
        .value_type(ValueType::String)
        .sensitive(false)
        .auth(true)
        .description("AWS STS hostname for Workload Identity Federation. Unset keeps the regional default")
        .scopes(&[ParamScope::Connection])
        .mutable_after_connect(false)
        .build(),
    // Legacy ODBC PROXY URL form (parsed and merged with the fields above).
    ParamDef::builder()
        .canonical_name(param_names::PROXY)
        .value_type(ValueType::String)
        .sensitive(true)
        .auth(false)
        .description("Proxy URL ([scheme://][user:pass@]host[:port]); legacy ODBC `PROXY` form")
        .scopes(&[ParamScope::Connection])
        .mutable_after_connect(false)
        .logical_type(LogicalType::Url)
        .build(),
    ParamDef::builder()
        .canonical_name(param_names::USE_PROXY_ENV)
        // Legacy ODBC DSN `ProxyWithEnv` (`Snowflake.h`), uppercased by the
        // connection-string parser.
        .aliases(&[
            Alias::scoped(Wrapper::Odbc, "PROXYWITHENV"),
            Alias::scoped(Wrapper::NodeJs, "useEnvProxy"),
        ])
        .exclude_canonical_name_for(&[Wrapper::NodeJs])
        .value_type(ValueType::Bool)
        // No registry default: unset must stay absent so connection init can
        // apply `WrapperPresets::use_proxy_env_default`. A stored false would
        // fill the resolved settings before that preset runs, and a Python
        // field default of true would be sent as an explicit option and
        // outrank a connection profile.
        .sensitive(false)
        .auth(false)
        .description(
            "Honour HTTP_PROXY/HTTPS_PROXY/NO_PROXY env vars when no explicit proxy is set. \
             Unset uses the wrapper preset (true for Python and Node.js, false otherwise)",
        )
        .scopes(&[ParamScope::Connection])
        .mutable_after_connect(false)
        .build(),
    ParamDef::builder()
        .canonical_name(param_names::ALLOW_EMPTY_PROXY)
        .visible_to(all_except!(NodeJs))
        // Legacy ODBC DSN `AllowEmptyProxy` (`Snowflake.h`), uppercased by the
        // connection-string parser. ODBC-only: no legacy Python equivalent.
        .aliases(&[Alias::scoped(Wrapper::Odbc, "ALLOWEMPTYPROXY")])
        .value_type(ValueType::Bool)
        .default(DefaultValue::Bool(true))
        .sensitive(false)
        .auth(false)
        .description("Empty PROXY value explicitly disables proxy (overrides env)")
        .scopes(&[ParamScope::Connection])
        .mutable_after_connect(false)
        .build(),
    ParamDef::builder()
        .canonical_name(param_names::USE_CURRENT_CATALOG)
        .visible_to(all_except!(NodeJs))
        // Legacy ODBC DSN `UseCurrentCatalog` (`Snowflake.h`), uppercased by
        // the connection-string parser. ODBC-only: JDBC/Python/Node have no
        // equivalent client property.
        .aliases(&[Alias::scoped(Wrapper::Odbc, "USECURRENTCATALOG")])
        .value_type(ValueType::Bool)
        .default(DefaultValue::Bool(false))
        .sensitive(false)
        .auth(false)
        .description(
            "When true, a NULL CatalogName on catalog functions is the current \
             database. When false (default), the catalog is unconstrained unless \
             CLIENT_METADATA_REQUEST_USE_CONNECTION_CTX fills it",
        )
        .scopes(&[ParamScope::Connection])
        .mutable_after_connect(false)
        .build(),
    ParamDef::builder()
        .canonical_name(param_names::MAP_TO_LONG_VARCHAR)
        .aliases(aliases![Odbc; "MAPTOLONGVARCHAR"])
        .value_type(ValueType::Int)
        .default(DefaultValue::Int(-1))
        .sensitive(false)
        .auth(false)
        .description(
            "When 0 or greater, CHAR and VARCHAR columns whose COLUMN_SIZE is \
             greater than this threshold are reported as SQL_LONGVARCHAR. \
             Unset, negative, and unparsable values keep SQL_VARCHAR. \
             Metadata-only; fetched values and COLUMN_SIZE are unchanged. \
             Client-only, never forwarded to GS.",
        )
        .scopes(&[ParamScope::Connection])
        .mutable_after_connect(false)
        .visible_to(visible_to!(Odbc))
        .build(),
    ParamDef::builder()
        .canonical_name(param_names::DEFAULT_VARCHAR_SIZE)
        .aliases(aliases![Odbc; "DEFAULTVARCHARSIZE"])
        .value_type(ValueType::Int)
        .default(DefaultValue::Int(-1))
        .sensitive(false)
        .auth(false)
        .description(
            "When 0 or greater, TEXT columns whose reported length is the session \
             VARCHAR max or 16 MiB are rewritten to this COLUMN_SIZE before \
             MapToLongVarchar. Unset, negative, and unparsable values keep the \
             session max. Metadata-only; fetched values are unchanged. \
             Client-only, never forwarded to GS.",
        )
        .scopes(&[ParamScope::Connection])
        .mutable_after_connect(false)
        .visible_to(visible_to!(Odbc))
        .build(),
    ParamDef::builder()
        .canonical_name(param_names::DEFAULT_BINARY_SIZE)
        .aliases(aliases![Odbc; "DEFAULTBINARYSIZE"])
        .value_type(ValueType::Int)
        .default(DefaultValue::Int(-1))
        .sensitive(false)
        .auth(false)
        .description(
            "When 0 or greater, BINARY columns whose reported length is half the \
             session VARCHAR max or 8 MiB are rewritten to this COLUMN_SIZE. \
             Unset, negative, and unparsable values keep half the session max. \
             Metadata-only; fetched values are unchanged. \
             Client-only, never forwarded to GS.",
        )
        .scopes(&[ParamScope::Connection])
        .mutable_after_connect(false)
        .visible_to(visible_to!(Odbc))
        .build(),
    ParamDef::builder()
        .canonical_name(param_names::ENABLE_CONNECTION_DIAG)
        .visible_to(all_except!(NodeJs))
        .value_type(ValueType::Bool)
        // No registry default: the consumer uses `.unwrap_or(false)`.  Omitting
        // the default keeps the Python dataclass field at `None` so that a
        // TOML profile setting `enable_connection_diag = true` is not silently
        // overridden by a Python-side `False` default passed as an explicit
        // Layer-1 option.
        .sensitive(false)
        .auth(false)
        .description("Run connectivity diagnostics during connect and write a report")
        .scopes(&[ParamScope::Connection])
        .mutable_after_connect(false)
        .build(),
    ParamDef::builder()
        .canonical_name(param_names::CONNECTION_DIAG_LOG_PATH)
        .visible_to(all_except!(NodeJs))
        .value_type(ValueType::String)
        .sensitive(false)
        .auth(false)
        .description("Directory where the diagnostic report file is written (defaults to system tmpdir)")
        .scopes(&[ParamScope::Connection])
        .mutable_after_connect(false)
        .build(),
    ParamDef::builder()
        .canonical_name(param_names::CONNECTION_DIAG_ALLOWLIST_PATH)
        .visible_to(all_except!(NodeJs))
        .value_type(ValueType::String)
        .sensitive(false)
        .auth(false)
        .description("Path to a pre-fetched allowlist.json; if absent the driver fetches it via system$allowlist()")
        .scopes(&[ParamScope::Connection])
        .mutable_after_connect(false)
        .build(),
    // ── ODBC keywords the driver accepts and does not apply ───────────
    ignored_odbc_param(param_names::DSN),
    ignored_odbc_param(param_names::DRIVER),
    ignored_odbc_param(param_names::FILEDSN),
    ignored_odbc_param(param_names::SAVEFILE),
    ignored_odbc_param(param_names::DESCRIPTION),
    ignored_odbc_param(param_names::LOCALE),
    ignored_odbc_param(param_names::SETUP),
    ignored_odbc_param(param_names::DRIVER_ODBC_VER),
    ignored_odbc_param(param_names::API_LEVEL),
    ignored_odbc_param(param_names::SQL_LEVEL),
    ignored_odbc_param(param_names::CONNECT_FUNCTIONS),
    ignored_odbc_param(param_names::CPTIMEOUT),
    // ── Deprecated ODBC connection-string keys ────────────────────────
    odbc_deprecated(
        param_names::TRANSLATE,
        aliases![],
        "Legacy Simba TRANSLATE key. The driver accepts the key and does not apply it",
        Deprecation::Ignored {
            guidance: "Character-set translation DLLs are not supported; this connection-string key is not applied.",
        },
    ),
    odbc_deprecated(
        param_names::LOG_LEVEL,
        aliases![Odbc; "LogLevel"],
        "Legacy connection-string LogLevel. The driver accepts the key and does not apply it; file logging is configured in sf.odbc.ini",
        Deprecation::Ignored {
            guidance: "Set LogLevel in sf.odbc.ini to configure driver log verbosity.",
        },
    ),
    odbc_deprecated(
        param_names::LOG_PATH,
        aliases![Odbc; "LogPath"],
        "Legacy connection-string LogPath. The driver accepts the key and does not apply it; file logging is configured in sf.odbc.ini",
        Deprecation::Ignored {
            guidance: "Set LogPath in sf.odbc.ini to choose the driver log directory.",
        },
    ),
    odbc_deprecated(
        param_names::LOG_FILE_SIZE,
        aliases![Odbc; "LogFileSize"],
        "Legacy connection-string LogFileSize. The driver accepts the key and does not apply it; file logging is configured in sf.odbc.ini",
        Deprecation::Ignored {
            guidance: "Set LogMaxSize in sf.odbc.ini to cap the driver log file size.",
        },
    ),
    odbc_deprecated(
        param_names::LOG_FILE_COUNT,
        aliases![Odbc; "LogFileCount"],
        "Legacy connection-string LogFileCount. The driver accepts the key and does not apply it; file logging is configured in sf.odbc.ini",
        Deprecation::Ignored {
            guidance: "Set LogMaxCount in sf.odbc.ini to cap how many rotated driver log files are kept.",
        },
    ),
    odbc_deprecated(
        param_names::CURL_VERBOSE_MODE,
        aliases![Odbc; "CURLVerboseMode"],
        "Legacy curl verbose-mode switch. The driver accepts the key and does not apply it",
        Deprecation::Ignored {
            guidance: "Set LogLevel=DEBUG in sf.odbc.ini for verbose request logging.",
        },
    ),
    odbc_deprecated(
        param_names::ENABLE_PID_LOG_FILE_NAMES,
        aliases![Odbc; "EnablePidLogFileNames"],
        "Legacy PID log-file-name switch. The driver accepts the key and does not apply it",
        Deprecation::Ignored {
            guidance: "Set LogFile in sf.odbc.ini to name the driver log file.",
        },
    ),
    odbc_deprecated(
        param_names::CLIENT_CONFIG_FILE,
        aliases![],
        "Legacy sf_client_config.json path. The driver accepts the key and does not apply it",
        Deprecation::Ignored {
            guidance: "Configure driver logging in sf.odbc.ini; sf_client_config.json is not read.",
        },
    ),
    odbc_deprecated(
        param_names::TRACING,
        aliases![],
        "Legacy 3.x per-DSN trace level (0-6). The driver accepts the key and does not apply it; file logging is configured in sf.odbc.ini",
        Deprecation::Ignored {
            guidance: "Set LogLevel in sf.odbc.ini to configure driver log verbosity.",
        },
    ),
    // ── Deprecated ODBC test-only connection-string knobs ─────────────
    odbc_deprecated(
        param_names::INJECT_CURL_TIMEOUT,
        aliases![],
        "Legacy test-only curl timeout injector. The driver accepts the key and does not apply it",
        Deprecation::Ignored {
            guidance: ODBC_TEST_ONLY_KNOB_REMOVED_GUIDANCE,
        },
    ),
    odbc_deprecated(
        param_names::INJECT_INCIDENT1,
        aliases![],
        "Legacy test-only incident injector. The driver accepts the key and does not apply it",
        Deprecation::Ignored {
            guidance: ODBC_TEST_ONLY_KNOB_REMOVED_GUIDANCE,
        },
    ),
    odbc_deprecated(
        param_names::CURL_NO_IDLE_CHECK,
        aliases![],
        "Legacy test-only curl idle-check skip. The driver accepts the key and does not apply it",
        Deprecation::Ignored {
            guidance: ODBC_TEST_ONLY_KNOB_REMOVED_GUIDANCE,
        },
    ),
    odbc_deprecated(
        param_names::DISABLE_STAGE_BIND_FALLBACK,
        aliases![Odbc; "DisableStageBindFallback"],
        "Legacy test-only stage-bind fallback switch. The driver accepts the key and does not apply it",
        Deprecation::Ignored {
            guidance: ODBC_TEST_ONLY_KNOB_REMOVED_GUIDANCE,
        },
    ),
    odbc_deprecated(
        param_names::STAGE_BIND_MAX_FILE_SIZE,
        aliases![Odbc; "StageBindMaxFileSize"],
        "Legacy test-only stage-bind max file size. The driver accepts the key and does not apply it",
        Deprecation::Ignored {
            guidance: ODBC_TEST_ONLY_KNOB_REMOVED_GUIDANCE,
        },
    ),
    odbc_deprecated(
        param_names::STAGE_BIND_THRESHOLD,
        aliases![Odbc; "StageBindThreshold"],
        "Legacy test-only stage-bind threshold. The driver accepts the key and does not apply it",
        Deprecation::Ignored {
            guidance: ODBC_TEST_ONLY_KNOB_REMOVED_GUIDANCE,
        },
    ),
    // ── Deprecated ODBC CRL keys ──────────────────────────────────────
    odbc_deprecated(
        param_names::CRL_CHECK,
        aliases![],
        "Legacy 3.x CRL enable switch. The driver accepts the key and does not apply it",
        Deprecation::Ignored {
            guidance: ODBC_CRL_MODE_GUIDANCE,
        },
    ),
    odbc_deprecated(
        param_names::CRL_ADVISORY,
        aliases![],
        "Legacy 3.x CRL advisory switch. The driver accepts the key and does not apply it",
        Deprecation::Ignored {
            guidance: ODBC_CRL_MODE_GUIDANCE,
        },
    ),
    // ── Deprecated ODBC OCSP keys (revocation is CRL) ─────────────────
    odbc_deprecated(
        param_names::DISABLE_OCSP_CHECK,
        aliases![Odbc; "DisableOCSPCheck"],
        "Legacy OCSP disable switch. The driver accepts the key and does not apply it; certificate revocation uses CRL",
        Deprecation::Ignored {
            guidance: "Set CRL_MODE=DISABLED to skip revocation checks.",
        },
    ),
    odbc_deprecated(
        param_names::OCSP_FAIL_OPEN,
        aliases![],
        "Legacy OCSP fail-open switch. The driver accepts the key and does not apply it; certificate revocation uses CRL",
        Deprecation::Ignored {
            guidance: ODBC_CRL_MODE_GUIDANCE,
        },
    ),
];

const ODBC_TEST_ONLY_KNOB_REMOVED_GUIDANCE: &str =
    "There is no replacement; remove this key from the connection string.";

const ODBC_CRL_MODE_GUIDANCE: &str =
    "Set CRL_MODE=ADVISORY for fail-open revocation checking or CRL_MODE=ENABLED for fail-close.";

const fn ignored_odbc_param(canonical: ParamKey) -> ParamDef {
    ParamDef::builder()
        .canonical_name(canonical)
        .value_type(ValueType::String)
        .sensitive(false)
        .auth(false)
        .description("ODBC keyword the driver accepts and does not apply.")
        .scopes(&[ParamScope::Connection])
        .mutable_after_connect(false)
        .ignored(true)
        .visible_to(visible_to!(Odbc))
        .build()
}

const fn odbc_deprecated(
    canonical: ParamKey,
    aliases: &'static [Alias],
    description: &'static str,
    deprecated: Deprecation,
) -> ParamDef {
    ParamDef::builder()
        .canonical_name(canonical)
        .aliases(aliases)
        .value_type(ValueType::String)
        .sensitive(false)
        .auth(false)
        .description(description)
        .deprecated(deprecated)
        .scopes(&[ParamScope::Connection])
        .mutable_after_connect(false)
        .ignored(true)
        .visible_to(visible_to!(Odbc))
        .build()
}

/// The registry singleton. Built once at startup, immutable thereafter.
pub struct ParamRegistry {
    params: &'static [ParamDef],
    /// Case-insensitive map: lowercased [`VisibleTo::All`] canonical + global
    /// alias → index into `params`.
    alias_index: HashMap<String, usize>,
    /// Case-insensitive map: (wrapper, lowercased scoped alias or restricted
    /// canonical) → index into `params` and, for an alias, its unit.
    /// Restricted canonicals map to `None`.
    wrapper_alias_index: HashMap<(Wrapper, String), (usize, Option<AliasUnit>)>,
    toml_alias_index: HashMap<(Wrapper, String), (usize, AliasUnit)>,
    /// Lowercased canonical names of every registered parameter, including
    /// wrapper-restricted ones. Backs [`Self::is_known`].
    canonicals: HashSet<String>,
}

impl ParamRegistry {
    fn new(params: &'static [ParamDef]) -> Self {
        let mut alias_index = HashMap::new();
        let mut wrapper_alias_index = HashMap::new();
        let mut toml_alias_index = HashMap::new();
        let mut canonicals = HashSet::new();
        for (i, param) in params.iter().enumerate() {
            let canonical = param.canonical_name.as_str().to_ascii_lowercase();
            canonicals.insert(canonical.clone());
            match param.visible_to {
                VisibleTo::All | VisibleTo::AllExcept(_) => {
                    alias_index.insert(canonical, i);
                }
                VisibleTo::Only(wrappers) => {
                    for wrapper in wrappers {
                        wrapper_alias_index.insert((*wrapper, canonical.clone()), (i, None));
                    }
                }
            }
            for alias in param.aliases {
                if alias.toml_only {
                    if let Some(wrapper) = alias.wrapper {
                        toml_alias_index.insert((wrapper, alias.name.to_owned()), (i, alias.unit));
                    }
                    continue;
                }
                let key = alias.name.to_ascii_lowercase();
                match alias.wrapper {
                    None => {
                        alias_index.insert(key, i);
                    }
                    Some(wrapper) => {
                        wrapper_alias_index.insert((wrapper, key), (i, Some(alias.unit)));
                    }
                }
            }
        }
        Self {
            params,
            alias_index,
            wrapper_alias_index,
            toml_alias_index,
            canonicals,
        }
    }

    /// Resolve a globally visible canonical name or global alias to its
    /// `ParamDef`.
    ///
    /// Accepts any type that can be viewed as a string — `ParamKey`, `&str`,
    /// or `String` — so callers with a typed key can pass it directly without
    /// calling `.as_str()`.  Lookup is case-insensitive. Scoped aliases and
    /// [`VisibleTo::Only`] canonicals are not visible here; use
    /// [`Self::resolve_for`].
    pub fn resolve(&self, key: impl AsRef<str>) -> Option<&ParamDef> {
        self.alias_index
            .get(&key.as_ref().to_ascii_lowercase())
            .map(|&i| &self.params[i])
    }

    /// Resolve a setting key supplied by `wrapper` (session and statement
    /// parameters, parameter reads). Wrapper-scoped alias wins; else fall back
    /// to global [`Self::resolve`] for parameters visible to `wrapper`.
    /// Case-insensitive.
    pub fn resolve_for(&self, wrapper: Wrapper, key: impl AsRef<str>) -> Option<&ParamDef> {
        let k = key.as_ref().to_ascii_lowercase();
        if let Some(&(i, _)) = self.wrapper_alias_index.get(&(wrapper, k)) {
            return Some(&self.params[i]);
        }
        self.resolve(key).filter(|def| def.is_visible_to(wrapper))
    }

    /// Resolve a connection option supplied by `wrapper`.
    ///
    /// Resolves as [`Self::resolve_for`], except that a canonical name does not
    /// resolve when the parameter excludes it via
    /// [`ParamDef::exclude_canonical_name_for`]. Case-insensitive.
    pub fn resolve_connection_option_for(
        &self,
        wrapper: Wrapper,
        key: impl AsRef<str>,
    ) -> Option<ResolvedOption<'_>> {
        let k = key.as_ref().to_ascii_lowercase();
        if let Some(&(i, Some(unit))) = self.wrapper_alias_index.get(&(wrapper, k)) {
            return Some(ResolvedOption {
                def: &self.params[i],
                unit,
            });
        }
        let def = self.resolve_for(wrapper, key)?;
        if def.excludes_canonical_name_for(wrapper) {
            return None;
        }
        Some(ResolvedOption {
            def,
            unit: AliasUnit::Native,
        })
    }

    pub fn normalize_nodejs_option_key<'a>(&self, key: &'a str) -> Cow<'a, str> {
        if let Some(&(i, _)) = self
            .toml_alias_index
            .get(&(Wrapper::NodeJs, key.to_owned()))
        {
            if let Some(alias) = self.params[i]
                .aliases
                .iter()
                .find(|a| a.wrapper == Some(Wrapper::NodeJs) && !a.toml_only)
            {
                return Cow::Borrowed(alias.name);
            }
            return Cow::Borrowed(self.params[i].canonical_name.as_str());
        }
        let camel = nodejs_toml_key_to_camel(key);
        if matches!(camel, Cow::Borrowed(_)) {
            return camel;
        }
        if let Some(resolved) = self.resolve_connection_option_for(Wrapper::NodeJs, &camel)
            && let Some(alias) = resolved.def.aliases.iter().find(|a| {
                a.wrapper == Some(Wrapper::NodeJs)
                    && !a.toml_only
                    && a.name.eq_ignore_ascii_case(&camel)
            })
        {
            return Cow::Borrowed(alias.name);
        }
        camel
    }

    pub fn resolve_toml_option_for(
        &self,
        wrapper: Wrapper,
        key: impl AsRef<str>,
    ) -> Option<ResolvedOption<'_>> {
        let key = key.as_ref();
        match wrapper.toml_key_style() {
            TomlKeyStyle::PythonKwargs => {
                self.resolve_for(Wrapper::Python, key)
                    .map(|def| ResolvedOption {
                        def,
                        unit: AliasUnit::Native,
                    })
            }
            TomlKeyStyle::NodeJsNormalized => {
                let normalized = self.normalize_nodejs_option_key(key);
                self.resolve_connection_option_for(wrapper, normalized)
            }
        }
    }

    /// Canonical name for a key under wrapper-scoped resolution.
    pub fn canonical_name_for(&self, wrapper: Wrapper, key: impl AsRef<str>) -> Option<ParamKey> {
        self.resolve_for(wrapper, key).map(|d| d.canonical_name)
    }

    /// Canonical name for a globally-resolvable key (no wrapper context).
    pub fn canonical_name(&self, key: impl AsRef<str>) -> Option<ParamKey> {
        self.resolve(key).map(|d| d.canonical_name)
    }

    /// Whether the parameter resolved by a global lookup is marked sensitive.
    pub fn is_sensitive(&self, key: impl AsRef<str>) -> bool {
        self.resolve(key).is_some_and(|d| d.sensitive)
    }

    /// Whether the parameter is marked sensitive under wrapper-scoped
    /// resolution. Wrappers redacting raw wire spellings (ODBC `PWD`,
    /// `PRIV_KEY_FILE_PWD`) need this: those aliases are scoped and so are
    /// invisible to the global [`Self::is_sensitive`].
    pub fn is_sensitive_for(&self, wrapper: Wrapper, key: impl AsRef<str>) -> bool {
        self.resolve_for(wrapper, key).is_some_and(|d| d.sensitive)
    }

    /// The [`LogicalType`] of the parameter resolved under wrapper-scoped
    /// resolution. Unknown keys return [`LogicalType::Unspecified`].
    pub fn logical_type_for(&self, wrapper: Wrapper, key: impl AsRef<str>) -> LogicalType {
        self.resolve_for(wrapper, key)
            .map(|d| d.logical_type)
            .unwrap_or(LogicalType::Unspecified)
    }

    /// Whether the parameter resolved under wrapper-scoped resolution
    /// participates in authentication (see [`ParamDef::auth`]). Wrappers use
    /// this to classify auth-time failures — e.g. the ODBC SQLSTATE mapper
    /// treats an invalid/missing value for an auth parameter as `28000`. The
    /// `key` may be a canonical name or a wrapper alias (both the raw wire
    /// spelling and the canonical name core echoes back resolve). Unknown keys
    /// are not auth (`false`). Case-insensitive.
    pub fn is_auth_for(&self, wrapper: Wrapper, key: impl AsRef<str>) -> bool {
        self.resolve_for(wrapper, key).is_some_and(|d| d.auth)
    }

    /// Return all registered parameter definitions.
    pub fn all_params(&self) -> &[ParamDef] {
        self.params
    }

    /// Whether `key` is a registered canonical name (case-insensitive).
    ///
    /// Wrapper-restricted canonicals are known: core validation sees them
    /// after a wrapper has already forwarded the canonical key.
    /// Wrapper-scoped wire spellings (`SERVER`) are not known without
    /// wrapper context.
    pub fn is_known(&self, key: impl AsRef<str>) -> bool {
        self.canonicals.contains(&key.as_ref().to_ascii_lowercase())
    }
}

fn nodejs_toml_key_to_camel(key: &str) -> Cow<'_, str> {
    if !key.contains('_') || key.chars().any(char::is_uppercase) {
        return Cow::Borrowed(key);
    }
    let mut camel = String::with_capacity(key.len());
    let mut chars = key.chars().peekable();
    while let Some(c) = chars.next() {
        match chars.peek() {
            Some(&next) if c == '_' && next.is_ascii_lowercase() => {
                camel.push(next.to_ascii_uppercase());
                chars.next();
            }
            _ => camel.push(c),
        }
    }
    Cow::Owned(camel)
}

static REGISTRY: LazyLock<ParamRegistry> = LazyLock::new(|| ParamRegistry::new(PARAM_DEFS));

/// Global registry accessor.
pub fn registry() -> &'static ParamRegistry {
    &REGISTRY
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn canonical_names_resolve_for_every_wrapper() {
        // SCREAMING_SNAKE spellings that match a VisibleTo::All canonical name
        // case-insensitively must resolve for every wrapper (and globally),
        // regardless of alias scoping — they are not aliases at all.
        let r = registry();
        let canonical_cases: &[(&str, ParamKey)] = &[
            ("HOST", param_names::HOST),
            ("PORT", param_names::PORT),
            ("PROTOCOL", param_names::PROTOCOL),
            ("ACCOUNT", param_names::ACCOUNT),
            ("DATABASE", param_names::DATABASE),
            ("SCHEMA", param_names::SCHEMA),
            ("WAREHOUSE", param_names::WAREHOUSE),
            ("ROLE", param_names::ROLE),
            ("AUTHENTICATOR", param_names::AUTHENTICATOR),
            ("TOKEN", param_names::TOKEN),
            ("JWT_TIMEOUT", param_names::JWT_TIMEOUT),
            ("TOKEN_FILE_PATH", param_names::TOKEN_FILE_PATH),
            ("PASSCODE", param_names::PASSCODE),
            ("OAUTH_CLIENT_ID", param_names::OAUTH_CLIENT_ID),
            ("OAUTH_CLIENT_SECRET", param_names::OAUTH_CLIENT_SECRET),
            (
                "OAUTH_AUTHORIZATION_URL",
                param_names::OAUTH_AUTHORIZATION_URL,
            ),
            (
                "OAUTH_TOKEN_REQUEST_URL",
                param_names::OAUTH_TOKEN_REQUEST_URL,
            ),
            ("OAUTH_REDIRECT_URI", param_names::OAUTH_REDIRECT_URI),
            ("OAUTH_SCOPE", param_names::OAUTH_SCOPE),
            (
                "OAUTH_ENABLE_SINGLE_USE_REFRESH_TOKENS",
                param_names::OAUTH_ENABLE_SINGLE_USE_REFRESH_TOKENS,
            ),
            ("TLS_SKIP_VERIFY", param_names::TLS_SKIP_VERIFY),
            ("PROXY_HOST", param_names::PROXY_HOST),
            ("PROXY_PORT", param_names::PROXY_PORT),
            ("PROXY_SCHEME", param_names::PROXY_SCHEME),
            ("PROXY_USER", param_names::PROXY_USER),
            ("PROXY_PASSWORD", param_names::PROXY_PASSWORD),
            ("NO_PROXY", param_names::NO_PROXY),
            ("PROXY", param_names::PROXY),
            ("USE_PROXY_ENV", param_names::USE_PROXY_ENV),
            ("ALLOW_EMPTY_PROXY", param_names::ALLOW_EMPTY_PROXY),
            (
                "WORKLOAD_IDENTITY_PROVIDER",
                param_names::WORKLOAD_IDENTITY_PROVIDER,
            ),
            (
                "WORKLOAD_IDENTITY_ENTRA_RESOURCE",
                param_names::WORKLOAD_IDENTITY_ENTRA_RESOURCE,
            ),
            (
                "WORKLOAD_IDENTITY_IMPERSONATION_PATH",
                param_names::WORKLOAD_IDENTITY_IMPERSONATION_PATH,
            ),
            (
                "WORKLOAD_IDENTITY_AWS_USE_OUTBOUND_TOKEN",
                param_names::WORKLOAD_IDENTITY_AWS_USE_OUTBOUND_TOKEN,
            ),
        ];
        for (name, expected_canonical) in canonical_cases {
            let def = r
                .resolve(expected_canonical)
                .unwrap_or_else(|| panic!("{expected_canonical:?} should resolve globally"));
            assert!(
                !matches!(def.visible_to, VisibleTo::Only(_)),
                "{expected_canonical:?} is listed as resolving for ODBC, JDBC and Python"
            );
            for wrapper in [Wrapper::Odbc, Wrapper::Jdbc, Wrapper::Python] {
                let def = r
                    .resolve_for(wrapper, name)
                    .unwrap_or_else(|| panic!("{name:?} should resolve for {wrapper:?}"));
                assert_eq!(def.canonical_name, *expected_canonical);
            }
            assert!(
                r.resolve(name).is_some(),
                "canonical spelling {name:?} must also resolve globally"
            );
        }
    }

    #[test]
    fn is_sensitive_for_sees_wrapper_scoped_secret_aliases() {
        let r = registry();
        for scoped_secret in [
            "PWD",
            "PRIV_KEY_FILE_PWD",
            "PRIV_KEY_PWD",
            "PRIV_KEY_BASE64",
        ] {
            assert!(
                r.is_sensitive_for(Wrapper::Odbc, scoped_secret),
                "{scoped_secret:?} must be sensitive under the ODBC flavor"
            );
            assert!(
                !r.is_sensitive(scoped_secret),
                "{scoped_secret:?} is an Odbc-scoped alias and must not resolve globally"
            );
        }
        for not_secret in ["SERVER", "user", "totally_unknown_key"] {
            assert!(
                !r.is_sensitive_for(Wrapper::Odbc, not_secret),
                "{not_secret:?} must not be classified sensitive"
            );
        }
    }

    #[test]
    fn scoped_aliases_resolve_only_for_owning_wrappers() {
        use Wrapper::{DotNet, Jdbc, NodeJs, Odbc, Python};
        // Each wire alias resolves for exactly the wrappers whose old driver
        // accepted that spelling — UD is no more lenient than the driver it
        // replaces:
        //   * legacy ODBC DSN keys (`Snowflake.h`) -> Odbc, plus UD-ODBC's own
        //     `CRL_MODE`/`CRL_ENABLED`.
        //   * JDBC `SFSessionProperty` keys -> Jdbc, both camelCase and the
        //     lowercase-underscore key-pair properties.
        //   * legacy snowflake-connector-python kwargs (`DEFAULT_CONFIGURATION`,
        //     which are also the TOML-profile spellings `config_manager` resolves
        //     under the Python flavor) -> Python.
        let r = registry();
        let scoped_cases: &[(&str, ParamKey, &[Wrapper])] = &[
            // Legacy ODBC DSN keys. None of these are Python kwargs or JDBC
            // properties, so no other wrapper may resolve them.
            ("SERVER", param_names::HOST, &[Odbc]),
            ("UID", param_names::USER, &[Odbc]),
            ("PWD", param_names::PASSWORD, &[Odbc]),
            ("PROXYWITHENV", param_names::USE_PROXY_ENV, &[Odbc]),
            ("ALLOWEMPTYPROXY", param_names::ALLOW_EMPTY_PROXY, &[Odbc]),
            (
                "USECURRENTCATALOG",
                param_names::USE_CURRENT_CATALOG,
                &[Odbc],
            ),
            (
                "MAPTOLONGVARCHAR",
                param_names::MAP_TO_LONG_VARCHAR,
                &[Odbc],
            ),
            (
                "DEFAULTVARCHARSIZE",
                param_names::DEFAULT_VARCHAR_SIZE,
                &[Odbc],
            ),
            (
                "DEFAULTBINARYSIZE",
                param_names::DEFAULT_BINARY_SIZE,
                &[Odbc],
            ),
            ("PRIV_KEY_FILE", param_names::PRIVATE_KEY_FILE, &[Odbc]),
            ("PRIV_KEY_BASE64", param_names::PRIVATE_KEY, &[Odbc]),
            (
                "PRIV_KEY_FILE_PWD",
                param_names::PRIVATE_KEY_PASSWORD,
                &[Odbc],
            ),
            ("PRIV_KEY_PWD", param_names::PRIVATE_KEY_PASSWORD, &[Odbc]),
            // JDBC key-pair properties (`SFSessionProperty`); legacy ODBC used
            // the `PRIV_KEY_*` spellings above, never these.
            ("PRIVATE_KEY_BASE64", param_names::PRIVATE_KEY, &[Jdbc]),
            // Also the legacy dotnet `SFSessionProperty` key.
            (
                "PRIVATE_KEY_PWD",
                param_names::PRIVATE_KEY_PASSWORD,
                &[Jdbc, DotNet],
            ),
            ("PROXYHOST", param_names::PROXY_HOST, &[NodeJs, DotNet]),
            ("PROXYPORT", param_names::PROXY_PORT, &[NodeJs, DotNet]),
            ("PROXYUSER", param_names::PROXY_USER, &[NodeJs, DotNet]),
            (
                "PROXYPASSWORD",
                param_names::PROXY_PASSWORD,
                &[NodeJs, DotNet],
            ),
            (
                "CERTREVOCATIONCHECKMODE",
                param_names::CRL_CHECK_MODE,
                &[NodeJs, DotNet],
            ),
            (
                "ENABLECRLDISKCACHING",
                param_names::CRL_ENABLE_DISK_CACHING,
                &[DotNet],
            ),
            (
                "ENABLECRLINMEMORYCACHING",
                param_names::CRL_ENABLE_MEMORY_CACHING,
                &[DotNet],
            ),
            (
                "ALLOWCERTIFICATESWITHOUTCRLURL",
                param_names::CRL_ALLOW_CERTIFICATES_WITHOUT_CRL_URL,
                &[DotNet],
            ),
            (
                "CRLDOWNLOADTIMEOUT",
                param_names::CRL_HTTP_TIMEOUT,
                &[NodeJs, DotNet],
            ),
            (
                "CRLDOWNLOADMAXSIZE",
                param_names::CRL_MAX_DOWNLOAD_SIZE,
                &[NodeJs, DotNet],
            ),
            ("MINTLS", param_names::MIN_TLS_VERSION, &[DotNet]),
            ("MAXTLS", param_names::MAX_TLS_VERSION, &[DotNet]),
            // JDBC property that is also a legacy Python kwarg (the latter
            // required by the TOML loader).
            (
                "PRIVATE_KEY_FILE_PWD",
                param_names::PRIVATE_KEY_PASSWORD,
                &[Jdbc, Python],
            ),
            // Legacy Python kwarg spelling; the canonical camelCase name does
            // not match it case-insensitively, so the TOML loader needs it.
            (
                "PASSCODE_IN_PASSWORD",
                param_names::PASSCODE_IN_PASSWORD,
                &[Python],
            ),
            // Legacy ODBC `SecondaryRoles` DSN attribute: the parser uppercases
            // the separator-less key to `SECONDARYROLES`.
            ("SECONDARYROLES", param_names::SECONDARY_ROLES, &[Odbc]),
            // UD-ODBC's current CRL DSN keys. The 3.x pair is registered as
            // its own ODBC-only deprecated-and-ignored params
            // (`crl_check` / `crl_advisory`).
            ("CRL_MODE", param_names::CRL_CHECK_MODE, &[Odbc]),
            ("CRL_ENABLED", param_names::CRL_CHECK_MODE, &[Odbc]),
            (
                "CRL_ALLOW_NO_CRL",
                param_names::CRL_ALLOW_CERTIFICATES_WITHOUT_CRL_URL,
                &[Odbc],
            ),
            (
                "CRL_DISK_CACHING",
                param_names::CRL_ENABLE_DISK_CACHING,
                &[Odbc],
            ),
            (
                "CRL_MEMORY_CACHING",
                param_names::CRL_ENABLE_MEMORY_CACHING,
                &[Odbc],
            ),
            (
                "CRL_DOWNLOAD_TIMEOUT",
                param_names::CRL_HTTP_TIMEOUT,
                &[Odbc],
            ),
            ("DisableOCSPCheck", param_names::DISABLE_OCSP_CHECK, &[Odbc]),
            // 3.x ODBC PUT/GET DSN keys (`Snowflake.h`
            // `SF_CON_PUT_MAXRETRIES` / `SF_CON_GET_MAXRETRIES`). Both map
            // onto the shared `put_get_max_attempts` setting.
            ("PUT_MAXRETRIES", param_names::PUT_GET_MAX_ATTEMPTS, &[Odbc]),
            ("GET_MAXRETRIES", param_names::PUT_GET_MAX_ATTEMPTS, &[Odbc]),
            ("PUT_COMPRESSLV", param_names::PUT_COMPRESS_LEVEL, &[Odbc]),
            ("PUT_TEMPDIR", param_names::PUT_TEMPDIR, &[Odbc]),
            ("MaxHttpRetries", param_names::RETRY_MAX_ATTEMPTS, &[Odbc]),
            // JDBC camelCase properties. Legacy .NET spells the OAuth ones
            // without separators (`OAUTHCLIENTID`), the same key once lowercased.
            (
                "oauthClientId",
                param_names::OAUTH_CLIENT_ID,
                &[Jdbc, NodeJs, DotNet],
            ),
            (
                "oauthClientSecret",
                param_names::OAUTH_CLIENT_SECRET,
                &[Jdbc, NodeJs, DotNet],
            ),
            (
                "oauthAuthorizationUrl",
                param_names::OAUTH_AUTHORIZATION_URL,
                &[Jdbc, NodeJs, DotNet],
            ),
            (
                "oauthTokenRequestUrl",
                param_names::OAUTH_TOKEN_REQUEST_URL,
                &[Jdbc, NodeJs, DotNet],
            ),
            (
                "oauthRedirectUri",
                param_names::OAUTH_REDIRECT_URI,
                &[Jdbc, NodeJs, DotNet],
            ),
            (
                "oauthScope",
                param_names::OAUTH_SCOPE,
                &[Jdbc, NodeJs, DotNet],
            ),
            (
                "oauthEnableSingleUseRefreshTokens",
                param_names::OAUTH_ENABLE_SINGLE_USE_REFRESH_TOKENS,
                &[Jdbc, NodeJs, DotNet],
            ),
            (
                "clientStoreTemporaryCredential",
                param_names::CLIENT_STORE_TEMPORARY_CREDENTIAL,
                &[Jdbc, NodeJs],
            ),
            (
                "allowUnderscoresInHost",
                param_names::PRESERVE_UNDERSCORES_IN_HOSTNAME,
                &[Jdbc, DotNet],
            ),
            ("enablePutGet", param_names::ENABLE_PUT_GET, &[Jdbc]),
            (
                "platformDetectionTimeoutMs",
                param_names::PLATFORM_DETECTION_TIMEOUT_MS,
                &[Jdbc],
            ),
            (
                "disablePlatformDetection",
                param_names::DISABLE_PLATFORM_DETECTION,
                &[Jdbc],
            ),
            (
                "workloadIdentityProvider",
                param_names::WORKLOAD_IDENTITY_PROVIDER,
                &[Jdbc, NodeJs],
            ),
            (
                "workloadIdentityEntraResource",
                param_names::WORKLOAD_IDENTITY_ENTRA_RESOURCE,
                &[Jdbc],
            ),
            (
                "workloadIdentityImpersonationPath",
                param_names::WORKLOAD_IDENTITY_IMPERSONATION_PATH,
                &[Jdbc, NodeJs],
            ),
            (
                "workloadIdentityAwsUseOutboundToken",
                param_names::WORKLOAD_IDENTITY_AWS_USE_OUTBOUND_TOKEN,
                &[Jdbc, NodeJs],
            ),
            // Python-only legacy kwarg.
            (
                "ENABLE_STAGE_S3_PRIVATELINK_FOR_US_EAST_1",
                param_names::USE_S3_REGIONAL_URL,
                &[Python],
            ),
            // Legacy snowflake-connector-nodejs option spelling. Legacy .NET and
            // JDBC use `token_file_path`, a canonical case variant.
            ("tokenFilePath", param_names::TOKEN_FILE_PATH, &[NodeJs]),
            // Legacy Node.js login wall clock. Core `retry_timeout` is a different parameter.
            ("retryTimeout", param_names::LOGIN_TIMEOUT, &[NodeJs]),
            (
                "browserActionTimeout",
                param_names::AUTHENTICATION_TIMEOUT,
                &[NodeJs],
            ),
            ("timeout", param_names::RETRY_TIMEOUT, &[NodeJs]),
            (
                "HTTP_CLIENT_CONNECTION_TIMEOUT",
                param_names::CONNECT_TIMEOUT,
                &[Jdbc],
            ),
            (
                "HTTP_CLIENT_SOCKET_TIMEOUT",
                param_names::QUERY_READ_TIMEOUT,
                &[Jdbc],
            ),
            (
                "chunkDownloadReadTimeout",
                param_names::CHUNK_DOWNLOAD_READ_TIMEOUT,
                &[Jdbc],
            ),
            ("networkTimeout", param_names::REQUEST_TIMEOUT, &[Jdbc]),
            ("wifHost", param_names::WIF_HOST, &[Jdbc, NodeJs]),
            (
                "workloadIdentityHost",
                param_names::WIF_HOST,
                &[Jdbc, NodeJs],
            ),
            (
                "workload_identity_host",
                param_names::WIF_HOST,
                &[Jdbc, Python, DotNet],
            ),
            (
                "workload_impersonation_path",
                param_names::WORKLOAD_IDENTITY_IMPERSONATION_PATH,
                &[DotNet],
            ),
            ("DB", param_names::DATABASE, &[DotNet]),
            ("SCHEME", param_names::PROTOCOL, &[DotNet]),
        ];
        for (alias, expected_canonical, owners) in scoped_cases {
            for wrapper in [Odbc, Jdbc, Python, NodeJs, DotNet] {
                let resolved = r.resolve_for(wrapper, alias).map(|d| d.canonical_name);
                if owners.contains(&wrapper) {
                    assert_eq!(
                        resolved,
                        Some(*expected_canonical),
                        "alias {alias:?} should resolve to {expected_canonical:?} for {wrapper:?}"
                    );
                } else {
                    assert_eq!(
                        resolved, None,
                        "alias {alias:?} must NOT resolve for {wrapper:?} (owned by {owners:?})"
                    );
                }
            }
            // Scoped aliases are never globally resolvable.
            assert!(
                r.resolve(alias).is_none(),
                "scoped alias {alias:?} must not resolve without wrapper context"
            );
        }
    }

    #[test]
    fn spellings_no_old_driver_accepted_resolve_for_no_wrapper() {
        // UD must be no more lenient than the driver it replaces. These
        // convenience spellings were accepted while aliases were global; none of
        // them appears in snowflake-odbc's `Snowflake.h`, JDBC's
        // `SFSessionProperty`, or the Python connector's `DEFAULT_CONFIGURATION`,
        // so no wrapper may resolve them. The canonical name (right column) is
        // what each driver actually accepted, and still resolves everywhere.
        let r = registry();
        let removed: &[(&str, ParamKey)] = &[
            // Legacy ODBC's key is `NO_PROXY`; legacy Python's kwarg is `no_proxy`.
            ("NOPROXY", param_names::NO_PROXY),
            // The legacy Python kwarg is the full `oauth_token_request_url`.
            ("OAUTH_TOKEN_URL", param_names::OAUTH_TOKEN_REQUEST_URL),
            // No legacy driver had TLS-verification or root-store DSN keys.
            ("TLS_VERIFY_HOSTNAME", param_names::VERIFY_HOSTNAME),
            ("TLS_VERIFY_CERTIFICATES", param_names::VERIFY_CERTIFICATES),
            (
                "TLS_CUSTOM_ROOT_STORE_PATH",
                param_names::CUSTOM_ROOT_STORE_PATH,
            ),
        ];
        for (spelling, canonical) in removed {
            for wrapper in [Wrapper::Odbc, Wrapper::Jdbc, Wrapper::Python] {
                assert!(
                    r.resolve_for(wrapper, spelling).is_none(),
                    "{spelling:?} was accepted by no old driver and must not resolve for {wrapper:?}"
                );
            }
            assert_eq!(
                r.resolve(canonical).map(|d| d.canonical_name),
                Some(*canonical),
                "canonical {canonical:?} must still resolve"
            );
        }
    }

    #[test]
    fn wire_aliases_are_not_globally_resolvable() {
        // The whole point of the per-wrapper migration: DSN/wire spellings are
        // scoped, so the wrapper-agnostic `resolve` (used by TOML profile
        // loading with an explicit flavor, and by `is_known`) no longer remaps
        // them. Canonical names still resolve globally, case-insensitively.
        let r = registry();
        for scoped_only in ["SERVER", "UID", "PWD", "PRIV_KEY_FILE", "oauthClientId"] {
            assert!(
                r.resolve(scoped_only).is_none(),
                "{scoped_only:?} must not resolve without wrapper context after scoping"
            );
        }
        for canonical in [
            param_names::HOST,
            param_names::USER,
            param_names::PASSWORD,
            param_names::PRIVATE_KEY_FILE,
        ] {
            assert_eq!(
                r.resolve(canonical).map(|d| d.canonical_name),
                Some(canonical),
                "canonical {canonical:?} must still resolve globally"
            );
        }
    }

    #[test]
    fn every_alias_is_wrapper_scoped() {
        // Structural invariant, not a spelling list: an alias exists only where
        // some old driver accepted the spelling, so every alias must name the
        // wrapper it came from. Asserting it over `PARAM_DEFS` — rather than
        // over an enumerated list of known spellings like the tests above — is
        // what makes a newly added global alias fail here instead of drifting
        // in unnoticed.
        //
        // A genuinely wrapper-agnostic spelling would need a deliberate
        // exception here plus a comment naming every driver that accepts it.
        // A spelling that merely matches a canonical name case-insensitively
        // (legacy ODBC's `NO_PROXY` for `no_proxy`, `TOKEN_FILE_PATH` for
        // `token_file_path`, `PASSCODEINPASSWORD` for `passcodeInPassword`) is
        // not an alias at all and must not be added as one — see
        // `canonical_names_resolve_for_every_wrapper`.
        for param in registry().all_params() {
            for alias in param.aliases {
                assert!(
                    alias.wrapper.is_some(),
                    "alias {:?} of {:?} is global; scope it to the wrapper(s) whose old \
                     driver accepted that spelling, e.g. `aliases![Jdbc; {:?}]`",
                    alias.name,
                    param.canonical_name,
                    alias.name
                );
            }
        }
    }

    #[test]
    fn omitted_fields_take_struct_defaults() {
        const DEF: ParamDef = ParamDef::builder()
            .canonical_name(ParamKey::new("test_only"))
            .value_type(ValueType::String)
            .sensitive(false)
            .auth(false)
            .description("")
            .scopes(&[ParamScope::Connection])
            .mutable_after_connect(false)
            .build();
        assert!(DEF.aliases.is_empty());
        assert_eq!(DEF.additional_value_type, None);
        assert_eq!(DEF.required, Required::Never);
        assert_eq!(DEF.default, None);
        const {
            assert!(!DEF.sensitive);
            assert!(!DEF.auth);
        }
        assert_eq!(DEF.deprecated, None);
        assert_eq!(DEF.visible_to, VisibleTo::All);
        const {
            assert!(!DEF.ignored);
            assert!(DEF.send_as_session_parameter.is_none());
        }
    }

    #[test]
    fn ignored_odbc_params_resolve_only_for_odbc_and_are_unused() {
        let r = registry();
        for (key, canonical) in [
            ("DSN", param_names::DSN),
            ("DRIVER", param_names::DRIVER),
            ("FILEDSN", param_names::FILEDSN),
            ("SAVEFILE", param_names::SAVEFILE),
            ("DESCRIPTION", param_names::DESCRIPTION),
            ("LOCALE", param_names::LOCALE),
            ("SETUP", param_names::SETUP),
            ("DriverODBCVer", param_names::DRIVER_ODBC_VER),
            ("APILevel", param_names::API_LEVEL),
            ("SQLLevel", param_names::SQL_LEVEL),
            ("ConnectFunctions", param_names::CONNECT_FUNCTIONS),
            ("CPTimeout", param_names::CPTIMEOUT),
        ] {
            let def = r
                .resolve_for(Wrapper::Odbc, key)
                .unwrap_or_else(|| panic!("{key} should resolve for ODBC"));
            assert_eq!(def.canonical_name, canonical);
            assert!(def.ignored, "{canonical} should be ignored");
            assert!(
                r.resolve(key).is_none(),
                "{key} must not resolve without wrapper context"
            );
            for wrapper in [
                Wrapper::Jdbc,
                Wrapper::Python,
                Wrapper::NodeJs,
                Wrapper::DotNet,
            ] {
                assert!(
                    r.resolve_for(wrapper, key).is_none(),
                    "{key} must not resolve for {wrapper:?}"
                );
            }
        }
    }

    #[test]
    fn odbc_deprecated_test_only_dsn_keys_resolve_only_for_odbc() {
        let r = registry();
        let cases: &[(&str, ParamKey)] = &[
            ("INJECT_CURL_TIMEOUT", param_names::INJECT_CURL_TIMEOUT),
            ("INJECT_INCIDENT1", param_names::INJECT_INCIDENT1),
            ("CURL_NO_IDLE_CHECK", param_names::CURL_NO_IDLE_CHECK),
            (
                "DisableStageBindFallback",
                param_names::DISABLE_STAGE_BIND_FALLBACK,
            ),
            (
                "StageBindMaxFileSize",
                param_names::STAGE_BIND_MAX_FILE_SIZE,
            ),
            ("StageBindThreshold", param_names::STAGE_BIND_THRESHOLD),
        ];
        for (key, canonical) in cases {
            let def = r
                .resolve_for(Wrapper::Odbc, key)
                .unwrap_or_else(|| panic!("{key:?} should resolve for Odbc"));
            assert_eq!(def.canonical_name, *canonical);
            let Some(Deprecation::Ignored { guidance }) = def.deprecated else {
                panic!("{canonical} should be deprecated with guidance");
            };
            assert_eq!(guidance, ODBC_TEST_ONLY_KNOB_REMOVED_GUIDANCE);
            assert!(def.ignored, "{canonical} should be ignored");
            assert_eq!(def.visible_to, visible_to!(Odbc));
            assert!(r.resolve(canonical).is_none());
            for wrapper in [
                Wrapper::Jdbc,
                Wrapper::Python,
                Wrapper::NodeJs,
                Wrapper::DotNet,
            ] {
                assert!(
                    r.resolve_for(wrapper, key).is_none(),
                    "{key} must not resolve for {wrapper:?}"
                );
            }
        }
    }

    #[test]
    fn odbc_deprecated_logging_dsn_keys_resolve_only_for_odbc() {
        let r = registry();
        let cases: &[(&str, ParamKey)] = &[
            ("LogLevel", param_names::LOG_LEVEL),
            ("LogPath", param_names::LOG_PATH),
            ("LogFileSize", param_names::LOG_FILE_SIZE),
            ("LogFileCount", param_names::LOG_FILE_COUNT),
            ("CURLVerboseMode", param_names::CURL_VERBOSE_MODE),
            (
                "EnablePidLogFileNames",
                param_names::ENABLE_PID_LOG_FILE_NAMES,
            ),
            ("CLIENT_CONFIG_FILE", param_names::CLIENT_CONFIG_FILE),
            ("TRACING", param_names::TRACING),
        ];
        for (key, canonical) in cases {
            let def = r
                .resolve_for(Wrapper::Odbc, key)
                .unwrap_or_else(|| panic!("{key:?} should resolve for Odbc"));
            assert_eq!(def.canonical_name, *canonical);
            let Some(Deprecation::Ignored { guidance }) = def.deprecated else {
                panic!("{canonical} should be deprecated with guidance");
            };
            assert!(
                guidance.contains("sf.odbc.ini"),
                "{canonical} guidance should point at sf.odbc.ini, got {guidance:?}"
            );
            assert!(def.ignored, "{canonical} should be ignored");
            assert_eq!(def.visible_to, visible_to!(Odbc));
            assert!(r.resolve(canonical).is_none());
            for wrapper in [
                Wrapper::Jdbc,
                Wrapper::Python,
                Wrapper::NodeJs,
                Wrapper::DotNet,
            ] {
                assert!(
                    r.resolve_for(wrapper, key).is_none(),
                    "{key} must not resolve for {wrapper:?}"
                );
            }
        }
    }

    #[test]
    fn odbc_deprecated_ocsp_dsn_keys_resolve_only_for_odbc() {
        let r = registry();
        let cases: &[(&str, ParamKey, &str)] = &[
            (
                "DisableOCSPCheck",
                param_names::DISABLE_OCSP_CHECK,
                "Set CRL_MODE=DISABLED to skip revocation checks.",
            ),
            (
                "OCSP_FAIL_OPEN",
                param_names::OCSP_FAIL_OPEN,
                "Set CRL_MODE=ADVISORY for fail-open revocation checking or CRL_MODE=ENABLED for fail-close.",
            ),
        ];
        for (key, canonical, expected_guidance) in cases {
            let def = r
                .resolve_for(Wrapper::Odbc, key)
                .unwrap_or_else(|| panic!("{key:?} should resolve for Odbc"));
            assert_eq!(def.canonical_name, *canonical);
            let Some(Deprecation::Ignored { guidance }) = def.deprecated else {
                panic!("{canonical} should be deprecated with guidance");
            };
            assert_eq!(guidance, *expected_guidance);
            assert!(def.ignored, "{canonical} should be ignored");
            assert_eq!(def.visible_to, visible_to!(Odbc));
            assert!(r.resolve(canonical).is_none());
            for wrapper in [
                Wrapper::Jdbc,
                Wrapper::Python,
                Wrapper::NodeJs,
                Wrapper::DotNet,
            ] {
                assert!(
                    r.resolve_for(wrapper, key).is_none(),
                    "{key} must not resolve for {wrapper:?}"
                );
            }
        }
    }

    #[test]
    fn odbc_deprecated_crl_check_pair_resolves_only_for_odbc() {
        let r = registry();
        let cases: &[(&str, ParamKey)] = &[
            ("CRL_CHECK", param_names::CRL_CHECK),
            ("CRL_ADVISORY", param_names::CRL_ADVISORY),
        ];
        for (key, canonical) in cases {
            let def = r
                .resolve_for(Wrapper::Odbc, key)
                .unwrap_or_else(|| panic!("{key:?} should resolve for Odbc"));
            assert_eq!(def.canonical_name, *canonical);
            let Some(Deprecation::Ignored { guidance }) = def.deprecated else {
                panic!("{canonical} should be deprecated with guidance");
            };
            assert_eq!(
                guidance,
                "Set CRL_MODE=ADVISORY for fail-open revocation checking or CRL_MODE=ENABLED for fail-close."
            );
            assert!(def.ignored, "{canonical} should be ignored");
            assert_eq!(def.visible_to, visible_to!(Odbc));
            assert!(r.resolve(canonical).is_none());
            for wrapper in [
                Wrapper::Jdbc,
                Wrapper::Python,
                Wrapper::NodeJs,
                Wrapper::DotNet,
            ] {
                assert!(
                    r.resolve_for(wrapper, key).is_none(),
                    "{key} must not resolve for {wrapper:?}"
                );
            }
        }
    }

    #[test]
    fn default_varchar_size_is_odbc_only_connection_int() {
        let r = registry();
        assert!(r.resolve("default_varchar_size").is_none());
        let d = r
            .resolve_for(Wrapper::Odbc, "DEFAULT_VARCHAR_SIZE")
            .expect("DEFAULT_VARCHAR_SIZE should resolve for Odbc");
        assert_eq!(d.canonical_name, param_names::DEFAULT_VARCHAR_SIZE);
        assert_eq!(d.scopes, &[ParamScope::Connection]);
        assert!(!d.mutable_after_connect);
        assert_eq!(d.value_type, ValueType::Int);
        assert_eq!(d.default, Some(DefaultValue::Int(-1)));
        assert!(!d.ignored);
        assert!(d.deprecated.is_none());
        assert!(d.is_visible_to(Wrapper::Odbc));
        assert!(!d.is_visible_to(Wrapper::Python));
        assert!(!d.is_visible_to(Wrapper::Jdbc));
    }

    #[test]
    fn default_binary_size_is_odbc_only_connection_int() {
        let r = registry();
        assert!(r.resolve("default_binary_size").is_none());
        let d = r
            .resolve_for(Wrapper::Odbc, "DEFAULT_BINARY_SIZE")
            .expect("DEFAULT_BINARY_SIZE should resolve for Odbc");
        assert_eq!(d.canonical_name, param_names::DEFAULT_BINARY_SIZE);
        assert_eq!(d.scopes, &[ParamScope::Connection]);
        assert!(!d.mutable_after_connect);
        assert_eq!(d.value_type, ValueType::Int);
        assert_eq!(d.default, Some(DefaultValue::Int(-1)));
        assert!(!d.ignored);
        assert!(d.deprecated.is_none());
        assert!(d.is_visible_to(Wrapper::Odbc));
        assert!(!d.is_visible_to(Wrapper::Python));
        assert!(!d.is_visible_to(Wrapper::Jdbc));
    }

    #[test]
    fn odbc_deprecated_translate_key_resolves_only_for_odbc() {
        let r = registry();
        let key = "TRANSLATE";
        let canonical = param_names::TRANSLATE;
        let expected_guidance = "Character-set translation DLLs are not supported; this connection-string key is not applied.";
        let def = r
            .resolve_for(Wrapper::Odbc, key)
            .unwrap_or_else(|| panic!("{key:?} should resolve for Odbc"));
        assert_eq!(def.canonical_name, canonical);
        let Some(Deprecation::Ignored { guidance }) = def.deprecated else {
            panic!("{canonical} should be deprecated with guidance");
        };
        assert_eq!(guidance, expected_guidance);
        assert!(def.ignored, "{canonical} should be ignored");
        assert_eq!(def.visible_to, visible_to!(Odbc));
        assert!(r.resolve(canonical).is_none());
        for wrapper in [
            Wrapper::Jdbc,
            Wrapper::Python,
            Wrapper::NodeJs,
            Wrapper::DotNet,
        ] {
            assert!(
                r.resolve_for(wrapper, key).is_none(),
                "{key} must not resolve for {wrapper:?}"
            );
        }
    }

    #[test]
    #[should_panic(expected = "ParamDef::builder() requires canonical_name")]
    fn builder_panics_when_required_setters_are_omitted() {
        let _ = ParamDef::builder().build();
    }

    #[test]
    fn credential_like_params_are_sensitive() {
        fn holds_secret(name: &str) -> bool {
            name == "private_key"
                || name == "token"
                || name == "session_token"
                || name == "master_token"
                || name == "passcode"
                || name == "proxy"
                || name == "url"
                || name == "password"
                || name == "external_session_id"
                || name.ends_with("_password")
                || name.ends_with("_secret")
        }
        for param in registry().all_params() {
            assert_eq!(
                param.sensitive,
                holds_secret(param.canonical_name.as_str()),
                "{:?} sensitive={} but holds_secret={}",
                param.canonical_name,
                param.sensitive,
                holds_secret(param.canonical_name.as_str())
            );
        }
    }

    #[test]
    fn resolve_canonical_names() {
        let r = registry();
        for param in r.all_params() {
            if param.visible_to != VisibleTo::All {
                continue;
            }
            assert!(
                r.resolve(param.canonical_name).is_some(),
                "canonical name {:?} should resolve",
                param.canonical_name
            );
        }
    }

    #[test]
    fn restricted_canonicals_resolve_only_for_listed_wrappers() {
        let r = registry();
        let restricted: Vec<_> = r
            .all_params()
            .iter()
            .filter(|p| matches!(p.visible_to, VisibleTo::Only(_)))
            .collect();
        assert!(
            !restricted.is_empty(),
            "expected at least one VisibleTo::Only parameter"
        );

        let wrappers = [
            Wrapper::Odbc,
            Wrapper::Jdbc,
            Wrapper::Python,
            Wrapper::NodeJs,
            Wrapper::DotNet,
        ];
        for param in restricted {
            assert!(
                r.resolve(param.canonical_name).is_none(),
                "restricted canonical {:?} must not resolve globally",
                param.canonical_name
            );
            assert!(
                r.is_known(param.canonical_name),
                "restricted canonical {:?} must still be known",
                param.canonical_name
            );
            for wrapper in wrappers {
                let resolved = r
                    .resolve_for(wrapper, param.canonical_name)
                    .map(|d| d.canonical_name);
                if param.is_visible_to(wrapper) {
                    assert_eq!(
                        resolved,
                        Some(param.canonical_name),
                        "{:?} should resolve for {wrapper:?}",
                        param.canonical_name
                    );
                } else {
                    assert_eq!(
                        resolved, None,
                        "{:?} must not resolve for {wrapper:?}",
                        param.canonical_name
                    );
                }
            }
        }
    }

    #[test]
    fn aliases_are_subset_of_visible_to_with_legacy_exceptions() {
        for param in registry().all_params() {
            for alias in param.aliases {
                let Some(wrapper) = alias.wrapper else {
                    continue;
                };
                let legacy_jdbc_alias = (param.canonical_name, wrapper, alias.name)
                    == (
                        param_names::QUERY_READ_TIMEOUT,
                        Wrapper::Jdbc,
                        "HTTP_CLIENT_SOCKET_TIMEOUT",
                    );
                assert!(
                    param.is_visible_to(wrapper) || legacy_jdbc_alias,
                    "alias {:?} of {:?} is scoped to {wrapper:?} but the \
                     parameter is not visible to that wrapper",
                    alias.name,
                    param.canonical_name
                );
            }
        }
    }

    #[test]
    fn disable_parallel_user_prompt_registered_with_correct_defaults() {
        let r = registry();

        let def = r
            .resolve("DISABLE_PARALLEL_USER_PROMPT")
            .expect("DISABLE_PARALLEL_USER_PROMPT alias should resolve");
        assert_eq!(
            def.canonical_name,
            param_names::DISABLE_PARALLEL_USER_PROMPT
        );
        assert_eq!(def.value_type, ValueType::Bool);
        // Default is true: locking is ON by default.
        let default_val = def.default.expect("param must have a default");
        assert_eq!(default_val, DefaultValue::Bool(true));
        assert!(!def.mutable_after_connect);
        assert!(!def.sensitive);

        // Canonical name also resolves.
        assert!(r.resolve("disable_parallel_user_prompt").is_some());
    }

    #[test]
    fn jwt_timeout_is_connection_scoped_with_two_minute_default() {
        let def = registry()
            .resolve_for(Wrapper::Python, "JWT_TIMEOUT")
            .expect("case-insensitive canonical name should resolve");
        assert_eq!(def.canonical_name, param_names::JWT_TIMEOUT);
        assert_eq!(def.value_type, ValueType::Int);
        assert_eq!(def.default, Some(DefaultValue::Int(120)));
        assert_eq!(def.scopes, &[ParamScope::Connection]);
        assert!(!def.mutable_after_connect);
    }

    #[test]
    fn client_store_temporary_credential_defaults_true() {
        let def = registry()
            .resolve("client_store_temporary_credential")
            .expect("client_store_temporary_credential should resolve");
        assert_eq!(def.default, Some(DefaultValue::Bool(true)));
    }

    #[test]
    fn use_proxy_env_has_no_registry_default() {
        let def = registry()
            .resolve("use_proxy_env")
            .expect("use_proxy_env should resolve");
        assert_eq!(def.value_type, ValueType::Bool);
        assert!(def.default.is_none());
    }

    #[test]
    fn serialize_session_operations_has_no_registry_default() {
        let r = registry();
        let def = r
            .resolve("serialize_session_operations")
            .expect("serialize_session_operations should resolve");
        assert_eq!(def.value_type, ValueType::Bool);
        assert!(def.default.is_none());
        assert_eq!(def.scopes, &[ParamScope::Connection]);
        assert!(!def.mutable_after_connect);
        assert!(r.resolve("SERIALIZE_SESSION_OPERATIONS").is_some());
    }

    #[test]
    fn client_session_keep_alive_params_registered() {
        let r = registry();
        let keep_alive = r
            .resolve("CLIENT_SESSION_KEEP_ALIVE")
            .expect("CLIENT_SESSION_KEEP_ALIVE should resolve");
        assert_eq!(keep_alive.value_type, ValueType::Bool);
        assert_eq!(keep_alive.scopes, &[ParamScope::Session]);
        assert!(keep_alive.default.is_none());

        let freq = r
            .resolve("CLIENT_SESSION_KEEP_ALIVE_HEARTBEAT_FREQUENCY")
            .expect("heartbeat frequency param should resolve");
        assert_eq!(freq.value_type, ValueType::Int);
        assert_eq!(freq.scopes, &[ParamScope::Session]);
        assert!(freq.default.is_none());
    }

    #[test]
    fn retry_backoff_params_have_correct_metadata() {
        let r = registry();

        for (key, value_type) in [
            (param_names::RETRY_BACKOFF_BASE_MS, ValueType::Int),
            (param_names::RETRY_BACKOFF_CAP_MS, ValueType::Int),
            (param_names::RETRY_BACKOFF_FACTOR, ValueType::Double),
            (param_names::RETRY_BACKOFF_JITTER, ValueType::String),
        ] {
            let d = r
                .resolve(key)
                .unwrap_or_else(|| panic!("expected registry entry for {key}"));
            assert_eq!(d.canonical_name, key);
            assert_eq!(d.value_type, value_type, "key {key}");
            assert_eq!(d.scopes, &[ParamScope::Connection], "key {key}");
            assert!(!d.mutable_after_connect, "key {key}");
            assert!(!d.sensitive, "key {key}");
            assert_eq!(
                d.default.is_some(),
                key == param_names::RETRY_BACKOFF_FACTOR,
                "key {key} must allow operation-specific defaults"
            );
        }
    }

    #[test]
    fn unknown_key_returns_none() {
        let r = registry();
        assert!(r.resolve("nonexistent_param").is_none());
        assert!(r.resolve("").is_none());
        assert!(r.resolve("FOOBAR").is_none());
        assert!(!r.is_known("nonexistent_param"));
    }

    #[test]
    fn tls_version_params_have_correct_metadata() {
        let r = registry();
        for key in [param_names::MIN_TLS_VERSION, param_names::MAX_TLS_VERSION] {
            let d = r
                .resolve(key)
                .unwrap_or_else(|| panic!("expected registry entry for {key}"));
            assert_eq!(d.canonical_name, key);
            assert_eq!(d.value_type, ValueType::String);
            assert_eq!(d.scopes, &[ParamScope::Connection]);
            assert!(
                !d.mutable_after_connect,
                "key {key} must be immutable after connect"
            );
            assert!(d.default.is_some(), "key {key} must have a static default");
            assert!(!d.sensitive);
        }
    }

    #[test]
    fn case_insensitive_lookup() {
        let r = registry();
        let variants = ["Host", "HOST", "host", "hOsT"];
        for key in variants {
            let def = r
                .resolve(key)
                .unwrap_or_else(|| panic!("{key:?} should resolve"));
            assert_eq!(def.canonical_name, param_names::HOST);
        }
    }

    #[test]
    fn canonical_names_are_unique() {
        let r = registry();
        let mut seen = std::collections::HashSet::new();
        for param in r.all_params() {
            assert!(
                seen.insert(param.canonical_name),
                "duplicate canonical name: {:?}",
                param.canonical_name
            );
        }
    }

    #[test]
    fn every_param_has_at_least_one_scope() {
        // A scopeless param is an illegal state: the scope-membership helpers
        // (`is_statement_only` / `is_session_scoped`) would misclassify it.
        for param in registry().all_params() {
            assert!(
                !param.scopes.is_empty(),
                "parameter {:?} has no scopes",
                param.canonical_name
            );
        }
    }

    #[test]
    fn no_wrapper_visible_alias_shadows_another_canonical_name() {
        // Every spelling a wrapper can see must mean that wrapper's own canonical
        // name, with one deliberate exception per entry below: legacy ODBC's
        // `LOGIN_TIMEOUT` means `authentication_timeout`, shadowing the canonical
        // `login_timeout` param. Per-wrapper divergence like that is the point of
        // `configuration_flavor` (see `resolve_for_prefers_wrapper_scoped_alias`),
        // so it is enumerated rather than tolerated wholesale.
        const DELIBERATE_SHADOWS: &[(Wrapper, &str)] = &[(Wrapper::Odbc, "LOGIN_TIMEOUT")];

        let r = registry();
        // Lowercased canonical -> canonical, so camelCase canonicals
        // (`passcodeInPassword`) compare case-insensitively like the resolver does.
        let canonical_by_lower: HashMap<String, ParamKey> = r
            .all_params()
            .iter()
            .map(|p| {
                (
                    p.canonical_name.as_str().to_ascii_lowercase(),
                    p.canonical_name,
                )
            })
            .collect();

        for wrapper in [
            Wrapper::Odbc,
            Wrapper::Jdbc,
            Wrapper::Python,
            Wrapper::NodeJs,
            Wrapper::DotNet,
        ] {
            for param in r.all_params() {
                for alias in param.alias_names_for(wrapper) {
                    let lower = alias.to_ascii_lowercase();
                    let Some(shadowed) = canonical_by_lower.get(lower.as_str()) else {
                        continue; // not a canonical spelling at all
                    };
                    if *shadowed == param.canonical_name {
                        continue; // merely a case variant of this param's own name
                    }
                    assert!(
                        DELIBERATE_SHADOWS.contains(&(wrapper, alias)),
                        "alias {alias:?} of {:?} shadows the canonical name {shadowed:?} for \
                         {wrapper:?}; add it to DELIBERATE_SHADOWS only if that remap is intended",
                        param.canonical_name
                    );
                }
            }
        }
    }

    #[test]
    fn every_old_nodejs_option_resolves_under_nodejs() {
        use AliasUnit::{Milliseconds, Native};
        let cases: &[(&str, ParamKey, AliasUnit)] = &[
            ("account", param_names::ACCOUNT, Native),
            ("accessUrl", param_names::SERVER_URL, Native),
            ("host", param_names::HOST, Native),
            ("username", param_names::USER, Native),
            ("password", param_names::PASSWORD, Native),
            ("authenticator", param_names::AUTHENTICATOR, Native),
            ("token", param_names::TOKEN, Native),
            ("tokenFilePath", param_names::TOKEN_FILE_PATH, Native),
            (
                "clientStoreTemporaryCredential",
                param_names::CLIENT_STORE_TEMPORARY_CREDENTIAL,
                Native,
            ),
            ("oauthClientId", param_names::OAUTH_CLIENT_ID, Native),
            (
                "oauthClientSecret",
                param_names::OAUTH_CLIENT_SECRET,
                Native,
            ),
            ("oauthRedirectUri", param_names::OAUTH_REDIRECT_URI, Native),
            (
                "oauthAuthorizationUrl",
                param_names::OAUTH_AUTHORIZATION_URL,
                Native,
            ),
            (
                "oauthTokenRequestUrl",
                param_names::OAUTH_TOKEN_REQUEST_URL,
                Native,
            ),
            ("oauthScope", param_names::OAUTH_SCOPE, Native),
            (
                "oauthEnableSingleUseRefreshTokens",
                param_names::OAUTH_ENABLE_SINGLE_USE_REFRESH_TOKENS,
                Native,
            ),
            (
                "disableSamlURLCheck",
                param_names::DISABLE_SAML_URL_CHECK,
                Native,
            ),
            ("privateKey", param_names::PRIVATE_KEY, Native),
            ("privateKeyPath", param_names::PRIVATE_KEY_FILE, Native),
            ("privateKeyPass", param_names::PRIVATE_KEY_PASSWORD, Native),
            ("jwtTimeout", param_names::JWT_TIMEOUT, Native),
            (
                "workloadIdentityProvider",
                param_names::WORKLOAD_IDENTITY_PROVIDER,
                Native,
            ),
            (
                "workloadIdentityAzureClientId",
                param_names::WORKLOAD_IDENTITY_AZURE_CLIENT_ID,
                Native,
            ),
            (
                "workloadIdentityAzureEntraIdResource",
                param_names::WORKLOAD_IDENTITY_ENTRA_RESOURCE,
                Native,
            ),
            ("workloadIdentityHost", param_names::WIF_HOST, Native),
            (
                "workloadIdentityImpersonationPath",
                param_names::WORKLOAD_IDENTITY_IMPERSONATION_PATH,
                Native,
            ),
            (
                "workloadIdentityAwsUseOutboundToken",
                param_names::WORKLOAD_IDENTITY_AWS_USE_OUTBOUND_TOKEN,
                Native,
            ),
            ("passcode", param_names::PASSCODE, Native),
            (
                "passcodeInPassword",
                param_names::PASSCODE_IN_PASSWORD,
                Native,
            ),
            ("database", param_names::DATABASE, Native),
            ("schema", param_names::SCHEMA, Native),
            ("warehouse", param_names::WAREHOUSE, Native),
            ("role", param_names::ROLE, Native),
            ("retryTimeout", param_names::LOGIN_TIMEOUT, Native),
            (
                "browserActionTimeout",
                param_names::AUTHENTICATION_TIMEOUT,
                Milliseconds,
            ),
            (
                "browserRedirectPort",
                param_names::BROWSER_REDIRECT_PORT,
                Native,
            ),
            ("timeout", param_names::RETRY_TIMEOUT, Milliseconds),
            ("useEnvProxy", param_names::USE_PROXY_ENV, Native),
            ("proxy", param_names::PROXY, Native),
            ("proxyHost", param_names::PROXY_HOST, Native),
            ("proxyPort", param_names::PROXY_PORT, Native),
            ("proxyUser", param_names::PROXY_USER, Native),
            ("proxyPassword", param_names::PROXY_PASSWORD, Native),
            ("proxyProtocol", param_names::PROXY_SCHEME, Native),
            ("noProxy", param_names::NO_PROXY, Native),
            ("port", param_names::PORT, Native),
            ("protocol", param_names::PROTOCOL, Native),
            ("queryTag", param_names::QUERY_TAG, Native),
            ("application", param_names::APPLICATION, Native),
            (
                "clientSessionKeepAlive",
                param_names::CLIENT_SESSION_KEEP_ALIVE,
                Native,
            ),
            (
                "clientSessionKeepAliveHeartbeatFrequency",
                param_names::CLIENT_SESSION_KEEP_ALIVE_HEARTBEAT_FREQUENCY,
                Native,
            ),
            (
                "serverSessionKeepAlive",
                param_names::SERVER_SESSION_KEEP_ALIVE,
                Native,
            ),
            (
                "disableQueryContextCache",
                param_names::DISABLE_QUERY_CONTEXT_CACHE,
                Native,
            ),
            (
                "certRevocationCheckMode",
                param_names::CRL_CHECK_MODE,
                Native,
            ),
            (
                "crlAllowCertificatesWithoutCrlURL",
                param_names::CRL_ALLOW_CERTIFICATES_WITHOUT_CRL_URL,
                Native,
            ),
            (
                "crlInMemoryCache",
                param_names::CRL_ENABLE_MEMORY_CACHING,
                Native,
            ),
            (
                "crlOnDiskCache",
                param_names::CRL_ENABLE_DISK_CACHING,
                Native,
            ),
            ("connectionName", param_names::CONNECTION_NAME, Native),
            (
                "crlDownloadTimeout",
                param_names::CRL_HTTP_TIMEOUT,
                Milliseconds,
            ),
            (
                "crlDownloadMaxSize",
                param_names::CRL_MAX_DOWNLOAD_SIZE,
                Native,
            ),
            (
                "crlCacheValidityTime",
                param_names::CRL_VALIDITY_TIME,
                Milliseconds,
            ),
            ("crlCacheDir", param_names::CRL_CACHE_DIR, Native),
        ];
        let r = registry();
        for (spelling, canonical, unit) in cases {
            let Some(resolved) = r.resolve_connection_option_for(Wrapper::NodeJs, spelling) else {
                panic!("{spelling:?} does not resolve under NodeJs");
            };
            assert_eq!(resolved.def.canonical_name, *canonical, "{spelling:?}");
            assert_eq!(resolved.unit, *unit, "{spelling:?}");
        }
    }

    #[test]
    fn nodejs_resolves_only_old_driver_option_names() {
        const OLD_DRIVER_CANONICAL_SPELLINGS: &[ParamKey] = &[
            param_names::ACCOUNT,
            param_names::HOST,
            param_names::PORT,
            param_names::PROTOCOL,
            param_names::PASSWORD,
            param_names::AUTHENTICATOR,
            param_names::TOKEN,
            param_names::PASSCODE,
            param_names::PASSCODE_IN_PASSWORD,
            param_names::DATABASE,
            param_names::SCHEMA,
            param_names::WAREHOUSE,
            param_names::ROLE,
            param_names::APPLICATION,
            param_names::PROXY,
        ];
        const ACCEPTED_BEYOND_OLD_DRIVER: &[ParamKey] = &[param_names::TIMEZONE];
        for param in registry().all_params() {
            if !param.is_visible_to(Wrapper::NodeJs)
                || param.is_statement_only()
                || ACCEPTED_BEYOND_OLD_DRIVER.contains(&param.canonical_name)
            {
                continue;
            }
            let has_nodejs_alias = param
                .aliases
                .iter()
                .any(|a| a.wrapper == Some(Wrapper::NodeJs) && !a.toml_only);
            if has_nodejs_alias {
                assert!(
                    param.excludes_canonical_name_for(Wrapper::NodeJs),
                    "{:?} has a NodeJs alias without exclude_canonical_name_for(&[Wrapper::NodeJs]), \
                     so NodeJs also accepts the canonical name, which the old Node.js driver did not have",
                    param.canonical_name
                );
            }
            assert!(
                has_nodejs_alias || OLD_DRIVER_CANONICAL_SPELLINGS.contains(&param.canonical_name),
                "{:?} is visible to NodeJs but the old Node.js driver had no such option; \
                 add a NodeJs alias for its old spelling or `.visible_to(all_except!(NodeJs))`",
                param.canonical_name
            );
        }
    }

    #[test]
    fn nodejs_options_resolve_only_under_old_driver_spellings() {
        let r = registry();
        for canonical in ["account", "password", "database"] {
            assert!(
                r.resolve_connection_option_for(Wrapper::NodeJs, canonical)
                    .is_some(),
                "{canonical:?} is an old Node.js driver spelling and must resolve"
            );
        }
        for blocked in [
            "tls_skip_verify",
            "session_token",
            "master_token",
            "extra_root_store_path",
        ] {
            assert!(
                r.resolve_connection_option_for(Wrapper::NodeJs, blocked)
                    .is_none(),
                "{blocked:?} is hidden from NodeJs and must not resolve"
            );
        }
        assert_eq!(
            r.resolve_for(Wrapper::NodeJs, "TIMEZONE")
                .map(|d| d.canonical_name),
            Some(param_names::TIMEZONE),
            "TIMEZONE resolves as a NodeJs statement parameter"
        );
        assert!(
            r.resolve_connection_option_for(Wrapper::NodeJs, "browser_redirect_port")
                .is_none(),
            "a canonical with an excluded canonical name for NodeJs must not resolve for NodeJs"
        );
        assert_eq!(
            r.resolve_connection_option_for(Wrapper::Python, "browser_redirect_port")
                .map(|o| o.def.canonical_name),
            Some("browser_redirect_port"),
            "excluding the canonical name for NodeJs leaves it usable from Python"
        );
        for canonical in [
            "jwt_timeout",
            "server_url",
            "private_key_file",
            "login_timeout",
            "user",
        ] {
            assert!(
                r.resolve_connection_option_for(Wrapper::NodeJs, canonical)
                    .is_none(),
                "{canonical:?} must not resolve as a NodeJs option"
            );
            assert!(
                r.resolve_connection_option_for(Wrapper::Python, canonical)
                    .is_some(),
                "{canonical:?} resolves for a wrapper whose canonical name is not excluded"
            );
        }
    }

    #[test]
    fn resolve_toml_option_for_matches_python_flavor_for_all_non_nodejs_wrappers() {
        let r = registry();
        let all_keys: Vec<&str> = r
            .all_params()
            .iter()
            .flat_map(|p| {
                std::iter::once(p.canonical_name.as_str()).chain(p.aliases.iter().map(|a| a.name))
            })
            .collect();

        for wrapper in [
            Wrapper::Odbc,
            Wrapper::Jdbc,
            Wrapper::Python,
            Wrapper::DotNet,
        ] {
            for &key in &all_keys {
                let actual = r.resolve_toml_option_for(wrapper, key);
                let expected = r.resolve_for(Wrapper::Python, key);
                assert_eq!(
                    actual.map(|o| (o.def.canonical_name, o.unit)),
                    expected.map(|d| (d.canonical_name, AliasUnit::Native)),
                    "wrapper {wrapper:?} diverged from Python TOML resolution for key {key:?}"
                );
            }
        }
    }

    #[test]
    fn nodejs_toml_options_resolve_old_driver_spellings_and_units() {
        use AliasUnit::{Milliseconds, Native};
        let r = registry();
        for (key, expected_canonical, expected_unit) in [
            ("user", param_names::USER, Native),
            ("username", param_names::USER, Native),
            ("private_key_file", param_names::PRIVATE_KEY_FILE, Native),
            ("privateKeyPath", param_names::PRIVATE_KEY_FILE, Native),
            (
                "private_key_pass",
                param_names::PRIVATE_KEY_PASSWORD,
                Native,
            ),
            ("privateKeyPass", param_names::PRIVATE_KEY_PASSWORD, Native),
            ("jwt_timeout", param_names::JWT_TIMEOUT, Native),
            ("jwtTimeout", param_names::JWT_TIMEOUT, Native),
            (
                "browser_action_timeout",
                param_names::AUTHENTICATION_TIMEOUT,
                Milliseconds,
            ),
            ("timeout", param_names::RETRY_TIMEOUT, Milliseconds),
            (
                "crl_download_timeout",
                param_names::CRL_HTTP_TIMEOUT,
                Milliseconds,
            ),
            (
                "crl_cache_validity_time",
                param_names::CRL_VALIDITY_TIME,
                Milliseconds,
            ),
            (
                "disable_saml_url_check",
                param_names::DISABLE_SAML_URL_CHECK,
                Native,
            ),
            (
                "disableSamlURLCheck",
                param_names::DISABLE_SAML_URL_CHECK,
                Native,
            ),
            (
                "crl_allow_certificates_without_crl_url",
                param_names::CRL_ALLOW_CERTIFICATES_WITHOUT_CRL_URL,
                Native,
            ),
            (
                "client_session_keep_alive",
                param_names::CLIENT_SESSION_KEEP_ALIVE,
                Native,
            ),
            ("accessUrl", param_names::SERVER_URL, Native),
            ("oauth_client_id", param_names::OAUTH_CLIENT_ID, Native),
        ] {
            let resolved = r.resolve_toml_option_for(Wrapper::NodeJs, key);
            assert_eq!(
                resolved.map(|o| (o.def.canonical_name, o.unit)),
                Some((expected_canonical, expected_unit)),
                "key {key:?} did not resolve as expected for NodeJs TOML"
            );
        }

        for rejected in [
            "USER",
            "PRIVATE_KEY_FILE",
            "private_key_file_pwd",
            "private_key_password",
            "server_url",
            "JWT_TIMEOUT",
            "Private_Key_Pass",
            "not_a_real_option",
        ] {
            assert!(
                r.resolve_toml_option_for(Wrapper::NodeJs, rejected)
                    .is_none(),
                "key {rejected:?} must not resolve for NodeJs TOML"
            );
        }

        for toml_only in ["user", "private_key_file"] {
            assert!(
                r.resolve_connection_option_for(Wrapper::NodeJs, toml_only)
                    .is_none(),
                "toml-only alias {toml_only:?} must not resolve as a NodeJs connection option"
            );
        }

        for param in r.all_params() {
            for alias in param.aliases.iter().filter(|a| a.toml_only) {
                let wrapper = alias.wrapper.expect("toml_only alias must be scoped");
                assert_eq!(
                    wrapper.toml_key_style(),
                    TomlKeyStyle::NodeJsNormalized,
                    "toml_only alias {:?} on {:?} is only consulted for NodeJsNormalized wrappers",
                    alias.name,
                    wrapper
                );
            }
        }
    }

    #[test]
    fn normalize_nodejs_option_key_maps_aliases_acronyms_and_snake_case() {
        let r = registry();
        for (input, expected) in [
            ("user", "username"),
            ("private_key_file", "privateKeyPath"),
            ("private_key_pass", "privateKeyPass"),
            ("jwt_timeout", "jwtTimeout"),
            ("browser_action_timeout", "browserActionTimeout"),
            ("disable_saml_url_check", "disableSamlURLCheck"),
            (
                "crl_allow_certificates_without_crl_url",
                "crlAllowCertificatesWithoutCrlURL",
            ),
            ("workload_identity_host", "workloadIdentityHost"),
            ("oauth_client_id", "oauthClientId"),
            ("unknown_snake_key", "unknownSnakeKey"),
            ("account", "account"),
            ("privateKeyPath", "privateKeyPath"),
            ("Private_Key", "Private_Key"),
            ("PROXY_HOST", "PROXY_HOST"),
            ("ACCOUNT", "ACCOUNT"),
            ("USER", "USER"),
            ("PRIVATE_KEY_FILE", "PRIVATE_KEY_FILE"),
            ("constructor", "constructor"),
            ("toString", "toString"),
        ] {
            assert_eq!(
                r.normalize_nodejs_option_key(input),
                expected,
                "normalize_nodejs_option_key({input:?})"
            );
        }
    }

    #[test]
    fn is_known_works() {
        let r = registry();
        // `is_known` is any registered canonical, including wrapper-restricted
        // ones. Canonical names match case-insensitively; wrapper-scoped wire
        // spellings (e.g. `SERVER`) are not known without wrapper context.
        assert!(r.is_known("account"));
        assert!(r.is_known("ACCOUNT"));
        assert!(r.is_known("host"));
        assert!(r.is_known("HOST"));
        assert!(r.is_known("enable_put_get"));
        assert!(r.is_known("ENABLE_PUT_GET"));
        assert!(r.is_known("url"));
        assert!(!r.is_known("SERVER"));
        assert!(!r.is_known("unknown_key"));
        assert!(r.resolve("enable_put_get").is_none());
        assert!(r.resolve("url").is_none());
    }

    #[test]
    fn jdbc_url_canonical_resolves_only_for_jdbc() {
        let r = registry();
        let def = r
            .resolve_for(Wrapper::Jdbc, "url")
            .expect("url should resolve for Jdbc");
        assert_eq!(def.canonical_name, param_names::URL);
        assert!(def.sensitive);
        assert!(!def.auth);
        assert_eq!(def.visible_to, visible_to!(Jdbc));
        for wrapper in [
            Wrapper::Odbc,
            Wrapper::Python,
            Wrapper::NodeJs,
            Wrapper::DotNet,
        ] {
            assert!(
                r.resolve_for(wrapper, "url").is_none(),
                "url must not resolve for {wrapper:?}"
            );
        }
    }

    #[test]
    fn wif_params_registered() {
        let r = registry();
        for key in [
            "workload_identity_provider",
            "WORKLOAD_IDENTITY_PROVIDER",
            "workload_identity_entra_resource",
            "WORKLOAD_IDENTITY_ENTRA_RESOURCE",
            "workload_identity_azure_client_id",
            "WORKLOAD_IDENTITY_AZURE_CLIENT_ID",
            "workload_identity_impersonation_path",
            "WORKLOAD_IDENTITY_IMPERSONATION_PATH",
            "workload_identity_aws_use_outbound_token",
            "WORKLOAD_IDENTITY_AWS_USE_OUTBOUND_TOKEN",
        ] {
            assert!(
                r.is_known(key),
                "Expected WIF param '{key}' to be registered"
            );
        }
    }

    #[test]
    fn azure_client_id_resolves_for_nodejs_only() {
        let r = registry();
        let name = param_names::WORKLOAD_IDENTITY_AZURE_CLIENT_ID;
        assert!(r.resolve(name).is_none());
        assert_eq!(
            r.resolve_for(Wrapper::NodeJs, name)
                .map(|d| d.canonical_name),
            Some(name)
        );
        for wrapper in [
            Wrapper::Python,
            Wrapper::Odbc,
            Wrapper::Jdbc,
            Wrapper::DotNet,
        ] {
            assert!(
                r.resolve_for(wrapper, name).is_none(),
                "{name} must not resolve for {wrapper:?}"
            );
        }
    }

    #[test]
    fn log_max_query_length_has_correct_defaults() {
        let r = registry();
        let def = r
            .resolve("log_max_query_length")
            .expect("log_max_query_length should be registered");
        assert_eq!(def.canonical_name, param_names::LOG_MAX_QUERY_LENGTH);
        assert_eq!(def.value_type, ValueType::Int);
        assert_eq!(def.scopes, &[ParamScope::Connection]);
        assert!(!def.mutable_after_connect);
        assert_eq!(def.default.unwrap(), DefaultValue::Int(80));
    }

    #[test]
    fn log_query_text_has_correct_defaults() {
        let r = registry();
        let def = r
            .resolve("log_query_text")
            .expect("log_query_text should be registered");
        assert_eq!(def.canonical_name, param_names::LOG_QUERY_TEXT);
        assert_eq!(def.value_type, ValueType::Bool);
        assert_eq!(def.additional_value_type, Some(ValueType::String));
        assert_eq!(def.scopes, &[ParamScope::Connection]);
        assert!(!def.mutable_after_connect);
        assert!(!def.sensitive);
        assert_eq!(def.default.unwrap(), DefaultValue::Bool(false));
    }

    #[test]
    fn log_query_parameters_has_correct_defaults() {
        let r = registry();
        let def = r
            .resolve("log_query_parameters")
            .expect("log_query_parameters should be registered");
        assert_eq!(def.canonical_name, param_names::LOG_QUERY_PARAMETERS);
        assert_eq!(def.value_type, ValueType::Bool);
        assert_eq!(def.additional_value_type, Some(ValueType::String));
        assert_eq!(def.scopes, &[ParamScope::Connection]);
        assert!(!def.mutable_after_connect);
        assert!(!def.sensitive);
        assert_eq!(def.default.unwrap(), DefaultValue::Bool(false));
    }

    #[test]
    fn log_query_text_resolves_uppercase_alias() {
        let r = registry();
        let def = r
            .resolve("LOG_QUERY_TEXT")
            .expect("LOG_QUERY_TEXT alias should resolve");
        assert_eq!(def.canonical_name, param_names::LOG_QUERY_TEXT);
    }

    #[test]
    fn log_query_parameters_resolves_uppercase_alias() {
        let r = registry();
        let def = r
            .resolve("LOG_QUERY_PARAMETERS")
            .expect("LOG_QUERY_PARAMETERS alias should resolve");
        assert_eq!(def.canonical_name, param_names::LOG_QUERY_PARAMETERS);
    }

    #[test]
    fn session_context_params_are_session_scoped_and_mutable_after_connect() {
        let r = registry();
        for key in ["database", "schema", "warehouse", "role"] {
            let d = r
                .resolve(key)
                .unwrap_or_else(|| panic!("expected registry entry for {key}"));
            assert_eq!(d.scopes, &[ParamScope::Session], "key {key}");
            assert!(d.mutable_after_connect, "key {key}");
        }
    }

    #[test]
    fn server_session_params_have_session_scope_and_login_metadata() {
        let r = registry();
        for (key, value_type) in [
            ("autocommit", ValueType::Bool),
            ("client_timestamp_type_mapping", ValueType::String),
            (
                "client_metadata_request_use_connection_ctx",
                ValueType::Bool,
            ),
            ("service_name", ValueType::String),
            ("gcs_use_downscoped_credential", ValueType::Bool),
            ("client_out_of_band_telemetry_enabled", ValueType::Bool),
        ] {
            let d = r
                .resolve_for(Wrapper::Odbc, key)
                .unwrap_or_else(|| panic!("expected ODBC registry entry for {key}"));
            assert_eq!(d.value_type, value_type, "key {key}");
            assert_eq!(d.scopes, &[ParamScope::Session], "key {key}");
            assert!(d.mutable_after_connect, "key {key}");
            assert!(d.is_sent_as_session_parameter(), "key {key}");
        }
        let timezone = r
            .resolve_for(Wrapper::Odbc, "timezone")
            .expect("expected ODBC registry entry for timezone");
        assert_eq!(timezone.value_type, ValueType::String);
        assert_eq!(
            timezone.scopes,
            &[ParamScope::Session, ParamScope::Statement]
        );
        assert!(timezone.mutable_after_connect);
        assert!(timezone.is_sent_as_session_parameter());
        assert!(timezone.send_as_query_parameter);
    }

    #[test]
    fn odbc_query_result_format_is_an_odbc_session_parameter() {
        let r = registry();
        assert!(r.resolve("odbc_query_result_format").is_none());
        let d = r
            .resolve_for(Wrapper::Odbc, "ODBC_QUERY_RESULT_FORMAT")
            .expect("ODBC_QUERY_RESULT_FORMAT should resolve for Odbc");
        assert_eq!(d.canonical_name, param_names::ODBC_QUERY_RESULT_FORMAT);
        assert_eq!(d.value_type, ValueType::String);
        assert_eq!(d.scopes, &[ParamScope::Session]);
        assert!(d.mutable_after_connect);
        assert!(d.is_sent_as_session_parameter());
        assert!(matches!(
            d.send_as_session_parameter,
            Some(SendAsSessionParameter::Exact)
        ));
        assert_eq!(
            d.canonical_name.as_str().to_ascii_uppercase(),
            "ODBC_QUERY_RESULT_FORMAT"
        );
        assert!(d.is_visible_to(Wrapper::Odbc));
        assert!(!d.is_visible_to(Wrapper::Python));
        assert!(!d.is_visible_to(Wrapper::Jdbc));
        assert!(!d.is_visible_to(Wrapper::NodeJs));
    }

    #[test]
    fn dotnet_query_result_format_is_a_dotnet_session_parameter() {
        let r = registry();
        assert!(r.resolve("dotnet_query_result_format").is_none());
        let d = r
            .resolve_for(Wrapper::DotNet, "DOTNET_QUERY_RESULT_FORMAT")
            .expect("DOTNET_QUERY_RESULT_FORMAT should resolve for DotNet");
        assert_eq!(d.canonical_name, param_names::DOTNET_QUERY_RESULT_FORMAT);
        assert_eq!(d.value_type, ValueType::String);
        assert_eq!(d.scopes, &[ParamScope::Session]);
        assert!(d.mutable_after_connect);
        assert!(matches!(
            d.send_as_session_parameter,
            Some(SendAsSessionParameter::Exact)
        ));
        assert!(d.is_visible_to(Wrapper::DotNet));
        assert!(!d.is_visible_to(Wrapper::Odbc));
        assert!(!d.is_visible_to(Wrapper::Python));
    }

    #[test]
    fn session_parameter_transport_excludes_statement_only_params() {
        for d in registry().all_params() {
            if d.is_statement_only() {
                assert!(
                    !d.is_sent_as_session_parameter(),
                    "key {}",
                    d.canonical_name
                );
            }
        }
    }

    #[test]
    fn login_session_parameters_use_server_names() {
        let r = registry();
        for (key, wire_name) in [
            ("query_tag", "QUERY_TAG"),
            ("CLIENT_PREFETCH_THREADS", "CLIENT_PREFETCH_THREADS"),
            ("CLIENT_SESSION_KEEP_ALIVE", "CLIENT_SESSION_KEEP_ALIVE"),
            (
                "validate_default_parameters",
                "CLIENT_VALIDATE_DEFAULT_PARAMETERS",
            ),
        ] {
            let d = r
                .resolve(key)
                .unwrap_or_else(|| panic!("expected registry entry for {key}"));
            assert!(d.is_sent_as_session_parameter(), "key {key}");
            if matches!(key, "CLIENT_PREFETCH_THREADS" | "CLIENT_SESSION_KEEP_ALIVE") {
                assert!(d.default.is_none(), "key {key}");
            }
            let wire = match d.send_as_session_parameter {
                Some(SendAsSessionParameter::Aliased { alias }) => alias.to_ascii_uppercase(),
                Some(SendAsSessionParameter::Exact | SendAsSessionParameter::Clamped { .. }) => {
                    d.canonical_name.as_str().to_ascii_uppercase()
                }
                None => panic!("expected a login session parameter for {key}"),
            };
            assert_eq!(wire, wire_name, "key {key}");
        }
    }

    #[test]
    fn query_parameters_are_statement_scoped_registry_entries() {
        let mut names = Vec::new();
        for def in registry().all_params() {
            if !def.send_as_query_parameter {
                continue;
            }
            assert!(def.is_statement_scoped(), "key {}", def.canonical_name);
            names.push(def.canonical_name);
        }
        names.sort_unstable();
        assert_eq!(
            names,
            [
                param_names::MULTI_STATEMENT_COUNT,
                param_names::QUERY_TAG,
                param_names::TIMEZONE,
            ]
        );
    }

    #[test]
    fn secondary_roles_is_connection_scoped_and_immutable_after_connect() {
        let r = registry();
        let d = r
            .resolve("secondary_roles")
            .expect("expected registry entry for secondary_roles");
        assert_eq!(d.scopes, &[ParamScope::Connection]);
        assert!(!d.mutable_after_connect);
        assert_eq!(d.value_type, ValueType::String);
    }

    #[test]
    fn map_to_long_varchar_is_odbc_only_connection_int() {
        let r = registry();
        assert!(r.resolve("map_to_long_varchar").is_none());
        let d = r
            .resolve_for(Wrapper::Odbc, "MapToLongVarchar")
            .expect("MapToLongVarchar should resolve for Odbc");
        assert_eq!(d.canonical_name, param_names::MAP_TO_LONG_VARCHAR);
        assert_eq!(d.scopes, &[ParamScope::Connection]);
        assert!(!d.mutable_after_connect);
        assert_eq!(d.value_type, ValueType::Int);
        assert_eq!(d.default, Some(DefaultValue::Int(-1)));
        assert!(d.is_visible_to(Wrapper::Odbc));
        assert!(!d.is_visible_to(Wrapper::Python));
        assert!(!d.is_visible_to(Wrapper::Jdbc));
    }

    #[test]
    fn put_compress_level_is_odbc_only_connection_int() {
        let r = registry();
        assert!(r.resolve("put_compress_level").is_none());
        let d = r
            .resolve_for(Wrapper::Odbc, "PUT_COMPRESSLV")
            .expect("PUT_COMPRESSLV should resolve for Odbc");
        assert_eq!(d.canonical_name, param_names::PUT_COMPRESS_LEVEL);
        assert_eq!(d.scopes, &[ParamScope::Connection]);
        assert!(d.mutable_after_connect);
        assert_eq!(d.value_type, ValueType::Int);
        assert!(d.is_visible_to(Wrapper::Odbc));
        assert!(!d.is_visible_to(Wrapper::Python));
        assert!(!d.is_visible_to(Wrapper::Jdbc));
    }

    #[test]
    fn platform_detection_timeout_seconds_is_python_only_connection_double() {
        let r = registry();
        assert!(r.resolve("platform_detection_timeout_seconds").is_none());
        let d = r
            .resolve_for(Wrapper::Python, "platform_detection_timeout_seconds")
            .expect("platform_detection_timeout_seconds should resolve for Python");
        assert_eq!(
            d.canonical_name,
            param_names::PLATFORM_DETECTION_TIMEOUT_SECONDS
        );
        assert_eq!(d.scopes, &[ParamScope::Connection]);
        assert!(!d.mutable_after_connect);
        assert_eq!(d.value_type, ValueType::Double);
        assert!(d.is_visible_to(Wrapper::Python));
        assert!(!d.is_visible_to(Wrapper::Odbc));
        assert!(!d.is_visible_to(Wrapper::Jdbc));
        assert!(!d.is_visible_to(Wrapper::NodeJs));
    }

    #[test]
    fn put_tempdir_is_odbc_only_connection_string() {
        let r = registry();
        assert!(r.resolve("put_tempdir").is_none());
        let d = r
            .resolve_for(Wrapper::Odbc, "PUT_TEMPDIR")
            .expect("PUT_TEMPDIR should resolve for Odbc");
        assert_eq!(d.canonical_name, param_names::PUT_TEMPDIR);
        assert_eq!(d.scopes, &[ParamScope::Connection]);
        assert!(d.mutable_after_connect);
        assert_eq!(d.value_type, ValueType::String);
        assert!(d.is_visible_to(Wrapper::Odbc));
        assert!(!d.is_visible_to(Wrapper::Python));
        assert!(!d.is_visible_to(Wrapper::Jdbc));
    }

    #[test]
    fn proxy_params_have_correct_metadata() {
        let r = registry();
        for key in [
            "proxy_host",
            "proxy_port",
            "proxy_scheme",
            "proxy_user",
            "proxy_password",
            "no_proxy",
            "proxy",
            "use_proxy_env",
            "allow_empty_proxy",
        ] {
            let d = r
                .resolve(key)
                .unwrap_or_else(|| panic!("expected registry entry for {key}"));
            assert_eq!(d.scopes, &[ParamScope::Connection], "key {key}");
            assert!(!d.mutable_after_connect, "key {key}");
        }
        let port = r.resolve("proxy_port").unwrap();
        assert_eq!(port.value_type, ValueType::Int);
        let pw = r.resolve("proxy_password").unwrap();
        assert!(pw.sensitive, "proxy_password must be marked sensitive");
        let proxy = r.resolve("proxy").unwrap();
        assert!(
            proxy.sensitive,
            "proxy URL must be sensitive (may contain creds)"
        );
        let host = r.resolve("proxy_host").unwrap();
        assert!(!host.sensitive);
        // PROXY must NOT alias proxy_host: their formats differ (URL vs hostname).
        assert_eq!(
            r.resolve("PROXY").unwrap().canonical_name,
            param_names::PROXY
        );
    }

    #[test]
    fn resolve_for_prefers_wrapper_scoped_alias() {
        let r = registry();
        let def = r
            .resolve_for(Wrapper::Odbc, "LOGIN_TIMEOUT")
            .expect("ODBC LOGIN_TIMEOUT should resolve");
        assert_eq!(def.canonical_name, param_names::AUTHENTICATION_TIMEOUT);
        assert_eq!(
            r.canonical_name_for(Wrapper::Odbc, "LOGIN_TIMEOUT"),
            Some(param_names::AUTHENTICATION_TIMEOUT)
        );
    }

    #[test]
    fn resolve_for_falls_back_to_canonical_index() {
        let r = registry();
        for wrapper in [Wrapper::Jdbc, Wrapper::Python] {
            let def = r
                .resolve_for(wrapper, "LOGIN_TIMEOUT")
                .unwrap_or_else(|| panic!("{wrapper:?} LOGIN_TIMEOUT should resolve"));
            assert_eq!(
                def.canonical_name,
                param_names::LOGIN_TIMEOUT,
                "{wrapper:?} LOGIN_TIMEOUT should map to login_timeout"
            );
        }
        // Global resolve (no wrapper) still gets login_timeout via the canonical
        // name match — `LOGIN_TIMEOUT` is no longer a stored alias.
        assert_eq!(
            r.resolve("LOGIN_TIMEOUT").map(|d| d.canonical_name),
            Some(param_names::LOGIN_TIMEOUT)
        );
        // Canonical names fall back to the global index for every wrapper.
        for wrapper in [Wrapper::Odbc, Wrapper::Jdbc, Wrapper::Python] {
            assert_eq!(
                r.resolve_for(wrapper, "account").map(|d| d.canonical_name),
                Some(param_names::ACCOUNT),
                "{wrapper:?}"
            );
        }
        // `SERVER` is the legacy ODBC DSN spelling and ODBC-only: JDBC carries the
        // host in the URL and the legacy Python connector has no `server` kwarg.
        // The wrapper-agnostic `resolve` never sees it.
        assert_eq!(
            r.resolve_for(Wrapper::Odbc, "SERVER")
                .map(|d| d.canonical_name),
            Some(param_names::HOST)
        );
        for wrapper in [Wrapper::Jdbc, Wrapper::Python] {
            assert!(
                r.resolve_for(wrapper, "SERVER").is_none(),
                "{wrapper:?} must not resolve the ODBC-only SERVER spelling"
            );
        }
        assert!(r.resolve("SERVER").is_none());
    }

    #[test]
    fn wrapper_scoped_alias_names_are_unique_per_wrapper() {
        // Same-name → different-canonical within one registration class is an
        // authoring error. Globals and (wrapper, name) scoped entries live in
        // separate indexes, so one spelling may be both a canonical/global name and
        // a scoped alias for a different param: `LOGIN_TIMEOUT` is the canonical
        // `login_timeout`, and an Odbc-scoped alias of `authentication_timeout`.
        let mut global: HashMap<String, ParamKey> = HashMap::new();
        let mut scoped: HashMap<(Wrapper, String), ParamKey> = HashMap::new();
        for param in registry().all_params() {
            let canon = param.canonical_name;
            let gkey = canon.as_str().to_ascii_lowercase();
            if let Some(prev) = global.insert(gkey, canon) {
                panic!("duplicate canonical registration: {canon:?} and {prev:?}");
            }
            for alias in param.aliases {
                let key = alias.name.to_ascii_lowercase();
                match alias.wrapper {
                    None => {
                        if let Some(prev) = global.insert(key, canon) {
                            assert_eq!(
                                prev, canon,
                                "global alias {:?} maps to both {prev:?} and {canon:?}",
                                alias.name
                            );
                        }
                    }
                    Some(wrapper) => {
                        if let Some(prev) = scoped.insert((wrapper, key), canon) {
                            assert_eq!(
                                prev, canon,
                                "scoped alias {:?} for {wrapper:?} maps to both {prev:?} and {canon:?}",
                                alias.name
                            );
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn is_auth_for_flags_credential_and_oauth_params() {
        let r = registry();
        // Canonical names, ODBC wire spellings, and mixed case all resolve to
        // the same `auth` verdict — core echoes canonical names, wrappers see
        // the SCREAMING_SNAKE DSN aliases.
        for key in [
            "user",
            "USER",
            "UID",
            "password",
            "PWD",
            "authenticator",
            "private_key",
            "PRIV_KEY_BASE64",
            "private_key_file",
            "PRIV_KEY_FILE",
            "private_key_password",
            "PRIV_KEY_FILE_PWD",
            "token",
            "TOKEN",
            // The path is not the credential, but supplying it is how the
            // caller presents one, so a bad path is an auth failure.
            "token_file_path",
            "oauth_client_id",
            "OAUTH_CLIENT_SECRET",
            "oauth_credentials_in_body",
        ] {
            assert!(
                r.is_auth_for(Wrapper::Odbc, key),
                "{key} should be classified as an auth parameter"
            );
        }

        // Every OAuth and WIF parameter is an auth parameter.
        for def in r.all_params() {
            if def.canonical_name.as_str().starts_with("oauth_")
                || def
                    .canonical_name
                    .as_str()
                    .starts_with("workload_identity_")
            {
                assert!(
                    def.auth,
                    "{} should be an auth parameter",
                    def.canonical_name
                );
            }
        }

        // Non-credential connection params and unknown keys are not auth.
        for key in [
            "account",
            "host",
            "SERVER",
            "warehouse",
            "crl_check_mode",
            "proxy_password",
            "jwt_timeout",
            "JWT_TIMEOUT",
            "totally_unknown_key",
        ] {
            assert!(
                !r.is_auth_for(Wrapper::Odbc, key),
                "{key} should not be classified as an auth parameter"
            );
        }
    }

    #[test]
    fn logical_type_for_tags_url_params_and_leaves_others_plain() {
        let r = registry();
        for key in [
            "server_url",
            "authenticator",
            "OAUTH_AUTHORIZATION_URL",
            "OAUTH_TOKEN_REQUEST_URL",
            "OAUTH_REDIRECT_URI",
            "WORKLOAD_IDENTITY_ENTRA_RESOURCE",
            "proxy",
            "PROXY",
        ] {
            assert_eq!(
                r.logical_type_for(Wrapper::Odbc, key),
                LogicalType::Url,
                "{key} should be LogicalType::Url"
            );
        }
        for key in [
            "account",
            "password",
            "OAUTH_CLIENT_SECRET",
            "totally_unknown",
        ] {
            assert_eq!(
                r.logical_type_for(Wrapper::Odbc, key),
                LogicalType::Unspecified,
                "{key} should be LogicalType::Unspecified"
            );
        }
    }
}
