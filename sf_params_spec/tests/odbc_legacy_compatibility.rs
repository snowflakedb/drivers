use std::collections::HashSet;

use sf_params_spec::{ParamKey, Wrapper, param_names, registry};

/// Accepted connection-string keys from snowflake-odbc
/// `SFConnection::initAcceptedConnectionKeys` and `SF_SESSION_PARAMETERS`,
/// plus `Snowflake.h` keys `SFConnection` still reads from the connection
/// map (`CLIENT_CONFIG_FILE`).
///
/// `(dsn_key, canonical)` — `resolve_for(Odbc, dsn_key)` returns that name.
const SUPPORTED_LEGACY_ODBC_DSN_KEYS: &[(&str, ParamKey)] = &[
    ("APPLICATION", param_names::APPLICATION),
    ("SERVER", param_names::HOST),
    ("PORT", param_names::PORT),
    ("UID", param_names::USER),
    ("PWD", param_names::PASSWORD),
    ("TOKEN", param_names::TOKEN),
    ("AUTHENTICATOR", param_names::AUTHENTICATOR),
    ("PASSCODE", param_names::PASSCODE),
    ("PASSCODEINPASSWORD", param_names::PASSCODE_IN_PASSWORD),
    ("ACCOUNT", param_names::ACCOUNT),
    ("DATABASE", param_names::DATABASE),
    ("SCHEMA", param_names::SCHEMA),
    ("WAREHOUSE", param_names::WAREHOUSE),
    ("ROLE", param_names::ROLE),
    ("SSL", param_names::SSL),
    ("LOGIN_TIMEOUT", param_names::AUTHENTICATION_TIMEOUT),
    ("QUERY_TIMEOUT", param_names::QUERY_TIMEOUT),
    ("JWT_TIMEOUT", param_names::JWT_TIMEOUT),
    ("PRIV_KEY_FILE", param_names::PRIVATE_KEY_FILE),
    ("PRIV_KEY_FILE_PWD", param_names::PRIVATE_KEY_PASSWORD),
    ("PROXY", param_names::PROXY),
    ("NO_PROXY", param_names::NO_PROXY),
    (
        "CLIENT_STORE_TEMPORARY_CREDENTIAL",
        param_names::CLIENT_STORE_TEMPORARY_CREDENTIAL,
    ),
    ("PUT_FASTFAIL", param_names::PUT_FASTFAIL),
    ("GET_FASTFAIL", param_names::GET_FASTFAIL),
    ("PUT_COMPRESSLV", param_names::PUT_COMPRESS_LEVEL),
    ("PUT_TEMPDIR", param_names::PUT_TEMPDIR),
    ("PUT_MAXRETRIES", param_names::PUT_GET_MAX_ATTEMPTS),
    ("GET_MAXRETRIES", param_names::PUT_GET_MAX_ATTEMPTS),
    ("SecondaryRoles", param_names::SECONDARY_ROLES),
    ("ProxyWithEnv", param_names::USE_PROXY_ENV),
    (
        "disableQueryContextCache",
        param_names::DISABLE_QUERY_CONTEXT_CACHE,
    ),
    ("includeRetryReason", param_names::INCLUDE_RETRY_REASON),
    ("MaxHttpRetries", param_names::RETRY_MAX_ATTEMPTS),
    ("AllowEmptyProxy", param_names::ALLOW_EMPTY_PROXY),
    ("UseCurrentCatalog", param_names::USE_CURRENT_CATALOG),
    (
        "enable_connection_diag",
        param_names::ENABLE_CONNECTION_DIAG,
    ),
    (
        "connection_diag_log_path",
        param_names::CONNECTION_DIAG_LOG_PATH,
    ),
    (
        "connection_diag_allowlist_path",
        param_names::CONNECTION_DIAG_ALLOWLIST_PATH,
    ),
    (
        "OAUTH_AUTHORIZATION_URL",
        param_names::OAUTH_AUTHORIZATION_URL,
    ),
    (
        "OAUTH_TOKEN_REQUEST_URL",
        param_names::OAUTH_TOKEN_REQUEST_URL,
    ),
    ("OAUTH_CLIENT_ID", param_names::OAUTH_CLIENT_ID),
    ("OAUTH_CLIENT_SECRET", param_names::OAUTH_CLIENT_SECRET),
    ("OAUTH_REDIRECT_URI", param_names::OAUTH_REDIRECT_URI),
    ("OAUTH_SCOPE", param_names::OAUTH_SCOPE),
    (
        "OAUTH_ENABLE_SINGLE_USE_REFRESH_TOKENS",
        param_names::OAUTH_ENABLE_SINGLE_USE_REFRESH_TOKENS,
    ),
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
    ("PRIV_KEY_BASE64", param_names::PRIVATE_KEY),
    ("PRIV_KEY_PWD", param_names::PRIVATE_KEY_PASSWORD),
    ("LOG_QUERY_TEXT", param_names::LOG_QUERY_TEXT),
    ("LOG_QUERY_PARAMETERS", param_names::LOG_QUERY_PARAMETERS),
    (
        "CLIENT_SESSION_KEEP_ALIVE",
        param_names::CLIENT_SESSION_KEEP_ALIVE,
    ),
    (
        "CLIENT_SESSION_KEEP_ALIVE_HEARTBEAT_FREQUENCY",
        param_names::CLIENT_SESSION_KEEP_ALIVE_HEARTBEAT_FREQUENCY,
    ),
    ("QUERY_TAG", param_names::QUERY_TAG),
    (
        "CLIENT_PREFETCH_THREADS",
        param_names::CLIENT_PREFETCH_THREADS,
    ),
    ("TIMEZONE", param_names::TIMEZONE),
    ("AUTOCOMMIT", param_names::AUTOCOMMIT),
    (
        "CLIENT_TIMESTAMP_TYPE_MAPPING",
        param_names::CLIENT_TIMESTAMP_TYPE_MAPPING,
    ),
    (
        "CLIENT_METADATA_REQUEST_USE_CONNECTION_CTX",
        param_names::CLIENT_METADATA_REQUEST_USE_CONNECTION_CTX,
    ),
    ("SERVICE_NAME", param_names::SERVICE_NAME),
    (
        "GCS_USE_DOWNSCOPED_CREDENTIAL",
        param_names::GCS_USE_DOWNSCOPED_CREDENTIAL,
    ),
    (
        "CLIENT_OUT_OF_BAND_TELEMETRY_ENABLED",
        param_names::CLIENT_OUT_OF_BAND_TELEMETRY_ENABLED,
    ),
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
    ("TRACING", param_names::TRACING),
    ("CPTIMEOUT", param_names::CPTIMEOUT),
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
    ("DisableOCSPCheck", param_names::DISABLE_OCSP_CHECK),
    ("OCSP_FAIL_OPEN", param_names::OCSP_FAIL_OPEN),
    ("CRL_CHECK", param_names::CRL_CHECK),
    ("CRL_ADVISORY", param_names::CRL_ADVISORY),
    (
        "CRL_ALLOW_NO_CRL",
        param_names::CRL_ALLOW_CERTIFICATES_WITHOUT_CRL_URL,
    ),
    ("CRL_DISK_CACHING", param_names::CRL_ENABLE_DISK_CACHING),
    ("CRL_MEMORY_CACHING", param_names::CRL_ENABLE_MEMORY_CACHING),
    ("CRL_DOWNLOAD_TIMEOUT", param_names::CRL_HTTP_TIMEOUT),
    ("DEFAULT_VARCHAR_SIZE", param_names::DEFAULT_VARCHAR_SIZE),
    ("DEFAULT_BINARY_SIZE", param_names::DEFAULT_BINARY_SIZE),
    ("MapToLongVarchar", param_names::MAP_TO_LONG_VARCHAR),
    ("TRANSLATE", param_names::TRANSLATE),
];

/// Accepted by snowflake-odbc but not a registry parameter. Grouped by why
/// the key stays out of the registry.
const UNSUPPORTED_LEGACY_ODBC_DSN_KEYS: &[&str] = &[
    // Documented GA keys with no matching registry parameter yet.
    "ValidateSessionParam",
    "GET_SIZE_THRESHOLD",
    "ODBC_SCHEMA_CACHING",
    "OUT_OF_RANGE_TIMESTAMP_EXCEPTION",
    "EnableDescribeDirectExec",
    // Boolean 403-retry switch. The new driver retries extra statuses via
    // `retry_extra_status_codes` (BD#146).
    "RetryOn403",
    // Client-only TIMESTAMP COLUMN_SIZE toggle. The new driver always
    // reports 29 (BD#151).
    "ODBC_USE_STANDARD_TIMESTAMP_COLUMNSIZE",
    // Legacy DSN spellings that do not resolve as ODBC aliases.
    "RetryTimeout",
    // Login-only retry cap. `retry_max_attempts` is global (BD#145).
    "MAX_CON_RETRY_ATTEMPTS",
    "BROWSER_RESPONSE_TIMEOUT",
    "disableSamlUrlCheck",
    "singleAuthenticationPrompt",
    "CLIENT_REQUEST_MFA_TOKEN",
    "CABundleFile",
    // Documented `NETWORK_TIMEOUT`. The legacy driver accepted the key;
    // its `getNetworkTimeout()` reader is unused today.
    "NETWORK_TIMEOUT",
    // Hidden WIF, console-login, and platform-detection knobs.
    "JWT_CNXN_WAIT_TIME",
    "WORKLOAD_IDENTITY_HOST_KEY",
    "disableConsoleLogin",
    "disablePlatformDetection",
    "platformDetectionTimeoutMs",
    // Hidden stage-bind safeguard not registered (no 1:1 UD equivalent).
    "StageBindCompressLevel",
];

#[test]
fn test_odbc_legacy_compatibility() {
    let r = registry();
    let mut seen = HashSet::new();
    let mut missing = Vec::new();
    let mut wrong_canonical = Vec::new();
    let mut unexpected = Vec::new();

    for (key, canonical) in SUPPORTED_LEGACY_ODBC_DSN_KEYS {
        assert!(
            seen.insert(key.to_ascii_lowercase()),
            "duplicate legacy DSN key {key:?}"
        );
        match r.resolve_for(Wrapper::Odbc, key) {
            Some(def) if def.canonical_name == *canonical => {}
            Some(def) => wrong_canonical.push((*key, def.canonical_name, *canonical)),
            None => missing.push(*key),
        }
    }

    for key in UNSUPPORTED_LEGACY_ODBC_DSN_KEYS {
        assert!(
            seen.insert(key.to_ascii_lowercase()),
            "duplicate legacy DSN key {key:?}"
        );
        if let Some(def) = r.resolve_for(Wrapper::Odbc, key) {
            unexpected.push((*key, def.canonical_name));
        }
    }

    assert!(
        missing.is_empty() && wrong_canonical.is_empty() && unexpected.is_empty(),
        "legacy ODBC DSN keys not respected by the param registry:\n\
         unresolved: {missing:?}\n\
         wrong canonical (key, actual, expected): {wrong_canonical:?}\n\
         unexpectedly resolved (key, canonical): {unexpected:?}"
    );
}
