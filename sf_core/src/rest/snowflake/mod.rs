#![allow(clippy::result_large_err)]
pub mod async_exec;
mod auth;
mod browser;
mod error_context;
pub(crate) use error_context::SnowflakeErrorContext;
mod external_browser;
pub mod heartbeat;
pub mod logout;
mod native_okta;
mod oauth;
pub mod prompt_lock;
pub mod workload_identity;
pub(crate) use external_browser::BrowserOpenFn;
/// Re-export of the browser-launcher closure type so that
/// `crate::config::rest_parameters::OAuthAuthorizationCodeConfig` can
/// carry a `Arc<dyn Fn() -> BrowserLaunchFn + Send + Sync>` factory
/// without reaching into the private `oauth` module hierarchy.
pub(crate) use oauth::BrowserLaunchFn;
pub(crate) use oauth::LaunchOutcome;
/// Re-exported under `cfg(any(test, feature = "test-utils"))` so e2e
/// tests can derive the OAuth token-cache key host without
/// reimplementing the Python-style `urlparse(token_request_url).hostname`
/// fallback chain. Production builds do not expose this helper.
#[cfg(any(test, feature = "test-utils"))]
pub use oauth::host_from_token_url;
pub mod query_context_cache;
pub mod query_request;
pub mod query_response;
pub mod sql_state;
pub mod telemetry;

use std::collections::HashMap;

use crate::auth::{AuthError, Credentials, create_credentials, load_key_pair_jwt};
use crate::config::param_store::ParamStore;
use crate::config::rest_parameters::ClientInfo;
use crate::config::rest_parameters::{LoginMethod, LoginParameters, QueryParameters};
use crate::config::retry::RetryPolicy;
use crate::config::settings::Setting;
use crate::crl::ConnectionCrl;
use crate::crl::config::CertRevocationCheckMode;
use crate::crypto::dpop::DPoPKey;
use crate::http::dpop::{self, DPoPBinding, DPoPSessionKey};
use crate::http::retry::{
    HttpContext, HttpError, LastStatus, RetryState, TransportSnafu, execute_with_retry,
    execute_with_retry_state,
};
use crate::logging::url_for_log;
use crate::rest::snowflake::auth::{
    AuthRequest, AuthRequestClientCapabilities, AuthRequestClientEnvironment, AuthRequestData,
    AuthResponse, authenticator,
};
use crate::rest::snowflake::external_browser::{
    DefaultBrowserOpener, FnBrowserOpener, external_browser_authenticate,
};
use crate::rest::snowflake::native_okta::fetch_native_okta_saml;
use crate::sensitive::SensitiveString;
use crate::tls::RootStoreProvider;
use crate::tls::aws_http_client::AwsSdkReqwestClient;
use crate::tls::client::create_tls_client_with_proxy_prepared;
use crate::tls::error::TlsError;
use crate::token_cache::{CacheKey, TokenCache, TokenType, normalize_identifier, normalize_url};
use reqwest::{self, Method, StatusCode, header};
use serde::de::Deserialize as _;
use serde_json;
use serde_json::value::RawValue;
use snafu::{IntoError, Location, OptionExt, ResultExt, Snafu};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tracing;
use url::Url;
use uuid::Uuid;

fn url_origin_matches(a: &Url, b: &Url) -> bool {
    a.scheme() == b.scheme()
        && a.host_str() == b.host_str()
        && a.port_or_known_default() == b.port_or_known_default()
}

pub(crate) const QUERY_REQUEST_PATH: &str = "/queries/v1/query-request";
const ABORT_REQUEST_PATH: &str = "/queries/v1/abort-request";
const TOKEN_REQUEST_PATH: &str = "/session/token-request";

/// Send an HTTP request with retry and return `(StatusCode, body_text)`.
///
/// Shared by `native_okta` and `external_browser` authentication flows.
async fn request_text_with_retry(
    build: impl Fn() -> reqwest::RequestBuilder,
    http_ctx: &HttpContext,
    policy: &RetryPolicy,
) -> Result<(StatusCode, String), HttpError> {
    execute_with_retry(build, http_ctx, policy, |resp| async move {
        let status = resp.status();
        let text = resp.text().await.context(TransportSnafu)?;
        Ok((status, text))
    })
    .await
}

// ─── Snowflake GS protocol error codes ───────────────────────────────────────
/// GS error code returned when a running query has been canceled (server-side
/// abort, statement timeout, or `SQLCancel`). The query-request / result
/// response carries this code so the ODBC wrapper can classify the failure as a
/// cancellation (ODBC `HY008`) rather than a generic error — see
/// `odbc/src/api/error.rs`. Matches the reference driver's
/// `Statement::S_QUERY_CANCELED`.
pub const QUERY_CANCELED: i32 = 604;
/// GS error code returned for a missing or unauthorized object.
pub const OBJECT_NOT_FOUND: i32 = 2003;
/// GS error code returned when a SHOW command has no matching object.
pub const SHOW_NO_MATCH: i32 = 2043;
/// GS error code returned when a shared database is no longer available.
pub const SHARED_DATABASE_UNAVAILABLE: i32 = 3030;
/// GS error code returned when a session no longer exists on the server.
/// Logout callers treat this as success — the goal (an invalidated session) is achieved.
pub const SESSION_GONE: i32 = 390111;
/// GS error code returned when the session exists but is closed (logout).
/// A later RENEW or query cannot revive it.
pub const SESSION_CLOSED: i32 = 390117;
/// GS error code returned when the session token has expired.
/// The caller must use the master token to obtain a fresh session token and retry.
pub const SESSION_TOKEN_EXPIRED: i32 = 390112;
/// GS error code returned when the master token could not be found on the
/// server. Same terminal handling as [`MASTER_TOKEN_EXPIRED`]. Matches
/// legacy's `MASTER_TOKEN_NOTFOUND_GS_CODE` (`network.py`); JDBC has the
/// equivalent case under the same numeric value.
pub const MASTER_TOKEN_NOT_FOUND: i32 = 390113;
/// GS error code returned when the master token has expired.
/// Full re-authentication is required; the session can never be renewed.
pub const MASTER_TOKEN_EXPIRED: i32 = 390114;
/// GS error code returned when the master token is invalid. Same terminal
/// handling as [`MASTER_TOKEN_EXPIRED`]. Matches legacy's
/// `MASTER_TOKEN_INVALD_GS_CODE` (sic — legacy's own constant misspells
/// "invalid") (`network.py`).
pub const MASTER_TOKEN_INVALID: i32 = 390115;
/// GS codes that mean the master token can never be renewed — not found,
/// expired, or invalid.
const MASTER_TOKEN_TERMINAL_CODES: [i32; 3] = [
    MASTER_TOKEN_NOT_FOUND,
    MASTER_TOKEN_EXPIRED,
    MASTER_TOKEN_INVALID,
];
pub(crate) fn is_unrecoverable_session(code: i32) -> bool {
    matches!(code, SESSION_GONE | SESSION_CLOSED)
}
/// Whether `err` is an ordinary failed query or heartbeat whose GS code means
/// the session cannot be recovered. Those answers have no `RestError` variant
/// of their own.
pub(crate) fn reports_session_gone(err: &RestError) -> bool {
    let code = match err {
        RestError::QueryFailed { code, .. } => *code,
        RestError::Heartbeat { code, .. } => Some(*code),
        _ => return false,
    };
    code.is_some_and(is_unrecoverable_session)
}
/// GS error code returned when the OAuth access token presented at login is
/// invalid. Treated cross-driver as a signal to evict the cached access
/// token and replay the OAuth flow.
pub const OAUTH_ACCESS_TOKEN_INVALID: i32 = 390303;
/// GS error code returned when the OAuth access token presented at login has
/// expired. Same eviction-and-retry behavior as
/// [`OAUTH_ACCESS_TOKEN_INVALID`].
pub const OAUTH_ACCESS_TOKEN_EXPIRED: i32 = 390318;
/// GS error code returned when the OAuth access token is bound to a
/// different Snowflake user than the one requested on the connection.
pub const OAUTH_USERNAMES_MISMATCH: i32 = 390309;
/// GS error code returned when the OAuth access token is bound to a
/// different role than the one requested on the connection.
pub const OAUTH_ROLENAME_MISMATCH: i32 = 390321;
/// GS error codes that indicate the cached OAuth access token (and any
/// DPoP-bundled cache entry) must be evicted, after which the login is
/// retried once. Mirrors JDBC/Go's `refreshOAuthTokenErrorCodes` set.
const OAUTH_REFRESH_ERROR_CODES: [i32; 2] =
    [OAUTH_ACCESS_TOKEN_INVALID, OAUTH_ACCESS_TOKEN_EXPIRED];
/// GS error codes that mean the presented OAuth token does not belong to
/// the requested user or role. For Authorization Code these are terminal:
/// every cached credential for that key is removed and the browser is not
/// opened again on the same attempt.
const OAUTH_IDENTITY_MISMATCH_ERROR_CODES: [i32; 2] =
    [OAUTH_USERNAMES_MISMATCH, OAUTH_ROLENAME_MISMATCH];
/// GS error codes that reject the presented credentials outright (bad
/// username/password, invalid JWT). These warrant SQLSTATE `28000` (invalid
/// authorization) rather than the generic connection-failure SQLSTATE.
/// Mirrors `CREDENTIAL_REJECTION_GS_CODES` in the legacy Python connector's
/// `network.py` (SNOW-3775156), which is where the raw-code passthrough this
/// list supports originated.
pub const CREDENTIAL_REJECTION_GS_CODES: [i32; 9] = [
    390100, // AUTHORIZATION_FAILURE
    390144, // JWT_TOKEN_INVALID
    394300, // JWT_TOKEN_INVALID
    394301, // JWT_TOKEN_EXPIRED
    394302, // JWT_TOKEN_NOT_YET_VALID
    394303, // JWT_TOKEN_INVALID_EXPIRATION_TIME
    394304, // JWT_TOKEN_INVALID_PUBLIC_KEY_FINGERPRINT_MISMATCH
    394305, // JWT_TOKEN_INVALID_ALGORITHM
    394306, // JWT_TOKEN_INVALID_FORMAT
];
/// ANSI SQLSTATE for "invalid authorization specification", used for
/// [`CREDENTIAL_REJECTION_GS_CODES`]. Mirrors `SQLSTATE_AUTHORIZATION_FAILURE`
/// in the legacy Python connector's `sqlstate.py`.
pub const SQLSTATE_AUTHORIZATION_FAILURE: &str = "28000";
/// ANSI SQLSTATE for "connection exception: connection does not exist" —
/// used for session-token expiry (`390112`) and for terminal, non-renewable
/// authentication states (master-token expiry, reauth-shaped login failures)
/// that are not a credential rejection. The credentials themselves were not
/// rejected, so `SQLSTATE_AUTHORIZATION_FAILURE` (class 28) would
/// misclassify it. Mirrors `SQLSTATE_CONNECTION_WAS_NOT_ESTABLISHED`
/// in the legacy Python connector's `sqlstate.py`.
pub const SQLSTATE_CONNECTION_WAS_NOT_ESTABLISHED: &str = "08001";
/// ODBC/ANSI SQLSTATE for a driver-enforced query or cancel timeout (`HYT00`).
pub const SQLSTATE_TIMEOUT_EXPIRED: &str = "HYT00";
/// Sentinel for a GS `code` the server omitted or sent as a non-numeric
/// value — not a real GS error code. Produced by [`parse_gs_code_or_unavailable`]
/// when [`try_parse_gs_code`] returns [`None`].
pub const GS_CODE_UNAVAILABLE: i32 = -1;

pub(crate) fn try_parse_gs_code(code: Option<&str>) -> Option<i32> {
    code.and_then(|code| code.parse::<i32>().ok())
}

pub(crate) fn parse_gs_code_or_unavailable(code: Option<&str>) -> i32 {
    try_parse_gs_code(code).unwrap_or(GS_CODE_UNAVAILABLE)
}

#[derive(Debug, Clone, Copy)]
pub struct TokenExpiry {
    pub monotonic: Instant,
    pub epoch_ms: i64,
}

impl TokenExpiry {
    pub fn from_duration(duration: Duration) -> Self {
        Self {
            monotonic: Instant::now() + duration,
            epoch_ms: current_epoch_millis() + duration.as_millis() as i64,
        }
    }
}

/// Session tokens returned from login, used for authentication and refresh
#[derive(Debug, Clone)]
pub struct SessionTokens {
    /// Token used to authenticate API requests
    pub session_token: SensitiveString,
    /// Token used to refresh an expired session token.
    ///
    /// Empty when login produced no master token (`PAT_WITH_EXTERNAL_SESSION`).
    /// Renewal authentication and callers that surface the token use
    /// [`Self::master_token_for_renewal`], which returns `None` for that empty value.
    pub master_token: SensitiveString,
    /// Server-assigned session ID. `None` when the server has not reported one
    /// for these tokens, which is the state the session-token bypass holds them
    /// in until its RENEW returns.
    pub session_id: Option<i64>,
    /// When the session token expires
    pub session_expires_at: Option<TokenExpiry>,
    /// When the master token expires (after this, full re-auth is needed)
    pub master_expires_at: Option<TokenExpiry>,
    /// Configured master-token TTL as returned by the server (`masterValidityInSeconds`).
    /// Unlike the remaining time derived from `master_expires_at`, this does not shrink
    /// as the token ages, so it is the right input for heartbeat-cadence computation.
    pub master_validity: Option<std::time::Duration>,
}

/// Result of a successful login to Snowflake
#[derive(Debug)]
pub struct LoginResult {
    /// Session tokens for authentication and refresh
    pub tokens: SessionTokens,
    /// Session parameters returned by the server
    pub session_parameters: Option<HashMap<String, Setting>>,
    /// Server-echoed database name from sessionInfo
    pub database_name: Option<String>,
    /// Server-echoed schema name from sessionInfo
    pub schema_name: Option<String>,
    /// Server-echoed warehouse name from sessionInfo
    pub warehouse_name: Option<String>,
    /// Server-echoed role name from sessionInfo
    pub role_name: Option<String>,
    /// Snowflake server version reported
    pub server_version: Option<String>,
    /// Key the server bound the session to. Every later request of the session
    /// carries a DPoP proof from it.
    pub dpop_key: Option<DPoPSessionKey>,
}

impl SessionTokens {
    /// Check if the master token is expired or about to expire
    pub fn is_master_expired(&self) -> bool {
        self.master_expires_at
            .map(|exp| exp.monotonic < Instant::now())
            .unwrap_or(false)
    }

    /// Check if the session token is expired or about to expire
    pub fn is_session_expired(&self) -> bool {
        self.session_expires_at
            .map(|exp| exp.monotonic < Instant::now())
            .unwrap_or(false)
    }

    /// Get remaining validity for the master token
    pub fn master_valid_for(&self) -> Option<std::time::Duration> {
        self.master_expires_at
            .and_then(|exp| exp.monotonic.checked_duration_since(Instant::now()))
    }

    pub fn session_expires_at_epoch_ms(&self) -> Option<i64> {
        self.session_expires_at.map(|exp| exp.epoch_ms)
    }

    pub fn master_expires_at_epoch_ms(&self) -> Option<i64> {
        self.master_expires_at.map(|exp| exp.epoch_ms)
    }

    /// Master token used to renew this session, if login produced one.
    pub fn master_token_for_renewal(&self) -> Option<&SensitiveString> {
        if self.master_token.reveal().is_empty() {
            None
        } else {
            Some(&self.master_token)
        }
    }
}

fn current_epoch_millis() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64
}

/// Response from the session token refresh endpoint
#[derive(Debug, serde::Deserialize)]
struct RefreshSessionResponse {
    data: Option<RefreshSessionData>,
    message: Option<String>,
    code: Option<String>,
    success: bool,
}

#[derive(Debug, serde::Deserialize)]
struct RefreshSessionData {
    #[serde(rename = "sessionToken")]
    session_token: SensitiveString,
    #[serde(rename = "masterToken")]
    master_token: SensitiveString,
    #[serde(rename = "sessionId")]
    session_id: i64,
    #[serde(
        rename = "validityInSecondsST",
        deserialize_with = "auth::deserialize_seconds_as_duration",
        default
    )]
    validity: Option<std::time::Duration>,
    #[serde(
        rename = "validityInSecondsMT",
        deserialize_with = "auth::deserialize_seconds_as_duration",
        default
    )]
    master_validity: Option<std::time::Duration>,
}

/// Response from the token request endpoint for an ISSUE request.
/// Unlike `RefreshSessionResponse`, it carries no `masterToken` or `sessionId`.
#[derive(Debug, serde::Deserialize)]
struct TokenRequestResponse {
    data: Option<TokenRequestData>,
    message: Option<String>,
    code: Option<String>,
    success: bool,
}

#[derive(Debug, serde::Deserialize)]
struct TokenRequestData {
    #[serde(rename = "sessionToken")]
    session_token: SensitiveString,
    #[serde(
        rename = "validityInSecondsST",
        deserialize_with = "auth::deserialize_seconds_as_duration",
        default
    )]
    validity: Option<std::time::Duration>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum QueryExecutionMode {
    #[default]
    Blocking,
    Async,
}

/// Builds the retry-related query parameters (`retryCount` and optionally
/// `retryReason`) to append to a request URL on retry attempts.
///
/// Returns an empty vec on the first attempt. On subsequent attempts the
/// retry count is always included; the HTTP status that triggered the retry
/// is added only when [`QueryParameters::include_retry_reason`] is set.
fn get_retry_params(
    retry_state: &RetryState,
    query_parameters: &QueryParameters,
) -> Vec<(&'static str, String)> {
    if retry_state.get_attempt() <= 1 {
        return Vec::new();
    }

    let retry_count_pair = ("retryCount", (retry_state.get_attempt() - 1).to_string());

    if !query_parameters.include_retry_reason {
        return vec![retry_count_pair];
    }

    let reason = match retry_state.get_last_status() {
        LastStatus::Code(code) => code,
        _ => 0,
    };
    vec![retry_count_pair, ("retryReason", reason.to_string())]
}

/// Rarely-varied knobs for a single query execution.
///
/// Every field defaults to the common case — default retry policy, blocking
/// (sync) execution, and a freshly-minted `requestId` — so the overwhelming
/// majority of callers pass `QueryOptions::default()`. The overrides come from
/// the paths that submit a query they may later have to abort, which pre-register
/// the `requestId` (and select async execution) with struct-update syntax:
/// `QueryOptions { request_id: Some(id), ..Default::default() }`.
#[derive(Clone, Debug)]
pub struct QueryOptions {
    /// HTTP-level retry policy. Defaults to [`RetryPolicy::query`].
    pub retry_policy: RetryPolicy,
    /// Sync (blocking) vs. async execution. Defaults to
    /// [`QueryExecutionMode::Blocking`].
    pub execution_mode: QueryExecutionMode,
    /// Caller-supplied `requestId`. `None` mints a fresh id inside the query
    /// function — the right choice for callers that don't need to know it in
    /// advance. A caller passes `Some(id)` because it needs the same id
    /// afterwards: the abort-request it fires on cancellation or on a client-side
    /// timeout is keyed on the `requestId` the query was sent with.
    pub request_id: Option<uuid::Uuid>,
}

impl Default for QueryOptions {
    fn default() -> Self {
        Self {
            retry_policy: RetryPolicy::query(&ParamStore::new()),
            execution_mode: QueryExecutionMode::Blocking,
            request_id: None,
        }
    }
}

#[derive(Clone)]
pub struct QueryInput<'a> {
    pub sql: String,
    pub bindings: Option<&'a RawValue>,
    pub bind_stage: Option<String>,
    pub describe_only: Option<bool>,
    pub query_parameters: Option<HashMap<String, serde_json::Value>>,
    pub query_context: query_request::QueryContext,
}

impl<'a> QueryInput<'a> {
    pub fn new(sql: impl Into<String>) -> Self {
        QueryInput {
            sql: sql.into(),
            bindings: None,
            bind_stage: None,
            describe_only: None,
            query_parameters: None,
            query_context: query_request::QueryContext::default(),
        }
    }
}

/// Build the optional `sql` and `bindings` fields used in query log lines,
/// honoring the `log_query_text` / `log_query_parameters` opt-ins and the
/// existing `log_max_query_length` truncation.
///
/// - `(None, None)` when `log_query_text` is `false`.
/// - `(Some(prefix), None)` when only `log_query_text` is `true`.
/// - `(Some(prefix), Some(bindings_prefix))` when both flags are `true`;
///   `bindings_prefix` is the empty string when no bindings are attached.
///
/// Returning `None` lets callers pass the result straight to `tracing` macros
/// where `Option::None` fields are skipped automatically.
pub(crate) fn query_log_fields(
    params: &QueryParameters,
    input: &QueryInput<'_>,
) -> (Option<String>, Option<String>) {
    if !params.log_query_text {
        return (None, None);
    }
    let sql = input
        .sql
        .chars()
        .take(params.log_max_query_length)
        .collect::<String>();
    let bindings = params.log_query_parameters.then(|| {
        input
            .bindings
            .map(|raw| {
                raw.get()
                    .chars()
                    .take(params.log_max_query_length)
                    .collect::<String>()
            })
            .unwrap_or_default()
    });
    (Some(sql), bindings)
}

pub fn user_agent(client_info: &ClientInfo) -> String {
    let base = format!(
        "{}/{} ({}-{})",
        client_info.client_app_id,
        client_info.version,
        client_info.os,
        std::env::consts::ARCH
    );
    match (&client_info.runtime_name, &client_info.runtime_version) {
        (Some(name), Some(ver)) => {
            // Sanitize runtime name: replace spaces with underscores so the
            // User-Agent token is safe for parsers that split on whitespace
            // (e.g. Java's `java.vm.name` = "OpenJDK 64-Bit Server VM").
            let safe_name = name.replace(' ', "_");
            format!("{base} {safe_name}/{ver}")
        }
        _ => base,
    }
}

fn base_auth_request_data(login_parameters: &LoginParameters) -> AuthRequestData {
    let libc = crate::telemetry::environment::detect_libc();
    AuthRequestData {
        account_name: login_parameters.account_name.clone(),
        client_app_id: login_parameters.client_info.client_app_id.clone(),
        client_app_version: login_parameters.client_info.version.clone(),
        client_capabilities: AuthRequestClientCapabilities {
            smk_id_as_string: true,
            gcs_endpoint_in_stage_locationinfo: true,
        },
        client_environment: AuthRequestClientEnvironment {
            application: login_parameters.client_info.application.clone(),
            os: login_parameters.client_info.os.clone(),
            os_version: login_parameters.client_info.os_version.clone(),
            cert_revocation_check_mode: match login_parameters.client_info.crl_config.check_mode {
                CertRevocationCheckMode::Disabled => "DISABLED",
                CertRevocationCheckMode::Enabled => "ENABLED",
                CertRevocationCheckMode::Advisory => "ADVISORY",
            }
            .to_string(),
            runtime_version: login_parameters.client_info.runtime_version.clone(),
            runtime_name: login_parameters.client_info.runtime_name.clone(),
            compiler: login_parameters.client_info.compiler.clone(),
            os_details: login_parameters.client_info.os_details.clone(),
            release_type: login_parameters.client_info.release_type.clone(),
            isa: std::env::consts::ARCH.to_string(),
            core_version: env!("CARGO_PKG_VERSION").to_string(),
            is_fips: crate::tls::tls_provider_is_fips(),
            application_path: login_parameters.client_info.application_path.clone(),
            libc_family: libc.family,
            libc_version: libc.version,
        },
        spcs_token: login_parameters.spcs_token.clone(),
        ..Default::default()
    }
}

/// GS error code returned when a cached id_token presented at login is
/// invalid or stale. Matches legacy's `ID_TOKEN_INVALID_LOGIN_REQUEST_GS_CODE`
/// (`network.py`).
const ID_TOKEN_INVALID_LOGIN_REQUEST: i32 = 390195;

const EXT_AUTHN_ERROR_CODES: [i32; 8] = [
    390120, // EXT_AUTHN_DENIED
    390122, // EXT_AUTHN_NOT_ENROLLED
    390123, // EXT_AUTHN_LOCKED
    390126, // EXT_AUTHN_TIMEOUT
    390127, // EXT_AUTHN_INVALID
    390129, // EXT_AUTHN_EXCEPTION
    390132, // EXT_AUTHN_DUO_PUSH_DISABLED
    ID_TOKEN_INVALID_LOGIN_REQUEST,
];

/// GS codes that mean a cached credential was rejected. Necessary but not
/// sufficient: see [`driver_can_reacquire_credential`].
///
/// Deliberately narrower than all of [`EXT_AUTHN_ERROR_CODES`]: the other
/// seven are MFA-flow failures (denied, not enrolled, locked, timeout,
/// invalid, exception, DUO push disabled), not a dead cached credential — a
/// locked account is not fixed by opening a new connection, so surfacing
/// `ReauthenticationRequest` for them would be actively misleading. They
/// stay plain login failures. Matches legacy's set in `auth/_auth.py`.
fn code_is_reauth_shaped(code: i32) -> bool {
    code == ID_TOKEN_INVALID_LOGIN_REQUEST || OAUTH_REFRESH_ERROR_CODES.contains(&code)
}

/// True when the driver can re-drive credential acquisition itself; false
/// when the credential was supplied by the caller verbatim or there's no
/// re-drive mechanism. Not "is a human involved": browser auth is `true`
/// (driver drives the whole flow) but MFA is `false` (evicting the cached
/// token and replaying is cache invalidation, not reauthentication — the
/// user must satisfy the second factor again). Mirrors legacy's three real
/// `reauthenticate()` implementations (`auth/idtoken.py`, `auth/webbrowser.py`,
/// `auth/_oauth_base.py`) vs. its six `{"success": False}` stubs.
fn driver_can_reacquire_credential(m: &LoginMethod) -> bool {
    match m {
        LoginMethod::ExternalBrowser { .. }
        | LoginMethod::OAuthAuthorizationCode(_)
        | LoginMethod::OAuthClientCredentials(_) => true,

        LoginMethod::Password { .. }
        | LoginMethod::NativeOkta(_)
        | LoginMethod::PrivateKey { .. }
        | LoginMethod::Pat { .. }
        | LoginMethod::PatWithExternalSession { .. }
        | LoginMethod::UserPasswordMfa { .. }
        | LoginMethod::OAuthAccessToken { .. }
        | LoginMethod::SessionToken { .. }
        | LoginMethod::WorkloadIdentity(_) => false,
        // no `_` arm — a new LoginMethod MUST be classified here
    }
}

fn is_reauthentication_required(code: i32, m: &LoginMethod, from_interactive_oauth: bool) -> bool {
    // A fresh browser token was already acquired inside this login. Reporting
    // reauthentication-required would make the Python wrapper raise
    // `ReauthenticationRequest`, which callers treat as a signal to
    // authenticate again and would open another browser outside this attempt.
    // Cached and refreshed credentials still report it: the driver can
    // re-drive acquisition on a later connect.
    if from_interactive_oauth {
        return false;
    }
    code_is_reauth_shaped(code) && driver_can_reacquire_credential(m)
}

/// Duo TOTP length. Must match GS `DuoSecurityAuthnPlugin.DUO_SECURITY_PASSCODE_LENGTH`.
const DUO_PASSCODE_LENGTH: usize = 6;

/// Last six ASCII digits of an appended TOTP, if the suffix is a complete
/// character sequence. `None` when the password is too short, the cut would
/// split a multibyte character, or the suffix is not digits.
fn split_appended_duo_passcode(password: &str) -> Option<(&str, &str)> {
    if password.len() <= DUO_PASSCODE_LENGTH {
        return None;
    }
    let split_at = password.len() - DUO_PASSCODE_LENGTH;
    if !password.is_char_boundary(split_at) {
        return None;
    }
    let (real_password, code) = password.split_at(split_at);
    if !code.as_bytes().iter().all(u8::is_ascii_digit) {
        return None;
    }
    Some((real_password, code))
}

/// If `PASSWORD` ends in 6 ASCII digits, move those digits out and keep
/// the remainder as `PASSWORD`. Returns the peeled code when the split
/// succeeds. Used both for the TOTP wire format and so a cached MFA
/// token still presents the real first-factor password, not `password+totp`.
fn peel_appended_duo_passcode(data: &mut AuthRequestData) -> Option<SensitiveString> {
    let password = data.password.take()?;
    if let Some((real_password, code)) = split_appended_duo_passcode(password.reveal()) {
        data.password = Some(real_password.into());
        Some(code.into())
    } else {
        data.password = Some(password);
        None
    }
}

/// Sets the DUO second-factor fields on the login request.
/// Always sends `EXT_AUTHN_DUO_METHOD`, defaulting to `"push"` when no
/// passcode is provided.
///
/// When `passcodeInPassword` is set, peel the last 6 ASCII digits off
/// `PASSWORD` into `PASSCODE` before the request leaves the client.
/// That matches the working `PASSCODE=` wire format. If the password
/// cannot be split, keep the original `PASSWORD` and send `"push"`
/// rather than a concatenated passcode login.
fn set_duo_authn_fields(
    data: &mut AuthRequestData,
    passcode_in_password: bool,
    mut passcode: Option<SensitiveString>,
) {
    if passcode_in_password {
        passcode = peel_appended_duo_passcode(data);
    }
    data.ext_authn_duo_method = Some(if passcode.is_some() {
        "passcode".to_string()
    } else {
        "push".to_string()
    });
    data.passcode = passcode;
}

async fn try_get_cached_token(
    server_url: &str,
    username: &str,
    role: &str,
    token_type: TokenType,
    token_cache: Option<std::sync::Arc<dyn TokenCache>>,
) -> Option<SensitiveString> {
    let cache = token_cache?;
    let key = CacheKey {
        token_type,
        idp: String::new(),
        snowflake: normalize_url(server_url),
        username: normalize_identifier(username),
        role: normalize_identifier(role),
    };
    let result = tokio::task::spawn_blocking(move || cache.get_token(&key)).await;
    match result {
        Ok(Ok(Some(token))) if !token.is_empty() => {
            tracing::info!(%token_type, "Found cached token");
            Some(token.into())
        }
        Ok(Ok(_)) => None,
        Ok(Err(e)) => {
            tracing::warn!(%token_type, error = %e, "Failed to retrieve cached token");
            None
        }
        Err(e) => {
            tracing::warn!(%token_type, error = %e, "Cache retrieval task panicked");
            None
        }
    }
}

async fn store_token_in_cache(
    server_url: &str,
    username: &str,
    role: &str,
    token_type: TokenType,
    token_value: &str,
    token_cache: Option<std::sync::Arc<dyn TokenCache>>,
) {
    let Some(cache) = token_cache else {
        tracing::debug!(%token_type, "No token cache available");
        return;
    };
    let key = CacheKey {
        token_type,
        idp: String::new(),
        snowflake: normalize_url(server_url),
        username: normalize_identifier(username),
        role: normalize_identifier(role),
    };
    let token_value = token_value.to_string();
    let result = tokio::task::spawn_blocking(move || cache.add_token(&key, &token_value)).await;
    match result {
        Ok(Ok(())) => {
            tracing::info!(%token_type, "Cached token for future use");
        }
        Ok(Err(e)) => {
            tracing::warn!(%token_type, error = %e, "Failed to cache token");
        }
        Err(e) => {
            tracing::warn!(%token_type, error = %e, "Cache store task panicked");
        }
    }
}

async fn remove_token_from_cache(
    server_url: &str,
    username: &str,
    role: &str,
    token_type: TokenType,
    token_cache: Option<std::sync::Arc<dyn TokenCache>>,
) {
    let Some(cache) = token_cache else {
        return;
    };
    let key = CacheKey {
        token_type,
        idp: String::new(),
        snowflake: normalize_url(server_url),
        username: normalize_identifier(username),
        role: normalize_identifier(role),
    };
    let result = tokio::task::spawn_blocking(move || cache.remove_token(&key)).await;
    match result {
        Ok(Ok(())) => {
            tracing::info!(%token_type, "Removed cached token");
        }
        Ok(Err(e)) => {
            tracing::warn!(%token_type, error = %e, "Failed to remove cached token");
        }
        Err(e) => {
            tracing::warn!(%token_type, error = %e, "Cache removal task panicked");
        }
    }
}

/// IdP token URL for authorization-code cache keys. Store and evict both go
/// through [`oauth::derive_idp_url`] so `normalize_url` sees the same input
/// and the keys stay byte-identical, including explicit default ports
/// (SNOW-3780375).
fn oauth_authorization_code_idp_url(
    cfg: &crate::config::rest_parameters::OAuthAuthorizationCodeConfig,
    server_url: &str,
) -> Option<String> {
    let parsed_server_url = match Url::parse(server_url) {
        Ok(url) => url,
        Err(_) => {
            tracing::warn!("Cannot evict cached OAuth credentials: server_url is not a valid URL");
            return None;
        }
    };
    match oauth::derive_idp_url(cfg, &parsed_server_url) {
        Ok(idp_url) => Some(idp_url),
        Err(_) => {
            tracing::warn!(
                "Cannot evict cached OAuth credentials: unable to derive IdP token URL from server_url"
            );
            None
        }
    }
}

/// Evict authorization-code cache entries for one exact key.
///
/// `include_refresh_token` is set for `390309` / `390321`, where a refresh
/// may already have rotated the refresh token into the cache. `390303` /
/// `390318` leave the refresh token so the replay can use it.
///
/// Removal matches the cache key only. [`TokenCache`] has no compare-and-delete,
/// and this call does not hold the prompt lock: a get followed by remove could
/// delete a newer credential written in between.
async fn evict_oauth_authorization_code_cache(
    cfg: &crate::config::rest_parameters::OAuthAuthorizationCodeConfig,
    server_url: &str,
    role: &str,
    token_cache: Option<std::sync::Arc<dyn TokenCache>>,
    include_refresh_token: bool,
) {
    let Some(idp_url) = oauth_authorization_code_idp_url(cfg, server_url) else {
        return;
    };
    tracing::debug!(
        include_refresh_token,
        idp_host_path = %url::Url::parse(&idp_url)
            .map(|u| format!("{}{}", u.host_str().unwrap_or(""), u.path()))
            .unwrap_or_default(),
        "Evicting cached OAuth authorization-code credentials"
    );
    oauth::remove_oauth_access_token(
        &idp_url,
        server_url,
        &cfg.username,
        role,
        token_cache.clone(),
    )
    .await;
    oauth::remove_oauth_dpop_bundled(
        &idp_url,
        server_url,
        &cfg.username,
        role,
        token_cache.clone(),
    )
    .await;
    if include_refresh_token {
        oauth::remove_oauth_refresh_token(&idp_url, server_url, &cfg.username, role, token_cache)
            .await;
    }
}

fn login_session_parameter_value(key: &str, value: &str) -> serde_json::Value {
    match (key, value) {
        ("CLIENT_VALIDATE_DEFAULT_PARAMETERS", "true") => serde_json::Value::Bool(true),
        ("CLIENT_VALIDATE_DEFAULT_PARAMETERS", "false") => serde_json::Value::Bool(false),
        _ => serde_json::Value::String(value.to_string()),
    }
}

/// HTTP clients for one login.
///
/// [`LoginClients::new`] sets no AWS SDK client. AWS Workload Identity then
/// uses a default-TLS client.
pub struct LoginClients<'a> {
    client: &'a reqwest::Client,
    aws_sdk_http: Option<&'a AwsSdkReqwestClient>,
}

impl<'a> LoginClients<'a> {
    pub fn new(client: &'a reqwest::Client) -> Self {
        Self {
            client,
            aws_sdk_http: None,
        }
    }

    pub(crate) fn with_aws_sdk_http(
        client: &'a reqwest::Client,
        aws_sdk_http: Option<&'a AwsSdkReqwestClient>,
    ) -> Self {
        Self {
            client,
            aws_sdk_http,
        }
    }
}

pub(crate) async fn auth_request_data(
    clients: &LoginClients<'_>,
    login_parameters: &LoginParameters,
    session_parameters: Option<&HashMap<String, String>>,
    token_cache: Option<std::sync::Arc<dyn TokenCache>>,
    prompt_locks: Option<&std::sync::Arc<prompt_lock::PromptLockMap>>,
    retry_policy: &RetryPolicy,
) -> Result<AuthRequestData, RestError> {
    // This wrapper drops both a pending cache commit and the interactive
    // provenance. Authorization-code login must use
    // `auth_request_data_with_pending` so a fresh browser token is classified
    // correctly and, when caching is on, stays in memory until GS accepts
    // it. A cache hit has neither and may pass through this wrapper.
    let mut oauth_attempt = None;
    let data = auth_request_data_with_pending(
        clients,
        login_parameters,
        session_parameters,
        token_cache,
        prompt_locks,
        retry_policy,
        &mut oauth_attempt,
    )
    .await?;
    debug_assert!(
        oauth_attempt.as_ref().is_none_or(|attempt| {
            !attempt.from_interactive_flow && attempt.pending_cache_commit.is_none()
        }),
        "auth_request_data dropped an interactive OAuth authorization-code attempt; use auth_request_data_with_pending"
    );
    Ok(data)
}

async fn auth_request_data_with_pending(
    clients: &LoginClients<'_>,
    login_parameters: &LoginParameters,
    session_parameters: Option<&HashMap<String, String>>,
    token_cache: Option<std::sync::Arc<dyn TokenCache>>,
    prompt_locks: Option<&std::sync::Arc<prompt_lock::PromptLockMap>>,
    retry_policy: &RetryPolicy,
    oauth_attempt: &mut Option<oauth::OAuthAuthorizationCodeAttempt>,
) -> Result<AuthRequestData, RestError> {
    let client = clients.client;
    let mut data = base_auth_request_data(login_parameters);

    if let Some(secondary_roles) = login_parameters.secondary_roles.as_deref()
        && !secondary_roles.is_empty()
    {
        data.secondary_roles = Some(secondary_roles.to_uppercase());
    }

    if let Some(params) = session_parameters {
        let json_params = params
            .iter()
            .map(|(k, v)| (k.clone(), login_session_parameter_value(k, v)))
            .collect();
        data.session_parameters = Some(json_params);
    }

    match &login_parameters.login_method {
        LoginMethod::NativeOkta(okta_config) => {
            let saml_html =
                fetch_native_okta_saml(client, login_parameters, retry_policy, okta_config)
                    .await
                    .context(NativeOktaSnafu)?;

            data.login_name = Some(okta_config.username.clone());
            data.authenticator = Some(okta_config.okta_url.to_string());
            data.raw_saml_response = Some(saml_html.into());
        }
        LoginMethod::ExternalBrowser {
            username,
            authentication_timeout_secs,
            client_store_temporary_credential,
            browser_redirect_port,
        } => {
            data.login_name = Some(username.clone());
            data.authenticator = Some(authenticator::EXTERNAL_BROWSER.to_string());

            if *client_store_temporary_credential {
                data.session_parameters
                    .get_or_insert_with(HashMap::new)
                    .insert(
                        "CLIENT_STORE_TEMPORARY_CREDENTIAL".to_string(),
                        serde_json::Value::Bool(true),
                    );
            }

            let cached_id_token = if *client_store_temporary_credential {
                // `build_cache_key` drops `role` for ID tokens; empty is intentional.
                try_get_cached_token(
                    &login_parameters.server_url,
                    username,
                    "",
                    TokenType::IdToken,
                    token_cache.clone(),
                )
                .await
            } else {
                None
            };

            if let Some(cached_token) = cached_id_token {
                tracing::info!("Using cached SSO ID token for external browser login");
                data.authenticator = Some(authenticator::ID_TOKEN.to_string());
                data.token = Some(cached_token);
                data.token_from_cache_used = true;
            } else {
                let opener: std::sync::Arc<dyn external_browser::BrowserOpener> =
                    match &login_parameters.browser_hooks.opener {
                        Some(f) => std::sync::Arc::new(FnBrowserOpener(std::sync::Arc::clone(f))),
                        None => std::sync::Arc::new(DefaultBrowserOpener),
                    };
                let result = external_browser_authenticate(
                    client,
                    login_parameters,
                    username,
                    *authentication_timeout_secs,
                    *browser_redirect_port,
                    opener,
                    retry_policy,
                )
                .await
                .context(ExternalBrowserSnafu)?;

                data.token = Some(result.token);
                data.proof_key = Some(result.proof_key);
                data.consent_cache_id_token = result.consent_cache_id_token;
            }
        }
        // Authorization Code orchestration runs the PKCE/state/loopback flow
        // (and any cache hits / refresh-token exchange) before forwarding the
        // resulting access token to Snowflake under AUTHENTICATOR=OAUTH.
        // The body always uses uppercase OAUTH — never the user-supplied
        // authenticator string verbatim — and tags the request with
        // OAUTH_TYPE=OAUTH_AUTHORIZATION_CODE so GS knows which flow
        // produced the token. LOGIN_NAME is always set.
        LoginMethod::OAuthAuthorizationCode(cfg) => {
            let mut cfg = std::borrow::Cow::Borrowed(cfg);
            if let Some(opener) = &login_parameters.browser_hooks.opener {
                cfg.to_mut().browser_launcher = Some(oauth::launcher_from_url_opener(
                    std::sync::Arc::clone(opener),
                ));
            }
            if let Some(renderer) = &login_parameters.browser_hooks.response_renderer {
                cfg.to_mut().browser_response_renderer = Some(renderer.clone());
            }
            if let Some(redirect_input) = &login_parameters.browser_hooks.redirect_input {
                cfg.to_mut().redirect_input = Some(redirect_input.clone());
            }
            let acquired = oauth::run_oauth_authorization_code(
                client,
                &login_parameters.server_url,
                &cfg,
                login_parameters.role.as_deref().unwrap_or(""),
                token_cache.clone(),
                login_parameters.disable_parallel_user_prompt,
                prompt_locks,
                retry_policy,
            )
            .await
            .context(OAuthFlowSnafu)?;
            data.login_name = Some(cfg.username.clone());
            data.token = Some(acquired.access_token);
            data.authenticator = Some(authenticator::OAUTH.to_string());
            data.oauth_type = Some("OAUTH_AUTHORIZATION_CODE".to_string());
            // With DPoP, the OAuth key also signs the Snowflake login proof;
            // the server checks it against the `jkt` in the access token
            // (RFC 9449).
            data.dpop_key = acquired.dpop_key;
            *oauth_attempt = Some(oauth::OAuthAuthorizationCodeAttempt {
                pending_cache_commit: acquired.pending_cache_commit,
                from_interactive_flow: acquired.from_interactive_flow,
            });
        }
        // Client Credentials is external-IdP only and tokens are
        // intentionally not cached. On Snowflake error codes
        // 390303/390318 the retry block in `snowflake_login_with_client`
        // skips the AC eviction step and just replays the flow so the IdP
        // token endpoint is re-hit.
        LoginMethod::OAuthClientCredentials(cfg) => {
            let acquired = oauth::acquire_client_credentials(client, cfg, retry_policy)
                .await
                .context(OAuthFlowSnafu)?;
            data.login_name = Some(cfg.username.clone());
            data.token = Some(acquired.access_token);
            data.authenticator = Some(authenticator::OAUTH.to_string());
            data.oauth_type = Some("OAUTH_CLIENT_CREDENTIALS".to_string());
            // See the authorization code branch above.
            data.dpop_key = acquired.dpop_key;
        }
        LoginMethod::WorkloadIdentity(cfg) => {
            // Verify the host is a recognized Snowflake endpoint before
            // fetching cloud credentials. See workload_identity::host_allowlist.
            workload_identity::ensure_allowed_host(&login_parameters.server_url)
                .context(WorkloadIdentityAttestationSnafu)?;
            let attestation =
                workload_identity::create_attestation(client, clients.aws_sdk_http, cfg, None)
                    .await
                    .context(WorkloadIdentityAttestationSnafu)?;
            data.authenticator = Some(authenticator::WORKLOAD_IDENTITY.to_string());
            data.provider = Some(attestation.provider.to_string());
            data.token = Some(attestation.token);
        }
        _ => match create_credentials(login_parameters)
            .await
            .context(AuthenticationSnafu)?
        {
            Credentials::Password {
                username,
                password,
                passcode_in_password,
                passcode,
            } => {
                data.login_name = Some(username);
                data.password = Some(password);
                set_duo_authn_fields(&mut data, passcode_in_password, passcode);
            }
            Credentials::Jwt { username } => {
                data.login_name = Some(username);
                data.authenticator = Some(authenticator::SNOWFLAKE_JWT.to_string());
            }
            Credentials::Pat { username, token } => {
                // PAT encodes the principal; omit LOGIN_NAME when empty so
                // Snowflake resolves the user from the token itself.
                if !username.is_empty() {
                    data.login_name = Some(username);
                }
                data.token = Some(token);
                data.authenticator = Some(authenticator::PROGRAMMATIC_ACCESS_TOKEN.to_string());
            }
            // Legacy pre-acquired access token: forward unchanged (analysis
            // §6 / §10.1). LOGIN_NAME is always set (§14 #10) — never the
            // .NET-only `loginName=""` quirk — and OAUTH_TYPE is omitted to
            // distinguish the legacy flow from AC/CC.
            Credentials::OAuth {
                username,
                access_token,
            } => {
                data.login_name = Some(username);
                data.token = Some(access_token);
                data.authenticator = Some(authenticator::OAUTH.to_string());
            }
            Credentials::UserPasswordMfa {
                username,
                password,
                passcode_in_password,
                passcode,
            } => {
                let store_temp_cred = matches!(
                    &login_parameters.login_method,
                    LoginMethod::UserPasswordMfa {
                        client_store_temporary_credential: true,
                        ..
                    }
                );

                let cached_mfa_token = if store_temp_cred {
                    try_get_cached_token(
                        &login_parameters.server_url,
                        &username,
                        "",
                        TokenType::MfaToken,
                        token_cache.clone(),
                    )
                    .await
                } else {
                    None
                };

                data.login_name = Some(username);
                data.password = Some(password);
                data.authenticator = Some(authenticator::USERNAME_PASSWORD_MFA.to_string());

                // Peel before the cached-token short-circuit. MFA token cache
                // defaults on, so a prior PASSCODE= login in the same OS
                // keyring (auth-browser CTest/JUnit) would otherwise send
                // `password+totp` as the first factor and GS returns 390100.
                let mut passcode = passcode;
                if passcode_in_password && let Some(code) = peel_appended_duo_passcode(&mut data) {
                    passcode = Some(code);
                }

                if let Some(cached_token) = cached_mfa_token {
                    data.token = Some(cached_token);
                    data.token_from_cache_used = true;
                } else {
                    set_duo_authn_fields(&mut data, false, passcode);
                    if store_temp_cred {
                        // Both session params are sent to enable backend switch in the future
                        let session_params =
                            data.session_parameters.get_or_insert_with(HashMap::new);
                        session_params.insert(
                            "CLIENT_REQUEST_MFA_TOKEN".to_string(),
                            serde_json::Value::Bool(true),
                        );
                        session_params.insert(
                            "CLIENT_STORE_TEMPORARY_CREDENTIAL".to_string(),
                            serde_json::Value::Bool(true),
                        );
                    }
                }
            }
        },
    }
    Ok(data)
}

const LOGIN_REQUEST_TIMEOUT: Duration =
    Duration::from_millis(if cfg!(test) { 200 } else { 30_000 });

#[derive(Clone, Copy)]
struct LoginHttpOptions {
    timeout: Option<Duration>,
    allow_post_retry: bool,
}

impl LoginHttpOptions {
    fn standard() -> Self {
        Self {
            timeout: Some(LOGIN_REQUEST_TIMEOUT),
            allow_post_retry: true,
        }
    }
}

async fn send_login_request(
    client: &reqwest::Client,
    login_parameters: &LoginParameters,
    login_request: &AuthRequest,
    policy: &RetryPolicy,
    options: LoginHttpOptions,
) -> Result<AuthResponse, RestError> {
    let login_url = format!("{}/session/v1/login-request", login_parameters.server_url);
    tracing::info!(login_url = %login_url, "Making Snowflake login request");

    let user_agent = user_agent(&login_parameters.client_info);

    // The login's DPoP key signs a proof for the login URL on every send
    // (including retries; each proof has a fresh `jti` and `iat`, RFC 9449
    // §4.2). Snowflake does not issue `use_dpop_nonce` for login, so there is
    // no nonce retry here (matches JDBC `SessionUtil.java:746-750`).
    let dpop_signer = match &login_request.data.dpop_key {
        Some(key) => Some(DPoPSigner {
            key: key.clone(),
            url: Url::parse(&login_url).context(UrlJoinSnafu {
                path: "/session/v1/login-request",
            })?,
            access_token: oauth_access_token(&login_request.data),
        }),
        None => None,
    };

    let mut key_pair_jwt = load_key_pair_jwt(login_parameters)
        .await
        .context(AuthenticationSnafu)?;
    if let (Some(jwt), Some(signer)) = (key_pair_jwt.as_mut(), dpop_signer.as_ref()) {
        jwt.bind_to_dpop_key(
            crate::crypto::dpop::jwk_thumbprint(&signer.key).context(DPoPBindingSnafu)?,
        );
    }

    let build_request = || {
        let mut request = login_request.clone();
        if let Some(key_pair_jwt) = &key_pair_jwt {
            request.data.token = key_pair_jwt
                .sign()
                .inspect_err(|e| {
                    tracing::warn!(
                        error = %e,
                        "Failed to sign the key-pair JWT; sending the login request without a token"
                    )
                })
                .ok();
        }
        let mut builder = client
            .post(&login_url)
            .query(&[
                (
                    "databaseName",
                    login_parameters.database.as_deref().unwrap_or_default(),
                ),
                (
                    "schemaName",
                    login_parameters.schema.as_deref().unwrap_or_default(),
                ),
                (
                    "warehouse",
                    login_parameters.warehouse.as_deref().unwrap_or_default(),
                ),
                (
                    "roleName",
                    login_parameters.role.as_deref().unwrap_or_default(),
                ),
            ])
            .json(&request)
            .header("accept", "application/snowflake")
            .header("User-Agent", &user_agent)
            .header("Authorization", "Snowflake Token=\"None\"");
        if let Some(timeout) = options.timeout {
            builder = builder.timeout(timeout);
        }
        if let Some(signer) = dpop_signer.as_ref() {
            match signer.proof() {
                Ok(proof) => builder = builder.header("DPoP", proof.reveal()),
                Err(e) => tracing::warn!(
                    error = %e,
                    "Failed to sign the DPoP login proof; sending the login request without one"
                ),
            }
        }
        builder
    };

    let mut http_ctx = HttpContext::new(Method::POST, "/session/v1/login-request");
    if options.allow_post_retry {
        http_ctx = http_ctx.allow_post_retry();
    }

    let response = execute_with_retry(build_request, &http_ctx, policy, |r| async move { Ok(r) })
        .await
        .context(HttpRetrySnafu {
            context: "login request",
            ids: QueryIds::default(),
        })?;

    let issued_nonce = dpop::issued_nonce(response.headers());
    let mut auth_response = read_response_json::<auth::AuthResponseMain>(response).await?;
    auth_response.data.dpop_nonce = issued_nonce;
    Ok(auth_response)
}

fn is_duo_challenge(next_action: Option<&str>) -> bool {
    matches!(
        next_action,
        Some("EXT_AUTHN_DUO_ALL" | "EXT_AUTHN_DUO_PUSH_N_PASSCODE")
    )
}

fn remaining_login_timeout(login_deadline: Option<Instant>) -> Result<Option<Duration>, RestError> {
    match login_deadline {
        Some(deadline) => {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                OperationTimeoutSnafu {
                    operation: "login".to_string(),
                    budget: Duration::ZERO,
                    ids: QueryIds::default(),
                }
                .fail()
            } else {
                Ok(Some(remaining))
            }
        }
        None => Ok(None),
    }
}

fn duo_continuation_failed(response: AuthResponse) -> Result<AuthResponse, RestError> {
    let message = response
        .message
        .filter(|m| !m.is_empty())
        .unwrap_or_else(|| "MFA authentication failed".to_string());
    let code = response
        .code
        .as_deref()
        .and_then(|c| c.parse::<i32>().ok())
        .unwrap_or(GS_CODE_UNAVAILABLE);
    LoginSnafu {
        message,
        code,
        reauthentication_required: false,
    }
    .fail()
}

async fn complete_duo_challenge(
    client: &reqwest::Client,
    login_parameters: &LoginParameters,
    login_request: &AuthRequest,
    initial_response: AuthResponse,
    retry_policy: &RetryPolicy,
    login_deadline: Option<Instant>,
) -> Result<AuthResponse, RestError> {
    if !is_duo_challenge(initial_response.data.next_action.as_deref()) {
        return Ok(initial_response);
    }

    let in_flight_ctx =
        initial_response
            .data
            .in_flight_ctx
            .clone()
            .context(MissingResponseFieldSnafu {
                field: "MFA in-flight context",
            })?;
    let mut push_request = login_request.clone();
    push_request.in_flight_ctx = Some(in_flight_ctx);
    push_request.data.ext_authn_duo_method = Some("push".to_string());

    let push_timeout = remaining_login_timeout(login_deadline)?;
    let mut duo_policy = retry_policy.clone();
    duo_policy.per_request_timeout = push_timeout;
    let push_response = send_login_request(
        client,
        login_parameters,
        &push_request,
        &duo_policy,
        LoginHttpOptions {
            timeout: push_timeout,
            allow_post_retry: false,
        },
    )
    .await?;

    if push_response.data.next_action.as_deref() == Some("EXT_AUTHN_SUCCESS") {
        let final_in_flight_ctx =
            push_response
                .data
                .in_flight_ctx
                .clone()
                .context(MissingResponseFieldSnafu {
                    field: "MFA success in-flight context",
                })?;
        let final_request = AuthRequest {
            data: base_auth_request_data(login_parameters),
            in_flight_ctx: Some(final_in_flight_ctx),
        };
        return send_login_request(
            client,
            login_parameters,
            &final_request,
            retry_policy,
            LoginHttpOptions::standard(),
        )
        .await;
    }

    if push_response.data.token.is_some() {
        return Ok(push_response);
    }

    duo_continuation_failed(push_response)
}

fn set_bound_session_key(
    login_parameters: &LoginParameters,
    data: &mut AuthRequestData,
) -> Result<(), RestError> {
    if login_parameters.enable_dpop_bound_session && data.dpop_key.is_none() {
        data.dpop_key = Some(DPoPKey::generate().context(DPoPBindingSnafu)?);
    }
    Ok(())
}

/// The key and login URL that sign a fresh DPoP proof on each login attempt.
struct DPoPSigner {
    key: crate::crypto::dpop::DPoPKey,
    url: Url,
    access_token: Option<SensitiveString>,
}

impl DPoPSigner {
    fn proof(&self) -> Result<SensitiveString, crate::crypto::dpop::DPoPError> {
        match &self.access_token {
            Some(token) => crate::crypto::dpop::access_token_proof_jwt(
                &self.key,
                "POST",
                &self.url,
                None,
                token.reveal(),
            ),
            None => crate::crypto::dpop::proof_jwt(&self.key, "POST", &self.url, None),
        }
    }
}

fn oauth_access_token(data: &AuthRequestData) -> Option<SensitiveString> {
    if data.authenticator.as_deref() == Some(authenticator::OAUTH) {
        data.token.clone()
    } else {
        None
    }
}

#[tracing::instrument(
    skip(login_parameters, session_parameters, crl_manager, roots),
    fields(account_name, login_name)
)]
pub async fn snowflake_login(
    login_parameters: &LoginParameters,
    session_parameters: Option<&HashMap<String, String>>,
    crl_manager: ConnectionCrl,
    roots: RootStoreProvider,
) -> Result<LoginResult, RestError> {
    let client = build_tls_http_client(
        &login_parameters.client_info,
        crl_manager.clone(),
        roots.clone(),
    )
    .await?;
    let aws_sdk_http = aws_wif_sdk_http_client(login_parameters, crl_manager, roots).await?;
    let policy = RetryPolicy::login(&ParamStore::new());
    snowflake_login_with_client(
        &LoginClients::with_aws_sdk_http(&client, aws_sdk_http.as_ref()),
        login_parameters,
        session_parameters,
        None,
        None,
        &policy,
        None,
        None,
    )
    .await
}

#[tracing::instrument(
    skip(
        clients,
        login_parameters,
        session_parameters,
        token_cache,
        retry_policy,
        xp_backend,
        login_deadline
    ),
    fields(account_name, login_name)
)]
#[allow(clippy::too_many_arguments)]
pub async fn snowflake_login_with_client(
    clients: &LoginClients<'_>,
    login_parameters: &LoginParameters,
    session_parameters: Option<&HashMap<String, String>>,
    token_cache: Option<std::sync::Arc<dyn TokenCache>>,
    prompt_locks: Option<&std::sync::Arc<prompt_lock::PromptLockMap>>,
    retry_policy: &RetryPolicy,
    xp_backend: Option<&dyn crate::xp_backend::XpHost>,
    login_deadline: Option<Instant>,
) -> Result<LoginResult, RestError> {
    let mut policy = retry_policy.clone();
    if let Some(deadline) = login_deadline.map(tokio::time::Instant::from_std) {
        policy.operation_deadline = Some(
            policy
                .operation_deadline
                .map_or(deadline, |existing| existing.min(deadline)),
        );
    }
    let retry_policy = &policy;
    let client = clients.client;
    tracing::info!("Starting Snowflake login process");

    // Record key fields in the span
    tracing::Span::current().record("account_name", &login_parameters.account_name);

    if login_parameters.enable_dpop_bound_session {
        if !matches!(
            login_parameters.login_method,
            LoginMethod::PrivateKey { .. }
                | LoginMethod::WorkloadIdentity(_)
                | LoginMethod::OAuthAccessToken { .. }
                | LoginMethod::OAuthAuthorizationCode(_)
                | LoginMethod::OAuthClientCredentials(_)
        ) {
            return DPoPBindingUnsupportedSnafu {
                reason: crate::config::connection_config::DPOP_BOUND_SESSION_REQUIREMENT,
            }
            .fail();
        }
        if xp_backend.is_some() {
            return DPoPBindingUnsupportedSnafu {
                reason: "isn't supported when a host backend handles login",
            }
            .fail();
        }
    }

    if let Some(backend) = xp_backend {
        tracing::info!("Delegating login to the registered host backend");
        return Ok(backend
            .authenticate(login_parameters, session_parameters)
            .await?);
    }

    // Optional settings
    tracing::debug!(
        account_name = %login_parameters.account_name,
        server_url = %login_parameters.server_url,
        database = ?login_parameters.database,
        schema = ?login_parameters.schema,
        warehouse = ?login_parameters.warehouse,
        "Extracted connection settings"
    );

    // Session token bypass: the pre-acquired pair becomes the session.
    if let LoginMethod::SessionToken {
        session_token,
        master_token,
        master_validity_in_seconds,
    } = &login_parameters.login_method
    {
        let master_validity = master_validity_in_seconds.map(std::time::Duration::from_secs);
        let supplied_tokens = SessionTokens {
            session_token: session_token.clone(),
            master_token: master_token.clone(),
            session_id: None,
            session_expires_at: None,
            master_expires_at: master_validity.map(TokenExpiry::from_duration),
            master_validity,
        };
        let tokens = if login_parameters.validate_session_token {
            tracing::info!(
                "Session token authentication: validating tokens via token-request RENEW"
            );
            refresh_session(
                client,
                &login_parameters.server_url,
                &login_parameters.client_info,
                &supplied_tokens,
                None,
                retry_policy,
            )
            .await?
        } else {
            tracing::info!("Session token authentication: adopting tokens unvalidated");
            supplied_tokens
        };
        tracing::info!(
            session_id = tokens.session_id,
            "Session token authentication succeeded"
        );
        return Ok(LoginResult {
            tokens,
            session_parameters: None,
            database_name: None,
            schema_name: None,
            warehouse_name: None,
            role_name: None,
            server_version: None,
            dpop_key: None,
        });
    }

    if let LoginMethod::PatWithExternalSession { token, .. } = &login_parameters.login_method {
        return Ok(LoginResult {
            tokens: SessionTokens {
                session_token: token.clone(),
                master_token: SensitiveString::from(""),
                session_id: None,
                session_expires_at: None,
                master_expires_at: None,
                master_validity: None,
            },
            session_parameters: None,
            database_name: login_parameters.database.clone(),
            schema_name: login_parameters.schema.clone(),
            warehouse_name: login_parameters.warehouse.clone(),
            role_name: login_parameters.role.clone(),
            server_version: None,
            dpop_key: None,
        });
    }

    // For interactive auth methods (external browser and MFA) that write a
    // token to the cache, acquire a per-<user, host> prompt-lock so that only
    // one connection in a pool drives the interactive step.  Waiters block
    // here, then re-read the cache inside `auth_request_data` (the existing
    // cache lookups serve as the post-lock double-check).  The lock is held
    // across `auth_request_data` + `send_login_request` + the EXT_AUTHN retry
    // block so the token is fully persisted before waiters proceed.
    // OAuth Authorization Code takes its own per-key guard. A fresh browser
    // login returns that guard with the pending cache commit and this
    // function holds it through GS validation; cache hits release it inside
    // the OAuth flow, before login is sent.
    let _prompt_guard: Option<prompt_lock::PromptGuard> = if let Some(locks) = prompt_locks {
        match &login_parameters.login_method {
            LoginMethod::ExternalBrowser {
                username,
                client_store_temporary_credential: true,
                ..
            } if prompt_lock::is_eligible(
                true,
                login_parameters.disable_parallel_user_prompt,
                username,
            ) =>
            {
                tracing::debug!(%username, "Acquiring external-browser prompt lock");
                // ID-token keys hash only `snowflake` + `username`; `idp` and
                // `role` are excluded by `build_cache_key`, so leave them empty.
                let lock_key = CacheKey {
                    token_type: TokenType::IdToken,
                    idp: String::new(),
                    snowflake: normalize_url(&login_parameters.server_url),
                    username: normalize_identifier(username),
                    role: String::new(),
                };
                Some(prompt_lock::acquire(locks, &lock_key).await)
            }
            LoginMethod::UserPasswordMfa {
                username,
                client_store_temporary_credential: true,
                ..
            } if prompt_lock::is_eligible(
                true,
                login_parameters.disable_parallel_user_prompt,
                username,
            ) =>
            {
                tracing::debug!(%username, "Acquiring MFA prompt lock");
                let lock_key = CacheKey {
                    token_type: TokenType::MfaToken,
                    idp: String::new(),
                    snowflake: normalize_url(&login_parameters.server_url),
                    username: normalize_identifier(username),
                    role: String::new(),
                };
                Some(prompt_lock::acquire(locks, &lock_key).await)
            }
            _ => None,
        }
    } else {
        None
    };

    // Build the login request data (handles all auth methods including Okta SAML exchange).
    // For prompt-locked callers the existing cache lookups inside this function
    // (lines for ID token / MFA token) serve as the post-lock double-check.
    let mut oauth_attempt = None;
    let mut login_request_data = auth_request_data_with_pending(
        clients,
        login_parameters,
        session_parameters,
        token_cache.clone(),
        prompt_locks,
        retry_policy,
        &mut oauth_attempt,
    )
    .await?;
    set_bound_session_key(login_parameters, &mut login_request_data)?;
    tracing::Span::current().record("login_name", &login_request_data.login_name);
    let mut login_request = AuthRequest {
        data: login_request_data,
        in_flight_ctx: None,
    };

    tracing::debug!(
        authenticator = ?login_request.data.authenticator,
        login_name = ?login_request.data.login_name,
        "Login request prepared (secrets redacted)"
    );

    // Send the actual login request
    let initial_response = send_login_request(
        client,
        login_parameters,
        &login_request,
        retry_policy,
        LoginHttpOptions::standard(),
    )
    .await?;
    let mut auth_response = complete_duo_challenge(
        client,
        login_parameters,
        &login_request,
        initial_response,
        retry_policy,
        login_deadline,
    )
    .await?;

    // Revoke cached token and retry if cached token caused failure
    if !auth_response.success {
        let code = parse_gs_code_or_unavailable(auth_response.code.as_deref());

        // Cached token (ID token or MFA) rejected with an EXT_AUTHN error:
        // evict it and retry via the normal interactive flow.
        if login_request.data.token_from_cache_used && EXT_AUTHN_ERROR_CODES.contains(&code) {
            if let Some((username, role, token_type)) = match &login_parameters.login_method {
                LoginMethod::ExternalBrowser { username, .. } => Some((
                    username.as_str(),
                    login_parameters.role.as_deref().unwrap_or(""),
                    TokenType::IdToken,
                )),
                LoginMethod::UserPasswordMfa { username, .. } => {
                    Some((username.as_str(), "", TokenType::MfaToken))
                }
                _ => None,
            } {
                tracing::warn!(
                    code,
                    %token_type,
                    "Cached token rejected, evicting and retrying"
                );
                remove_token_from_cache(
                    &login_parameters.server_url,
                    username,
                    role,
                    token_type,
                    token_cache.clone(),
                )
                .await;
                let mut retry_data = auth_request_data(
                    clients,
                    login_parameters,
                    session_parameters,
                    None,
                    prompt_locks,
                    retry_policy,
                )
                .await?;
                set_bound_session_key(login_parameters, &mut retry_data)?;
                login_request = AuthRequest {
                    data: retry_data,
                    in_flight_ctx: None,
                };
                let retry_response = send_login_request(
                    client,
                    login_parameters,
                    &login_request,
                    retry_policy,
                    LoginHttpOptions::standard(),
                )
                .await?;
                auth_response = complete_duo_challenge(
                    client,
                    login_parameters,
                    &login_request,
                    retry_response,
                    retry_policy,
                    login_deadline,
                )
                .await?;
            }
        }
        // OAuth refresh-on-failure: when GS rejects an already cached or
        // refreshed access token with 390303 / 390318, replay the login once.
        // For Authorization Code we first evict the cached access token (and
        // any DPoP-bundled entry) so the replay exercises the refresh-token
        // leg or, failing that, the interactive flow. A fresh browser token
        // is not replayed, whether or not credential caching is on: a second
        // pass would open another browser, so that attempt ends with the
        // original GS error.
        // Client Credentials has no cache, so the replay re-hits the IdP
        // token endpoint. Legacy `OAuthAccessToken` bubbles the error since
        // the caller supplies the token directly.
        else if OAUTH_REFRESH_ERROR_CODES.contains(&code) {
            let mut should_retry = false;
            match &login_parameters.login_method {
                LoginMethod::OAuthAuthorizationCode(cfg) => {
                    if oauth_attempt
                        .as_ref()
                        .is_some_and(|attempt| attempt.from_interactive_flow)
                    {
                        tracing::debug!(
                            code,
                            "Fresh OAuth browser token was rejected; not opening the browser again"
                        );
                    } else {
                        tracing::debug!(
                            code = code,
                            oauth_type = "OAUTH_AUTHORIZATION_CODE",
                            "OAuth access token cache eviction triggered by Snowflake error code {code}"
                        );
                        evict_oauth_authorization_code_cache(
                            cfg,
                            &login_parameters.server_url,
                            login_parameters.role.as_deref().unwrap_or(""),
                            token_cache.clone(),
                            false,
                        )
                        .await;
                        should_retry = true;
                    }
                }
                LoginMethod::OAuthClientCredentials(_) => {
                    // No cache to evict for CC (tokens are not persisted);
                    // the replay re-acquires from the IdP token endpoint.
                    tracing::debug!(
                        code = code,
                        oauth_type = "OAUTH_CLIENT_CREDENTIALS",
                        "Re-acquiring OAuth client-credentials access token after Snowflake error code {code}"
                    );
                    should_retry = true;
                }
                _ => {}
            }
            if should_retry {
                tracing::debug!("Retrying login after OAuth refresh");
                let mut retry_data = auth_request_data_with_pending(
                    clients,
                    login_parameters,
                    session_parameters,
                    token_cache.clone(),
                    prompt_locks,
                    retry_policy,
                    &mut oauth_attempt,
                )
                .await?;
                set_bound_session_key(login_parameters, &mut retry_data)?;
                login_request = AuthRequest {
                    data: retry_data,
                    in_flight_ctx: None,
                };
                let retry_response = send_login_request(
                    client,
                    login_parameters,
                    &login_request,
                    retry_policy,
                    LoginHttpOptions::standard(),
                )
                .await?;
                auth_response = complete_duo_challenge(
                    client,
                    login_parameters,
                    &login_request,
                    retry_response,
                    retry_policy,
                    login_deadline,
                )
                .await?;
            }
        }
    }

    // If retry failed or unrecoverable, evict tokens from cache and fail
    if !auth_response.success {
        let message = auth_response
            .message
            .unwrap_or_else(|| "Unknown error".to_string());
        tracing::error!(message = %message, "Snowflake login failed");
        let code = parse_gs_code_or_unavailable(auth_response.code.as_deref());
        if OAUTH_IDENTITY_MISMATCH_ERROR_CODES.contains(&code)
            && let LoginMethod::OAuthAuthorizationCode(cfg) = &login_parameters.login_method
        {
            tracing::debug!(
                code,
                "OAuth token identity was rejected; evicting cached access, DPoP, and refresh tokens"
            );
            evict_oauth_authorization_code_cache(
                cfg,
                &login_parameters.server_url,
                login_parameters.role.as_deref().unwrap_or(""),
                token_cache.clone(),
                true,
            )
            .await;
        }
        if EXT_AUTHN_ERROR_CODES.contains(&code) {
            let evictable = match &login_parameters.login_method {
                LoginMethod::UserPasswordMfa { username, .. } => {
                    Some((username.as_str(), "", TokenType::MfaToken))
                }
                LoginMethod::ExternalBrowser { username, .. } => Some((
                    username.as_str(),
                    login_parameters.role.as_deref().unwrap_or(""),
                    TokenType::IdToken,
                )),
                _ => None,
            };
            if let Some((username, role, token_type)) = evictable {
                tracing::warn!(code, %token_type, "Evicting cached token after terminal login failure");
                remove_token_from_cache(
                    &login_parameters.server_url,
                    username,
                    role,
                    token_type,
                    token_cache.clone(),
                )
                .await;
            }
        }
        let from_interactive_oauth = oauth_attempt
            .as_ref()
            .is_some_and(|attempt| attempt.from_interactive_flow);
        let reauthentication_required = is_reauthentication_required(
            code,
            &login_parameters.login_method,
            from_interactive_oauth,
        );
        LoginSnafu {
            message,
            code,
            reauthentication_required,
        }
        .fail()?;
    }

    tracing::debug!("Login successful, extracting session tokens");

    // Fresh browser credentials were held in memory for this attempt. GS
    // accepted the token, so they may now be reused by later connections.
    if let Some(pending) = oauth_attempt
        .take()
        .and_then(|attempt| attempt.pending_cache_commit)
    {
        pending.commit(token_cache.clone()).await;
    }

    // If success - cache response tokens (MFA or ID token) when caching is enabled.
    // Also, for IdToken, respect IdP consent: skip caching when explicitly denied.
    let cacheable_token: Option<(&str, &str, TokenType, &SensitiveString)> =
        match &login_parameters.login_method {
            LoginMethod::UserPasswordMfa {
                username,
                client_store_temporary_credential: true,
                ..
            } => auth_response
                .data
                .mfa_token
                .as_ref()
                .map(|t| (username.as_str(), "", TokenType::MfaToken, t)),
            LoginMethod::ExternalBrowser {
                username,
                client_store_temporary_credential: true,
                ..
            } if login_request.data.consent_cache_id_token != Some(false) => {
                // `build_cache_key` drops `role` for ID tokens; empty is intentional.
                auth_response
                    .data
                    .id_token
                    .as_ref()
                    .map(|t| (username.as_str(), "", TokenType::IdToken, t))
            }
            _ => None,
        };
    if let Some((username, role, token_type, token)) = cacheable_token {
        store_token_in_cache(
            &login_parameters.server_url,
            username,
            role,
            token_type,
            token.reveal(),
            token_cache,
        )
        .await;
    }

    // Extract tokens and session id from response
    let session_token = auth_response
        .data
        .token
        .context(MissingResponseFieldSnafu {
            field: "session token",
        })?;

    let master_token = auth_response
        .data
        .master_token
        .context(MissingResponseFieldSnafu {
            field: "master token",
        })?;

    let session_id = auth_response
        .data
        .session_id
        .context(MissingResponseFieldSnafu {
            field: "session ID",
        })?;

    let session_expires_at = auth_response.data.validity.map(TokenExpiry::from_duration);
    let master_expires_at = auth_response
        .data
        .master_validity
        .map(TokenExpiry::from_duration);

    // Extract session parameters from auth response
    let session_params = auth_response.data._parameters.map(|params| {
        params
            .into_iter()
            .filter_map(|param| {
                Setting::from_session_parameter_json(&param._value)
                    .map(|setting| (param._name.to_uppercase(), setting))
            })
            .collect::<HashMap<String, Setting>>()
    });

    // Extract server-echoed sessionInfo names separately so they can be
    // stored on the connection as `final_session_names` (not mixed into
    // session parameters).
    let (database_name, schema_name, warehouse_name, role_name) =
        match &auth_response.data.session_info {
            Some(info) => (
                info.database_name.clone(),
                info.schema_name.clone(),
                info.warehouse_name.clone(),
                info.role_name.clone(),
            ),
            None => (None, None, None, None),
        };

    let server_version = auth_response.data.server_version.clone();

    if login_parameters.enable_dpop_bound_session && auth_response.data.dpop_bound != Some(true) {
        return DPoPSessionNotBoundSnafu.fail();
    }
    let session_dpop_key = if auth_response.data.dpop_bound == Some(true) {
        if login_request.data.dpop_key.is_none() {
            tracing::warn!(
                "Snowflake bound the session to a DPoP key, but the login sent no DPoP proof; \
                 requests on this session will be rejected"
            );
        }
        login_request.data.dpop_key.clone()
    } else {
        None
    };

    tracing::info!(
        session_id,
        session_validity_secs = auth_response.data.validity.map(|d| d.as_secs()),
        master_validity_secs = auth_response.data.master_validity.map(|d| d.as_secs()),
        session_params_count = session_params.as_ref().map(|p| p.len()),
        server_version = server_version.as_deref(),
        dpop_bound = session_dpop_key.is_some(),
        "Snowflake login completed successfully"
    );
    Ok(LoginResult {
        tokens: SessionTokens {
            session_token,
            master_token,
            session_id: Some(session_id),
            session_expires_at,
            master_expires_at,
            master_validity: auth_response.data.master_validity,
        },
        session_parameters: session_params,
        database_name,
        schema_name,
        warehouse_name,
        role_name,
        server_version,
        dpop_key: session_dpop_key
            .map(|key| DPoPSessionKey::new(key, auth_response.data.dpop_nonce.clone())),
    })
}

fn master_token_for_authenticated_request<'a>(
    tokens: &'a SessionTokens,
    operation: &'static str,
) -> Result<&'a SensitiveString, RestError> {
    tokens
        .master_token_for_renewal()
        .context(MissingMasterTokenSnafu { operation })
}

/// `POST /session/token-request` with HTTP retries. Used for RENEW ([`renew_session`]) and
/// ISSUE ([`issue_token`]).
#[allow(clippy::too_many_arguments)]
async fn send_token_request_with_retry(
    client: &reqwest::Client,
    server_url: &str,
    client_info: &ClientInfo,
    tokens: &SessionTokens,
    request_type: &str,
    operation: &'static str,
    service_name: Option<&str>,
    dpop_key: Option<&DPoPSessionKey>,
    retry_policy: &RetryPolicy,
) -> Result<(StatusCode, String), RestError> {
    let master_token = master_token_for_authenticated_request(tokens, operation)?;
    let token_url = Url::parse(server_url)
        .and_then(|base| base.join(TOKEN_REQUEST_PATH))
        .context(UrlJoinSnafu {
            path: TOKEN_REQUEST_PATH,
        })?;
    let service_name_header = parse_service_name_header(service_name)?;

    // Build request body per gosnowflake: {"oldSessionToken": "...", "requestType": "RENEW"|"ISSUE"}
    let body = serde_json::json!({
        "oldSessionToken": tokens.session_token.reveal(),
        "requestType": request_type,
    });
    let request_id = uuid::Uuid::new_v4().to_string();
    // Authenticate with master token, not session token
    let auth_header = format!("Snowflake Token=\"{}\"", master_token.reveal());
    let ua = user_agent(client_info);

    let build_request = || {
        // request_guid is regenerated on each retry, requestId stays the same
        let request = client
            .post(token_url.clone())
            .query(&[
                ("requestId", request_id.as_str()),
                ("request_guid", &uuid::Uuid::new_v4().to_string()),
            ])
            .header(header::AUTHORIZATION, &auth_header)
            .header(header::ACCEPT, "application/json")
            .header("User-Agent", &ua);
        apply_service_name_header(request, service_name_header.as_ref()).json(&body)
    };

    let binding = dpop_key.map(|key| DPoPBinding::new(key, master_token.reveal()));
    // Token-request is POST but idempotent server-side (safe to retry)
    let http_ctx = HttpContext::new(Method::POST, TOKEN_REQUEST_PATH)
        .allow_post_retry()
        .with_dpop(binding);

    execute_with_retry(build_request, &http_ctx, retry_policy, |resp| async move {
        let status = resp.status();
        if !status.is_success() {
            return Ok((status, String::new()));
        }
        let text = resp.text().await.context(TransportSnafu)?;
        Ok((status, text))
    })
    .await
    .context(HttpRetrySnafu {
        context: operation,
        ids: QueryIds::default(),
    })
}

/// Refresh an expired session token using the master token.
///
/// When a session token expires (indicated by HTTP 401), this function can be called
/// to obtain new tokens without requiring a full re-authentication. A session with no
/// master token returns [`RestError::MissingMasterToken`] before any request is built.
/// A session bound to `dpop_key` proves possession with `ath` over the master token.
pub async fn refresh_session(
    client: &reqwest::Client,
    server_url: &str,
    client_info: &ClientInfo,
    tokens: &SessionTokens,
    dpop_key: Option<&DPoPSessionKey>,
    retry_policy: &RetryPolicy,
) -> Result<SessionTokens, RestError> {
    renew_session(
        client,
        server_url,
        client_info,
        tokens,
        None,
        dpop_key,
        retry_policy,
    )
    .await
    .map(|renewed| renewed.tokens)
}

/// Tokens from a successful RENEW and the session-token validity the server
/// reported for them (`validityInSecondsST`).
#[derive(Debug, Clone)]
pub struct RenewedSession {
    pub tokens: SessionTokens,
    pub session_validity: Option<Duration>,
}

/// [`refresh_session`], also returning the session validity the server reported.
#[tracing::instrument(skip(client, client_info, tokens, service_name, dpop_key, retry_policy))]
pub async fn renew_session(
    client: &reqwest::Client,
    server_url: &str,
    client_info: &ClientInfo,
    tokens: &SessionTokens,
    service_name: Option<&str>,
    dpop_key: Option<&DPoPSessionKey>,
    retry_policy: &RetryPolicy,
) -> Result<RenewedSession, RestError> {
    tracing::info!(session_id = tokens.session_id, "Refreshing session token");

    let (status, body_text) = send_token_request_with_retry(
        client,
        server_url,
        client_info,
        tokens,
        "RENEW",
        "session refresh",
        service_name,
        dpop_key,
        retry_policy,
    )
    .await?;

    if !status.is_success() {
        tracing::error!(status = %status, "Session refresh request failed");
        return SessionRefreshSnafu { status }.fail();
    }

    let refresh_response: RefreshSessionResponse = serde_json::from_str(&body_text)
        .context(ResponseFormatSnafu)
        .context(InvalidSnowflakeResponseSnafu)?;

    if !refresh_response.success {
        let message = refresh_response
            .message
            .unwrap_or_else(|| "Unknown error".to_string());
        let code = parse_gs_code_or_unavailable(refresh_response.code.as_deref());
        tracing::error!(code, message = %message, "Session refresh failed");
        // GS 390113/390114/390115 on the refresh endpoint all mean the master
        // token can never be renewed (not found, expired, or invalid).
        // Surface the discriminable MasterTokenTerminal variant, carrying the
        // real code, so callers can mark the connection expired, mirroring
        // the query-response path in read_response_json.
        if MASTER_TOKEN_TERMINAL_CODES.contains(&code) {
            return MasterTokenTerminalSnafu { code }.fail();
        }
        return SessionRefreshFailedSnafu { message, code }.fail();
    }

    let data = refresh_response.data.context(MissingResponseFieldSnafu {
        field: "session refresh data",
    })?;

    let session_expires_at = data.validity.map(TokenExpiry::from_duration);
    let master_expires_at = data.master_validity.map(TokenExpiry::from_duration);

    tracing::info!(
        session_id = data.session_id,
        session_validity_secs = data.validity.map(|d| d.as_secs()),
        master_validity_secs = data.master_validity.map(|d| d.as_secs()),
        "Session refreshed successfully"
    );

    Ok(RenewedSession {
        tokens: SessionTokens {
            session_token: data.session_token,
            master_token: data.master_token,
            session_id: Some(data.session_id),
            session_expires_at,
            master_expires_at,
            master_validity: data.master_validity,
        },
        session_validity: data.validity,
    })
}

/// Result of a token request (ISSUE or RENEW).
pub struct TokenRequestResult {
    pub session_token: SensitiveString,
    /// Validity in seconds as returned by the server.
    /// `None` when the server omits the validity field.
    pub validity_in_seconds: Option<i64>,
}

impl TokenRequestResult {
    pub(crate) fn new(session_token: SensitiveString, validity: Option<Duration>) -> Self {
        Self {
            session_token,
            validity_in_seconds: validity.and_then(|d| i64::try_from(d.as_secs()).ok()),
        }
    }
}

impl std::fmt::Debug for TokenRequestResult {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TokenRequestResult")
            .field("session_token", &"[REDACTED]")
            .field("validity_in_seconds", &self.validity_in_seconds)
            .finish()
    }
}

/// Sends an ISSUE token request, which returns a new session token and leaves
/// the session's own tokens unchanged. RENEW goes through [`renew_session`].
///
/// This uses the same endpoint and authentication as [`renew_session`].
/// A session with no master token returns [`RestError::MissingMasterToken`]
/// before any request is built. A session bound to `dpop_key` proves possession
/// with `ath` over the master token.
pub async fn issue_token(
    client: &reqwest::Client,
    server_url: &str,
    client_info: &ClientInfo,
    tokens: &SessionTokens,
    service_name: Option<&str>,
    dpop_key: Option<&DPoPSessionKey>,
    retry_policy: &RetryPolicy,
) -> Result<TokenRequestResult, RestError> {
    let request_type = "ISSUE";
    let (status, body_text) = send_token_request_with_retry(
        client,
        server_url,
        client_info,
        tokens,
        request_type,
        "token request",
        service_name,
        dpop_key,
        retry_policy,
    )
    .await?;

    if !status.is_success() {
        return TokenRequestHttpSnafu {
            operation: request_type.to_string(),
            status,
        }
        .fail();
    }

    let token_response: TokenRequestResponse = serde_json::from_str(&body_text)
        .context(ResponseFormatSnafu)
        .context(InvalidSnowflakeResponseSnafu)?;

    if !token_response.success {
        let message = token_response
            .message
            .unwrap_or_else(|| "Unknown error".to_string());
        let code = parse_gs_code_or_unavailable(token_response.code.as_deref());
        return TokenRequestFailedSnafu {
            operation: request_type.to_string(),
            message,
            code,
        }
        .fail();
    }

    let data = token_response.data.context(MissingResponseFieldSnafu {
        field: "token request data",
    })?;

    Ok(TokenRequestResult::new(data.session_token, data.validity))
}

#[tracing::instrument(
    skip(query_parameters, session_token, query_input, crl_manager, roots),
    fields(sql)
)]
pub async fn snowflake_query<'a>(
    query_parameters: QueryParameters,
    session_token: impl AsRef<str>,
    query_input: QueryInput<'a>,
    options: QueryOptions,
    crl_manager: ConnectionCrl,
    roots: RootStoreProvider,
) -> Result<query_response::Response, RestError> {
    let client = build_tls_http_client(&query_parameters.client_info, crl_manager, roots).await?;
    snowflake_query_with_client(
        &client,
        query_parameters,
        session_token,
        query_input,
        options,
        None,
    )
    .await
}

/// Resolve a [`DetachableQueryOutcome`] into a final result by polling inline
/// when the query was detached. Used by callers that don't need the
/// two-phase split.
async fn resolve_sync_outcome(
    outcome: DetachableQueryOutcome,
    client: &reqwest::Client,
    query_parameters: &QueryParameters,
    session_token: &str,
    retry_policy: &RetryPolicy,
) -> Result<query_response::Response, RestError> {
    match outcome {
        DetachableQueryOutcome::Completed(result) => result,
        DetachableQueryOutcome::Detached(detached_ctx) => {
            poll_detached_result(
                client,
                query_parameters,
                session_token,
                &detached_ctx,
                retry_policy,
            )
            .await
        }
    }
}

/// Execute a query with a caller-supplied HTTP client and [`QueryOptions`].
///
/// See [`QueryOptions`] for the rarely-varied knobs (retry policy, execution
/// mode, caller-supplied `requestId`); every field defaults to the common
/// case, so most callers pass `QueryOptions::default()`.
#[tracing::instrument(
    skip(
        client,
        query_parameters,
        session_token,
        query_input,
        options,
        xp_backend
    ),
    fields(sql)
)]
pub async fn snowflake_query_with_client<'a>(
    client: &reqwest::Client,
    query_parameters: QueryParameters,
    session_token: impl AsRef<str>,
    query_input: QueryInput<'a>,
    options: QueryOptions,
    xp_backend: Option<&dyn crate::xp_backend::XpHost>,
) -> Result<query_response::Response, RestError> {
    let session_token = session_token.as_ref();
    let retry_policy = options.retry_policy.clone();
    let outcome = snowflake_query_with_client_detachable(
        client,
        &query_parameters,
        session_token,
        query_input,
        options,
        xp_backend,
    )
    .await;
    resolve_sync_outcome(
        outcome,
        client,
        &query_parameters,
        session_token,
        &retry_policy,
    )
    .await
}

/// Internal variant that returns [`DetachableQueryOutcome`] so callers
/// can separate the POST phase from the poll phase when handling
/// session-token refresh.
pub(crate) async fn snowflake_query_with_client_detachable<'a>(
    client: &reqwest::Client,
    query_parameters: &QueryParameters,
    session_token: &str,
    query_input: QueryInput<'a>,
    options: QueryOptions,
    xp_backend: Option<&dyn crate::xp_backend::XpHost>,
) -> DetachableQueryOutcome {
    let QueryOptions {
        retry_policy,
        execution_mode,
        request_id,
    } = options;
    let request_id = request_id.unwrap_or_else(Uuid::new_v4);

    if let Some(backend) = xp_backend {
        let backend_options = crate::xp_backend::XpHostQueryOptions {
            execution_mode,
            request_id,
        };
        let result = backend
            .execute_query(&query_input, query_parameters, backend_options)
            .await
            .map_err(RestError::from)
            .and_then(|response| {
                let ids = QueryIds {
                    request_id: Some(request_id),
                    query_id: response.data.query_id.clone(),
                };
                into_query_result(response, &ids)
            });
        return result.into();
    }

    // Async mode path (legacy, opt-in): POST only. The caller polls, so a
    // session refresh retries the poll instead of submitting again.
    if matches!(execution_mode, QueryExecutionMode::Async) {
        return match async_exec::submit_statement_async(
            client,
            query_parameters,
            session_token,
            &query_input,
            request_id,
            &retry_policy,
            None,
        )
        .await
        {
            Err(error) => DetachableQueryOutcome::Completed(Err(error)),
            Ok(submitted) => {
                let ids = QueryIds {
                    request_id: Some(request_id),
                    query_id: submitted.query_id.clone(),
                };
                if async_exec::should_poll_for_completion(&submitted.response) {
                    match submitted.get_result_url {
                        Some(result_url) => DetachableQueryOutcome::Detached(Box::new(
                            DetachedContext::new(result_url, &ids),
                        )),
                        None => {
                            DetachableQueryOutcome::Completed(MissingResultUrlSnafu { ids }.fail())
                        }
                    }
                } else {
                    into_query_result(submitted.response, &ids).into()
                }
            }
        };
    }

    // Sync mode (default): use requestId-based retry for connection failures
    execute_sync_query(
        client,
        query_parameters,
        session_token,
        &query_input,
        request_id,
        &retry_policy,
    )
    .await
    .unwrap_or_else(|e| DetachableQueryOutcome::Completed(Err(e)))
}

/// Build [`RestError::QueryFailed`] from a Snowflake query-response envelope.
pub(super) fn query_failed_from_response(
    response: query_response::Response,
    ids: &QueryIds,
) -> RestError {
    let message = response
        .message
        .unwrap_or_else(|| "Unknown error".to_owned());
    let code = try_parse_gs_code(response.code.as_deref());
    let query_context = response.data.query_context.clone();
    QueryFailedSnafu {
        message,
        code,
        sql_state: response.data.sql_state,
        ids: ids.clone(),
        query_context,
    }
    .build()
}

/// Map a Snowflake query response into a `Result`, converting
/// `response.success == false` into `RestError::QueryFailed`.
pub(super) fn into_query_result(
    response: query_response::Response,
    ids: &QueryIds,
) -> Result<query_response::Response, RestError> {
    if !response.success {
        return Err(query_failed_from_response(response, ids));
    }
    Ok(response)
}

/// Execute a single sync query request with HTTP-level retries.
///
/// The `requestId` is stable across every HTTP attempt inside
/// `execute_with_retry` so that Snowflake can dedupe replays via its usual
/// request-id machinery. The first attempt is sent as a fresh request; every
/// replay (attempt ≥ 2) additionally carries `retryCount` and `retryReason`,
/// which the server uses for dedup and retry observability. If the retry
/// budget is exhausted the error surfaces as [`RestError::HttpRetry`].
async fn execute_sync_query<'a>(
    client: &reqwest::Client,
    query_parameters: &QueryParameters,
    session_token: &str,
    query_input: &QueryInput<'a>,
    request_id: uuid::Uuid,
    retry_policy: &RetryPolicy,
) -> Result<DetachableQueryOutcome, RestError> {
    // guarded with: log_query_text, log_query_parameters
    match query_log_fields(query_parameters, query_input) {
        (Some(sql), bindings) => tracing::info!(
            request_id = %request_id,
            sql = sql,
            bindings = bindings,
            "Executing sync query"
        ),
        (None, _) => tracing::debug!(request_id = %request_id, "Executing sync query"),
    }

    let query_request = query_request::Request {
        sql_text: query_input.sql.clone(),
        async_exec: false,
        sequence_id: 1,
        query_submission_time: SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_millis() as i64,
        is_internal: false,
        describe_only: query_input.describe_only,
        parameters: query_input.query_parameters.clone(),
        bindings: query_input.bindings,
        bind_stage: query_input.bind_stage.clone(),
        query_context: query_input.query_context.clone(),
    };

    let query_url = Url::parse(query_parameters.server_url.as_str())
        .and_then(|base| base.join(QUERY_REQUEST_PATH))
        .context(UrlJoinSnafu {
            path: QUERY_REQUEST_PATH,
        })?;

    // Base query parameters. `retryCount`/`retryReason` are appended for
    // every HTTP replay inside `execute_with_retry` below (attempt ≥ 2) so
    // the server can dedupe replays and correlate retry causes.
    let base_query_params = vec![
        ("requestId", request_id.to_string()),
        ("request_guid", Uuid::new_v4().to_string()),
    ];

    let send_start = Instant::now();
    let external_session_header =
        parse_external_session_header(query_parameters.external_session_id_str())?;
    let service_name_header = parse_service_name_header(query_parameters.service_name.as_deref())?;
    let build_request = |state: &RetryState| {
        let mut params = base_query_params.clone();
        let mut retry_params = get_retry_params(state, query_parameters);
        params.append(&mut retry_params);
        apply_json_content_type(apply_query_headers(
            client.post(query_url.clone()),
            &query_parameters.client_info,
            session_token,
            external_session_header.as_ref(),
            service_name_header.as_ref(),
        ))
        .query(&params)
        .json(&query_request)
    };

    let http_ctx = async_exec::query_http_context(Method::POST, QUERY_REQUEST_PATH, retry_policy)
        .allow_post_retry()
        .with_dpop(query_parameters.dpop_binding(session_token));

    let response = execute_with_retry_state(build_request, &http_ctx, retry_policy, |response| {
        async_exec::read_query_http_response(response, retry_policy.query_read_timeout)
    })
    .await
    .context(HttpRetrySnafu {
        context: "query request",
        ids: QueryIds {
            request_id: Some(request_id),
            query_id: None,
        },
    })?;

    let query_response = response.parse()?;

    let elapsed_ms = send_start.elapsed().as_secs_f64() * 1000.0;
    tracing::debug!(
        elapsed_ms,
        request_id = %request_id,
        query_id = query_response.data.query_id.as_deref().unwrap_or_default(),
        "Sync query response received"
    );

    let ids = QueryIds {
        request_id: Some(request_id),
        query_id: query_response.data.query_id.clone(),
    };
    if async_exec::should_poll_for_completion(&query_response) {
        let result_url = async_exec::extract_result_url_from_response(
            &query_parameters.server_url,
            &query_response,
        )?
        .with_context(|| MissingResultUrlSnafu { ids: ids.clone() })?;
        let detached_context = DetachedContext::new(result_url, &ids);
        return Ok(DetachableQueryOutcome::Detached(Box::new(detached_context)));
    }

    Ok(into_query_result(query_response, &ids).into())
}

pub(crate) async fn poll_detached_result(
    client: &reqwest::Client,
    query_parameters: &QueryParameters,
    session_token: &str,
    detached_ctx: &DetachedContext,
    retry_policy: &RetryPolicy,
) -> Result<query_response::Response, RestError> {
    let DetachedContext {
        request_id,
        query_id,
        ..
    } = detached_ctx;
    tracing::debug!(
        request_id = ?request_id,
        query_id = query_id.as_deref().unwrap_or_default(),
        "polling detached query for completion"
    );
    let response = async_exec::poll_detached_query(
        client,
        query_parameters,
        session_token,
        detached_ctx,
        retry_policy,
    )
    .await?;
    into_query_result(
        response,
        &QueryIds {
            request_id: Some(*request_id),
            query_id: query_id.clone(),
        },
    )
}

/// New blocking facade that uses the async engine under the hood.
#[tracing::instrument(
    skip(client, query_parameters, session_token, query_input),
    fields(sql)
)]
pub async fn snowflake_query_async_style<'a, S: AsRef<str>>(
    client: &reqwest::Client,
    query_parameters: &QueryParameters,
    session_token: S,
    query_input: &QueryInput<'a>,
    retry_policy: &RetryPolicy,
    request_id: Uuid,
) -> Result<query_response::Response, RestError> {
    async_exec::execute_blocking_with_async(
        client,
        query_parameters,
        session_token.as_ref(),
        query_input,
        request_id,
        retry_policy,
    )
    .await
}

/// Fetch the result of a previously executed query by its Snowflake Query ID.
///
/// Issues `GET /queries/{query_id}/result` using the connection's session token,
/// validates the response, and returns the parsed query response on success.
/// Returns `RestError` so callers can use `RefreshContext` for token refresh.
#[tracing::instrument(skip(client, query_parameters, session_token, xp_backend))]
pub async fn snowflake_get_query_result(
    client: &reqwest::Client,
    query_parameters: &QueryParameters,
    session_token: &str,
    query_id: &str,
    retry_policy: &RetryPolicy,
    xp_backend: Option<&dyn crate::xp_backend::XpHost>,
) -> Result<query_response::Response, RestError> {
    tracing::info!(query_id = query_id, "Fetching query result");

    let ids = QueryIds {
        request_id: None,
        query_id: Some(query_id.to_owned()),
    };
    if let Some(backend) = xp_backend {
        return into_query_result(backend.get_query_result(query_id).await?, &ids);
    }

    let result_url = format!(
        "{}/queries/{}/result",
        query_parameters.server_url, query_id
    );
    let query_response = async_exec::poll_query_status(
        client,
        query_parameters,
        session_token,
        &result_url,
        retry_policy,
        &ids,
    )
    .await?;

    into_query_result(query_response, &ids)
}

/// Result of a query status check via the monitoring endpoint.
#[derive(Debug, Default)]
pub struct QueryStatusResult {
    pub status_name: String,
    pub error_code: Option<i32>,
    pub error_message: Option<String>,
    pub end_time: i64,
    pub start_time: i64,
    pub total_duration: i32,
    pub query_id: String,
    pub session_id: i64,
    pub sql_text: String,
    pub warehouse_id: i64,
    pub warehouse_name: Option<String>,
    pub warehouse_external_size: Option<String>,
    pub warehouse_server_type: Option<String>,
    pub state: String,
}

const MONITORING_QUERIES_PATH: &str = "/monitoring/queries/";

/// Check the status of a query by its ID via the `/monitoring/queries/{query_id}` endpoint.
#[tracing::instrument(skip(client, query_parameters, session_token, xp_backend))]
pub async fn get_query_status(
    client: &reqwest::Client,
    query_parameters: &QueryParameters,
    session_token: &SensitiveString,
    query_id: &str,
    retry_policy: &RetryPolicy,
    xp_backend: Option<&dyn crate::xp_backend::XpHost>,
) -> Result<QueryStatusResult, RestError> {
    use crate::http::retry::{HttpContext, execute_with_retry};

    if let Some(backend) = xp_backend {
        let body = backend.get_query_status(query_id).await?;
        let parsed: QueryStatusResponse = match serde_json::from_str(&body) {
            Ok(parsed) => parsed,
            Err(error) => {
                return Err(crate::xp_backend::XpHostError::protocol(format!(
                    "backend operation `get_query_status` returned a monitoring body the driver \
                 could not parse: {error}"
                ))
                .into());
            }
        };
        let ids = QueryIds {
            request_id: None,
            query_id: Some(query_id.to_owned()),
        };
        return query_status_from_monitoring_body(parsed, &ids);
    }

    let mut url = Url::parse(&query_parameters.server_url)
        .and_then(|base| base.join(MONITORING_QUERIES_PATH))
        .context(UrlJoinSnafu {
            path: MONITORING_QUERIES_PATH,
        })?;

    {
        let url_str = url.to_string();
        url.path_segments_mut()
            .map_err(|()| InvalidUrlSnafu { url: url_str }.build())?
            .push(query_id);
    }

    let token_str = session_token.reveal();
    let external_session_header =
        parse_external_session_header(query_parameters.external_session_id_str())?;
    let service_name_header = parse_service_name_header(query_parameters.service_name.as_deref())?;
    let build_request = || {
        apply_query_headers(
            client.get(url.clone()),
            &query_parameters.client_info,
            token_str.as_ref(),
            external_session_header.as_ref(),
            service_name_header.as_ref(),
        )
        .query(&[
            ("requestId", Uuid::new_v4().to_string()),
            ("request_guid", Uuid::new_v4().to_string()),
        ])
    };

    let http_ctx = HttpContext::new(Method::GET, MONITORING_QUERIES_PATH)
        .with_dpop(query_parameters.dpop_binding(token_str));
    let ids = QueryIds {
        request_id: None,
        query_id: Some(query_id.to_owned()),
    };
    let response = execute_with_retry(
        build_request,
        &http_ctx,
        retry_policy,
        |r| async move { Ok(r) },
    )
    .await
    .with_context(|_| HttpRetrySnafu {
        context: "query status",
        ids: ids.clone(),
    })?;

    let body: QueryStatusResponse =
        read_response_json::<Option<QueryStatusResponseData>>(response).await?;

    query_status_from_monitoring_body(body, &ids)
}

/// Map a parsed `/monitoring/queries/{id}` body to [`QueryStatusResult`].
///
/// An empty `queries` array is the server saying the id is unknown, not a
/// missing field. Legacy Python returns `NO_DATA` and Node `NO_QUERY_DATA`.
fn query_status_from_monitoring_body(
    body: QueryStatusResponse,
    ids: &QueryIds,
) -> Result<QueryStatusResult, RestError> {
    if !body.success {
        let message = body.message.unwrap_or_else(|| "Unknown error".to_owned());
        let code = try_parse_gs_code(body.code.as_deref());
        return QueryFailedSnafu {
            message,
            code,
            sql_state: None::<String>,
            ids: ids.clone(),
            query_context: None,
        }
        .fail();
    }

    let data = body.data.context(MissingResponseFieldSnafu {
        field: "data in monitoring response",
    })?;

    let Some(query_entry) = data.queries.into_iter().next() else {
        return Ok(QueryStatusResult {
            status_name: "NO_DATA".to_owned(),
            query_id: ids.query_id.clone().unwrap_or_default(),
            ..Default::default()
        });
    };

    let error_code = try_parse_gs_code(query_entry.error_code.as_deref())
        .and_then(|c| if c == 0 { None } else { Some(c) });

    let error_message = if error_code.is_some() {
        query_entry.error_message.filter(|m| !m.is_empty())
    } else {
        None
    };

    Ok(QueryStatusResult {
        status_name: query_entry.status,
        error_code,
        error_message,
        end_time: query_entry.end_time,
        start_time: query_entry.start_time,
        total_duration: query_entry.total_duration,
        query_id: query_entry.id,
        session_id: query_entry.session_id,
        sql_text: query_entry.sql_text,
        warehouse_id: query_entry.warehouse_id,
        warehouse_name: query_entry.warehouse_name,
        warehouse_external_size: query_entry.warehouse_external_size,
        warehouse_server_type: query_entry.warehouse_server_type,
        state: query_entry.state,
    })
}

type QueryStatusResponse = SnowflakeResponse<Option<QueryStatusResponseData>>;

#[derive(Debug, serde::Deserialize)]
struct QueryStatusResponseData {
    queries: Vec<QueryStatusEntry>,
}

#[derive(Debug, serde::Deserialize)]
struct QueryStatusEntry {
    status: String,
    #[serde(
        rename = "errorCode",
        default,
        deserialize_with = "deserialize_string_or_int"
    )]
    error_code: Option<String>,
    #[serde(rename = "errorMessage")]
    error_message: Option<String>,
    #[serde(rename = "endTime", default)]
    end_time: i64,
    #[serde(rename = "startTime", default)]
    start_time: i64,
    #[serde(rename = "totalDuration", default)]
    total_duration: i32,
    #[serde(default)]
    id: String,
    #[serde(rename = "sessionId", default)]
    session_id: i64,
    #[serde(rename = "sqlText", default)]
    sql_text: String,
    #[serde(rename = "warehouseId", default)]
    warehouse_id: i64,
    #[serde(rename = "warehouseName")]
    warehouse_name: Option<String>,
    #[serde(rename = "warehouseExternalSize")]
    warehouse_external_size: Option<String>,
    #[serde(rename = "warehouseServerType")]
    warehouse_server_type: Option<String>,
    #[serde(default)]
    state: String,
}

/// Snowflake returns `errorCode` as either a JSON string (`"002003"`) or an
/// integer (`0`). This deserializer accepts both and normalises to `Option<String>`.
fn deserialize_string_or_int<'de, D>(deserializer: D) -> Result<Option<String>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    use serde::Deserialize;
    let value = Option::<serde_json::Value>::deserialize(deserializer)?;
    match value {
        Some(serde_json::Value::String(s)) => Ok(Some(s)),
        Some(serde_json::Value::Number(n)) => Ok(Some(n.to_string())),
        Some(serde_json::Value::Null) | None => Ok(None),
        Some(other) => Err(serde::de::Error::custom(format!(
            "expected string or number for errorCode, got {other}"
        ))),
    }
}

/// Outcome of a [`snowflake_abort_query`] call. A server-declined abort
/// (the query was not running — e.g. already completed, or never started) is
/// an expected outcome, not an error — only genuine failures (bad handle,
/// transport, session) propagate as `Err`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AbortOutcome {
    /// The query was running and the abort was acknowledged.
    Aborted,
    /// The query was not running (e.g. already completed, or never
    /// started); nothing to abort.
    NotRunning,
}

#[allow(clippy::large_enum_variant)]
pub(crate) enum DetachableQueryOutcome {
    Completed(Result<query_response::Response, RestError>),
    Detached(Box<DetachedContext>),
}

impl From<Result<query_response::Response, RestError>> for DetachableQueryOutcome {
    fn from(result: Result<query_response::Response, RestError>) -> Self {
        Self::Completed(result)
    }
}

#[derive(Debug, Clone)]
pub(crate) struct DetachedContext {
    request_id: Uuid,
    result_url: String,
    query_id: Option<String>,
}

impl DetachedContext {
    pub(crate) fn new(result_url: String, query_ids: &QueryIds) -> Self {
        Self {
            request_id: query_ids.request_id.unwrap_or_else(Uuid::new_v4),
            result_url,
            query_id: query_ids.query_id.clone(),
        }
    }

    pub(crate) fn query_id(&self) -> Option<&str> {
        self.query_id.as_deref()
    }
}

/// Abort a running query by its Snowflake Query ID.
///
/// Issues `POST /queries/{query_id}/abort-request` with an empty JSON body.
/// Returns `Ok(AbortOutcome::Aborted)` when the server acknowledges the abort
/// (`success: true`), or `Ok(AbortOutcome::NotRunning)` when it declines
/// (the query was not running — e.g. already completed, or never started) —
/// this is a normal outcome, not an error. Transport, parse, and
/// session-token errors still propagate as `Err`.
fn abort_outcome_from_backend(outcome: crate::xp_backend::BackendCancelOutcome) -> AbortOutcome {
    match outcome {
        crate::xp_backend::BackendCancelOutcome::Cancelled => AbortOutcome::Aborted,
        crate::xp_backend::BackendCancelOutcome::NotRunning => AbortOutcome::NotRunning,
    }
}

#[tracing::instrument(skip(client, query_parameters, session_token, xp_backend))]
pub async fn snowflake_abort_query(
    client: &reqwest::Client,
    query_parameters: &QueryParameters,
    session_token: &str,
    query_id: &str,
    xp_backend: Option<&dyn crate::xp_backend::XpHost>,
) -> Result<AbortOutcome, RestError> {
    if let Some(backend) = xp_backend {
        return Ok(abort_outcome_from_backend(
            backend
                .cancel_query(crate::xp_backend::BackendCancelTarget::QueryId(query_id))
                .await?,
        ));
    }

    let abort_url = format!(
        "{}/queries/{}/abort-request",
        query_parameters.server_url, query_id
    );

    let request = apply_json_content_type(apply_query_auth(
        client.post(&abort_url),
        query_parameters,
        session_token,
    )?)
    .json(&serde_json::json!({}))
    .build()
    .context(RequestConstructionSnafu {
        request: "abort_query",
    })?;

    let response = dpop::execute(
        client,
        request,
        query_parameters.dpop_binding(session_token),
    )
    .await
    .context(CommunicationSnafu {
        context: "Failed to execute abort query request",
    })?;

    let abort_response: query_response::AbortQueryResponse = read_response_json(response).await?;

    Ok(if abort_response.success {
        AbortOutcome::Aborted
    } else {
        AbortOutcome::NotRunning
    })
}

/// Cancel a running query by its client-generated `requestId` (not its
/// server-assigned `queryId`).
///
/// Issues `POST /queries/v1/abort-request` with the JSON body
/// `{ "sqlText": <sql>, "requestId": <request_id> }`. The `requestId` in the
/// body identifies the in-flight query to abort; the `requestId` query
/// parameter is this abort request's own id (a fresh uuid), consistent with
/// every other Snowflake REST call.
///
/// The endpoint returns HTTP 200 for business-logic outcomes — the real result
/// is in the JSON envelope. Mirrors [`snowflake_abort_query`]: returns
/// `Ok(AbortOutcome::Aborted)` when the server acknowledges the abort
/// (`success: true`, meaning the request was *processed*, not a guarantee the
/// query stopped), or `Ok(AbortOutcome::NotRunning)` when it declines
/// (`success: false` — the query was not running) — a normal outcome, not an
/// error. Session-token expiry (`390112`) and other transport/parse failures
/// still propagate as `Err` (`read_response_json` maps `390112` to
/// `SessionExpired` centrally so `with_valid_session` can renew-and-retry).
#[tracing::instrument(skip(client, query_parameters, session_token, sql_text, xp_backend))]
pub async fn snowflake_cancel_query(
    client: &reqwest::Client,
    query_parameters: &QueryParameters,
    session_token: &str,
    request_id: &str,
    sql_text: &str,
    xp_backend: Option<&dyn crate::xp_backend::XpHost>,
) -> Result<AbortOutcome, RestError> {
    if let Some(backend) = xp_backend {
        return Ok(abort_outcome_from_backend(
            backend
                .cancel_query(crate::xp_backend::BackendCancelTarget::RequestId {
                    request_id,
                    sql_text,
                })
                .await?,
        ));
    }

    let abort_url = Url::parse(query_parameters.server_url.as_str())
        .and_then(|base| base.join(ABORT_REQUEST_PATH))
        .context(UrlJoinSnafu {
            path: ABORT_REQUEST_PATH,
        })?;

    tracing::debug!(
        method = %Method::POST,
        host = abort_url.host_str().unwrap_or("<none>"),
        path = abort_url.path(),
        "outbound HTTP call"
    );

    let client_start_time = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis().to_string())
        .unwrap_or_else(|_| "0".to_owned());

    let request = apply_json_content_type(apply_query_auth(
        client.post(abort_url),
        query_parameters,
        session_token,
    )?)
    .query(&[
        ("requestId", uuid::Uuid::new_v4().to_string()),
        ("request_guid", uuid::Uuid::new_v4().to_string()),
        ("clientStartTime", client_start_time),
        ("retryCount", "0".to_owned()),
    ])
    .json(&serde_json::json!({
        "sqlText": sql_text,
        "requestId": request_id,
    }))
    .build()
    .context(RequestConstructionSnafu {
        request: "cancel_query",
    })?;

    let response = dpop::execute(
        client,
        request,
        query_parameters.dpop_binding(session_token),
    )
    .await
    .context(CommunicationSnafu {
        context: "Failed to execute cancel query request",
    })?;

    tracing::debug!(status = response.status().as_u16(), "HTTP response");

    let cancel_response: query_response::AbortQueryResponse = read_response_json(response).await?;

    // `success: false` here is a business-logic decline (the query was not
    // running), not a failure — session-token expiry (390112) has already been
    // mapped to `SessionExpired` by `read_response_json`.
    Ok(if cancel_response.success {
        AbortOutcome::Aborted
    } else {
        AbortOutcome::NotRunning
    })
}

/// Standard Snowflake JSON response envelope: `{success, code, message, data: T}`.
///
/// Every REST endpoint parsed by [`read_response_json`] returns this shape; the
/// generic `T` is the endpoint-specific payload. Keeping the envelope uniform
/// lets `read_response_json` inspect `success` + `code` centrally and map
/// body-level `390112` (session-token expired) to [`RestError::SessionExpired`]
/// for the single-flight `RefreshContext` refresh path — without each caller
/// having to re-implement that check.
#[derive(Debug, serde::Deserialize)]
#[serde(bound(deserialize = "T: serde::de::Deserialize<'de> + Default"))]
pub struct SnowflakeResponse<T> {
    pub success: bool,
    #[serde(default)]
    pub code: Option<String>,
    #[serde(default)]
    pub message: Option<String>,
    /// GS sends an explicit `"data": null` for some responses (e.g.
    /// ROLLBACK/COMMIT with no active transaction); absent and explicit-null
    /// collapse to `T::default()`, matching how the Python and Node drivers
    /// handle it.
    #[serde(default, deserialize_with = "deserialize_null_as_default")]
    pub data: T,
}

fn deserialize_null_as_default<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    D: serde::Deserializer<'de>,
    T: serde::de::Deserialize<'de> + Default,
{
    Ok(Option::<T>::deserialize(deserializer)?.unwrap_or_default())
}

pub(crate) async fn read_response_json<T>(
    response: reqwest::Response,
) -> Result<SnowflakeResponse<T>, RestError>
where
    T: serde::de::DeserializeOwned + Default,
{
    let status = response.status();
    let text = response.text().await;
    if !status.is_success() {
        let body_len = text.as_ref().map_or("Unknown error".len(), String::len) as u64;
        return Err(response_status_error(status, Some(body_len)));
    }

    let text = text
        .context(ResponseTextSnafu)
        .context(InvalidSnowflakeResponseSnafu)?;
    parse_response_json(text.as_bytes())
}

fn response_status_error(status: StatusCode, body_len: Option<u64>) -> RestError {
    if status == StatusCode::UNAUTHORIZED {
        return SessionExpiredSnafu.build();
    }

    let message = match body_len {
        Some(body_len) => format!("Unexpected response, body length {body_len}."),
        None => "Unexpected response.".to_owned(),
    };
    InvalidSnowflakeResponseSnafu.into_error(ResponseStatusSnafu { status, message }.build())
}

fn parse_response_json<T>(body: &[u8]) -> Result<SnowflakeResponse<T>, RestError>
where
    T: serde::de::DeserializeOwned + Default,
{
    tracing::debug!(response_len = body.len(), "Received HTTP response");
    let parsed: SnowflakeResponse<T> = serde_json::from_slice(body)
        .context(ResponseFormatSnafu)
        .context(InvalidSnowflakeResponseSnafu)?;

    // 2xx with `success:false, code:"390112"` means the session token expired.
    // Surface it as SessionExpired so the RefreshContext can refresh and retry,
    // matching the HTTP 401 branch above.
    if !parsed.success && try_parse_gs_code(parsed.code.as_deref()) == Some(SESSION_TOKEN_EXPIRED) {
        return SessionExpiredSnafu.fail();
    }

    // 2xx with `success:false, code:"390113"/"390114"/"390115"` means the
    // master token can never be renewed. Surface it so RefreshContext can set
    // `is_master_token_expired = true` and propagate `MasterTokenTerminal` to
    // the caller, carrying the real code.
    if !parsed.success
        && let Some(code) = try_parse_gs_code(parsed.code.as_deref())
        && MASTER_TOKEN_TERMINAL_CODES.contains(&code)
    {
        return MasterTokenTerminalSnafu { code }.fail();
    }

    Ok(parsed)
}

async fn build_tls_http_client(
    client_info: &ClientInfo,
    crl_manager: ConnectionCrl,
    roots: RootStoreProvider,
) -> Result<reqwest::Client, RestError> {
    create_tls_client_with_proxy_prepared(
        client_info.tls_config.clone(),
        Some(&client_info.proxy_config),
        crl_manager,
        roots,
    )
    .await
    .context(CrlValidationSnafu)
}

fn aws_wif_tls_config(tls_config: &crate::tls::TlsConfig) -> crate::tls::TlsConfig {
    let mut tls_config = tls_config.clone();
    tls_config.verify_certificates = true;
    tls_config.verify_hostname = true;
    tls_config
}

pub(crate) async fn aws_wif_sdk_http_client(
    login_parameters: &LoginParameters,
    crl_manager: ConnectionCrl,
    roots: RootStoreProvider,
) -> Result<Option<AwsSdkReqwestClient>, RestError> {
    let LoginMethod::WorkloadIdentity(cfg) = &login_parameters.login_method else {
        return Ok(None);
    };
    if !matches!(
        cfg.provider,
        crate::config::rest_parameters::WifProvider::Aws
    ) {
        return Ok(None);
    }
    let tls_config = aws_wif_tls_config(&login_parameters.client_info.tls_config);
    AwsSdkReqwestClient::build_prepared(
        &tls_config,
        Some(&login_parameters.client_info.proxy_config),
        crl_manager,
        roots,
    )
    .await
    .context(WifSdkHttpClientSnafu)
    .map(Some)
}

pub(crate) fn authorization_header(session_token: &str, use_bearer: bool) -> header::HeaderValue {
    let value = if use_bearer {
        format!("Bearer {session_token}")
    } else {
        format!("Snowflake Token=\"{session_token}\"")
    };
    header::HeaderValue::from_str(&value).expect("authorization header construction must succeed")
}

pub(crate) fn json_header_value() -> header::HeaderValue {
    header::HeaderValue::from_static("application/json")
}

const EXTERNAL_SESSION_ID_HEADER: &str = "X-Snowflake-External-Session-ID";
const SERVICE_NAME_HEADER: &str = "X-Snowflake-Service";

pub(crate) fn parse_external_session_header(
    external_session_id: Option<&str>,
) -> Result<Option<header::HeaderValue>, RestError> {
    external_session_id
        .map(|id| {
            header::HeaderValue::from_str(id).context(InvalidHeaderValueSnafu {
                name: EXTERNAL_SESSION_ID_HEADER,
            })
        })
        .transpose()
}

pub(crate) fn parse_service_name_header(
    service_name: Option<&str>,
) -> Result<Option<header::HeaderValue>, RestError> {
    service_name
        .map(|id| {
            header::HeaderValue::from_str(id).context(InvalidHeaderValueSnafu {
                name: SERVICE_NAME_HEADER,
            })
        })
        .transpose()
}

pub(crate) fn apply_query_headers(
    builder: reqwest::RequestBuilder,
    client_info: &ClientInfo,
    session_token: &str,
    external_session_header: Option<&header::HeaderValue>,
    service_name_header: Option<&header::HeaderValue>,
) -> reqwest::RequestBuilder {
    let builder = builder
        .header(
            header::AUTHORIZATION,
            authorization_header(session_token, external_session_header.is_some()),
        )
        .header(header::ACCEPT, json_header_value())
        .header("User-Agent", user_agent(client_info));
    let builder = match external_session_header {
        Some(value) => builder.header(EXTERNAL_SESSION_ID_HEADER, value.clone()),
        None => builder,
    };
    apply_service_name_header(builder, service_name_header)
}

pub(crate) fn apply_service_name_header(
    builder: reqwest::RequestBuilder,
    service_name_header: Option<&header::HeaderValue>,
) -> reqwest::RequestBuilder {
    match service_name_header {
        Some(value) => builder.header(SERVICE_NAME_HEADER, value.clone()),
        None => builder,
    }
}

pub(crate) fn apply_query_auth(
    builder: reqwest::RequestBuilder,
    query_parameters: &QueryParameters,
    session_token: &str,
) -> Result<reqwest::RequestBuilder, RestError> {
    let external_session_header =
        parse_external_session_header(query_parameters.external_session_id_str())?;
    let service_name_header = parse_service_name_header(query_parameters.service_name.as_deref())?;
    Ok(apply_query_headers(
        builder,
        &query_parameters.client_info,
        session_token,
        external_session_header.as_ref(),
        service_name_header.as_ref(),
    ))
}

pub(crate) fn apply_json_content_type(builder: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
    builder.header(header::CONTENT_TYPE, json_header_value())
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct QueryIds {
    pub request_id: Option<Uuid>,
    pub query_id: Option<String>,
}

#[derive(Debug, Snafu, error_trace::ErrorTrace)]
pub enum RestError {
    #[snafu(display("{operation} timed out after {budget:?}"))]
    #[snafu(visibility(pub(crate)))]
    OperationTimeout {
        operation: String,
        budget: std::time::Duration,
        /// Empty on login timeout; filled on the statement-poll path.
        ids: QueryIds,
        #[snafu(implicit)]
        location: Location,
    },
    #[snafu(display("Authentication failed: {source}"))]
    Authentication {
        source: AuthError,
        #[snafu(implicit)]
        location: Location,
    },
    #[snafu(display("Native Okta SSO failed: {source}"))]
    NativeOkta {
        source: native_okta::NativeOktaError,
        #[snafu(implicit)]
        location: Location,
    },
    #[snafu(display("External browser SSO failed: {source}"))]
    ExternalBrowser {
        source: external_browser::ExternalBrowserError,
        #[snafu(implicit)]
        location: Location,
    },
    #[snafu(display("OAuth flow failed: {source}"))]
    OAuthFlow {
        source: oauth::OAuthError,
        #[snafu(implicit)]
        location: Location,
    },
    #[snafu(display("DPoP session binding failed: {source}"))]
    DPoPBinding {
        source: crate::crypto::dpop::DPoPError,
        #[snafu(implicit)]
        location: Location,
    },
    #[snafu(display("'enable_dpop_bound_session' {reason}"))]
    DPoPBindingUnsupported {
        reason: &'static str,
        #[snafu(implicit)]
        location: Location,
    },
    #[snafu(display(
        "The server did not bind the session to the DPoP key; DPoP-bound sessions are \
         not enabled for this account"
    ))]
    DPoPSessionNotBound {
        #[snafu(implicit)]
        location: Location,
    },
    #[snafu(display("Workload Identity Federation attestation failed: {source}"))]
    WorkloadIdentityAttestation {
        source: workload_identity::AttestationError,
        #[snafu(implicit)]
        location: Location,
    },
    #[snafu(display("Invalid Snowflake response"))]
    InvalidSnowflakeResponse {
        source: SnowflakeResponseError,
        #[snafu(implicit)]
        location: Location,
    },
    #[snafu(display("Session expired - reauthentication required"))]
    SessionExpired {
        #[snafu(implicit)]
        location: Location,
    },
    #[snafu(display("{}", master_token_terminal_detail(Some(*code))))]
    MasterTokenTerminal {
        /// The real GS code (390113/390114/390115) that triggered this. Always
        /// present here — this variant is only constructed at the server
        /// round-trip detection sites.
        code: i32,
        #[snafu(implicit)]
        location: Location,
    },
    #[snafu(display("Failed to communicate with Snowflake"))]
    Communication {
        context: String,
        source: reqwest::Error,
        #[snafu(implicit)]
        location: Location,
    },
    #[snafu(display("Failed to build request: {request}"))]
    RequestConstruction {
        request: String,
        source: reqwest::Error,
        #[snafu(implicit)]
        location: Location,
    },
    #[snafu(display("Invalid HTTP header value for {name}"))]
    InvalidHeaderValue {
        name: &'static str,
        source: header::InvalidHeaderValue,
        #[snafu(implicit)]
        location: Location,
    },
    #[snafu(display("TLS client creation failed"))]
    CrlValidation {
        source: TlsError,
        #[snafu(implicit)]
        location: Location,
    },
    /// Building the AWS SDK transport for Workload Identity failed. Distinct
    /// from [`RestError::CrlValidation`] so a refused crypto provider in a
    /// `fips` build does not surface as a generic CRL-named TLS error: the
    /// cause travels in the message, which is what support and compliance need
    /// to see first.
    #[snafu(display("Failed to build the Workload Identity HTTP client: {source}"))]
    WifSdkHttpClient {
        #[snafu(source(from(TlsError, Box::new)))]
        source: Box<TlsError>,
        #[snafu(implicit)]
        location: Location,
    },
    #[snafu(display("Login error: {message}, code: {code}"))]
    LoginError {
        message: String,
        code: i32,
        /// True when `code` is reauth-shaped AND the driver can re-drive the
        /// credential-acquisition flow itself for this login method — the
        /// conjunction of both predicates, per [`is_reauthentication_required`].
        reauthentication_required: bool,
        #[snafu(implicit)]
        location: Location,
    },
    #[snafu(display("Failed to build Snowflake URL for {path}: {source}"))]
    UrlJoin {
        path: &'static str,
        source: url::ParseError,
        #[snafu(implicit)]
        location: Location,
    },
    #[snafu(display("This session has no master token, so {operation} cannot be performed"))]
    MissingMasterToken {
        operation: &'static str,
        #[snafu(implicit)]
        location: Location,
    },
    #[snafu(display("Session refresh HTTP request failed with status {status}"))]
    SessionRefresh {
        status: reqwest::StatusCode,
        #[snafu(implicit)]
        location: Location,
    },
    #[snafu(display("Session refresh failed: {message} (code: {code})"))]
    SessionRefreshFailed {
        message: String,
        code: i32,
        #[snafu(implicit)]
        location: Location,
    },
    #[snafu(display("Token request ({operation}) HTTP request failed with status {status}"))]
    TokenRequestHttp {
        operation: String,
        status: reqwest::StatusCode,
        #[snafu(implicit)]
        location: Location,
    },
    #[snafu(display("Token request ({operation}) failed: {message} (code: {code})"))]
    TokenRequestFailed {
        operation: String,
        message: String,
        code: i32,
        #[snafu(implicit)]
        location: Location,
    },
    #[snafu(display("Heartbeat failed: {message} (code: {code})"))]
    Heartbeat {
        message: String,
        code: i32,
        #[snafu(implicit)]
        location: Location,
    },
    #[snafu(display("Missing response field: {field}"))]
    MissingResponseField {
        field: &'static str,
        #[snafu(implicit)]
        location: Location,
    },
    #[snafu(display("{message}"))]
    QueryFailed {
        message: String,
        /// Snowflake server error code (e.g. 1003 for syntax error).
        code: Option<i32>,
        /// ANSI SQL state code (e.g. "42000" for syntax error).
        sql_state: Option<String>,
        ids: QueryIds,
        #[snafu(implicit)]
        location: Location,
        /// Query context returned alongside the error response, if any.
        /// Allows callers to update the QCC even when the query itself failed.
        query_context: Option<query_response::QueryContext>,
    },
    /// Error 612 from async polling — triggers automatic retry with sync
    /// mode only on the first poll. If we've already made progress, don't retry.
    #[snafu(display("Async poll returned error 612 (result not found)"))]
    AsyncPollResultNotFound {
        /// True if this was the first poll attempt (safe to retry with sync).
        is_first_poll: bool,
        ids: QueryIds,
        #[snafu(implicit)]
        location: Location,
    },
    #[snafu(display("Async query response missing getResultUrl; cannot poll for completion"))]
    MissingResultUrl {
        ids: QueryIds,
        #[snafu(implicit)]
        location: Location,
    },
    #[snafu(display("Async query did not report a queryId"))]
    // Raised from `apis::database_driver_v1::statement` too, when a 200 comes back
    // with no usable id, so the selector has to be reachable outside this module.
    #[snafu(visibility(pub(crate)))]
    MissingQueryId {
        ids: QueryIds,
        #[snafu(implicit)]
        location: Location,
    },
    #[snafu(display("HTTP request failed after retries: {context}"))]
    HttpRetry {
        context: &'static str,
        /// Empty on login and logout; filled on query/poll HTTP failures.
        ids: QueryIds,
        source: crate::http::retry::HttpError,
        #[snafu(implicit)]
        location: Location,
    },
    #[snafu(display("Logout failed: {message} (code: {code})"))]
    Logout {
        message: String,
        code: i32,
        #[snafu(implicit)]
        location: Location,
    },
    #[snafu(display("Invalid URL ({url_safe})", url_safe = url_for_log(url)))]
    InvalidUrl {
        url: String,
        #[snafu(implicit)]
        location: Location,
    },
    #[snafu(display("Failed to encode telemetry payload: {reason}"))]
    PayloadEncode {
        reason: String,
        #[snafu(implicit)]
        location: Location,
    },
    #[snafu(display("{}", source.message))]
    #[snafu(visibility(pub(crate)))]
    #[snafu(context(false))]
    Backend {
        source: crate::xp_backend::XpHostError,
        #[snafu(implicit)]
        location: Location,
    },
}

impl RestError {
    /// Whether the external browser or OAuth authorization code flow ran past
    /// `authentication_timeout`.
    pub(crate) fn is_browser_flow_timeout(&self) -> bool {
        match self {
            RestError::ExternalBrowser { source, .. } => matches!(
                source,
                external_browser::ExternalBrowserError::AuthenticationTimeout { .. }
            ),
            RestError::OAuthFlow { source, .. } => matches!(
                source,
                oauth::OAuthError::BrowserTimeout { .. }
                    | oauth::OAuthError::AuthenticationTimeout { .. }
            ),
            _ => false,
        }
    }
}

#[derive(Debug, Snafu, error_trace::ErrorTrace)]
pub enum SnowflakeResponseError {
    #[snafu(display("Failed to parse Snowflake response {source}"))]
    ResponseFormat {
        source: serde_json::Error,
        #[snafu(implicit)]
        location: Location,
    },
    #[snafu(display("Failed to read Snowflake response text"))]
    ResponseText {
        source: reqwest::Error,
        #[snafu(implicit)]
        location: Location,
    },
    #[snafu(display("Snowflake responded with error status: {status}, message: {message}"))]
    ResponseStatus {
        status: reqwest::StatusCode,
        message: String,
        #[snafu(implicit)]
        location: Location,
    },
}

/// Single wording source for "master token can never be renewed", shared by
/// [`RestError::MasterTokenTerminal`]'s `Display`, the `ApiError` layer's
/// equivalent variant, and the proto `AuthenticationError.detail` text.
/// `client_api.py`'s `_append_detail` dedupes by exact substring, so any
/// paraphrase between these sites prints the GS code multiple times in the
/// user-visible message. `code` is `None` only for a client-side-predicted
/// expiry with no server round-trip — never fabricate a code for that case.
pub(crate) fn master_token_terminal_detail(code: Option<i32>) -> String {
    match code {
        Some(code) => {
            format!(
                "Master token can never be renewed - full re-authentication required (GS code {code})"
            )
        }
        None => "Master token can never be renewed - full re-authentication required".to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::param_names;
    use crate::config::rest_parameters::test_fixtures::test_client_info;
    use crate::token_cache::{
        CacheKey, TokenCache, TokenCacheError, TokenType, build_cache_key, normalize_identifier,
        normalize_url,
    };
    use std::collections::HashMap;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn login_past_browser_flow_budget_names_authentication_timeout() {
        let loc = snafu::location!();
        let login = |source| crate::apis::database_driver_v1::ApiError::Login {
            source: Box::new(source),
            location: loc,
        };
        let browser = login(RestError::ExternalBrowser {
            source: external_browser::ExternalBrowserError::AuthenticationTimeout {
                budget: std::time::Duration::from_secs(1),
                location: loc,
            },
            location: loc,
        });
        let oauth_browser = login(RestError::OAuthFlow {
            source: oauth::OAuthError::BrowserTimeout { location: loc },
            location: loc,
        });
        let oauth_budget = login(RestError::OAuthFlow {
            source: oauth::OAuthError::AuthenticationTimeout {
                elapsed_secs: 1,
                location: loc,
            },
            location: loc,
        });
        let okta = login(RestError::NativeOkta {
            source: native_okta::NativeOktaError::AuthenticationTimeout {
                budget: std::time::Duration::from_secs(1),
                location: loc,
            },
            location: loc,
        });

        let authentication_timeout = Some(String::from(param_names::AUTHENTICATION_TIMEOUT));
        assert_eq!(browser.parameter(), authentication_timeout);
        assert_eq!(oauth_browser.parameter(), authentication_timeout);
        assert_eq!(oauth_budget.parameter(), authentication_timeout);
        assert_eq!(okta.parameter(), None);
    }

    #[test]
    fn try_parse_gs_code_accepts_a_decimal_integer_and_rejects_missing_or_non_numeric_values() {
        assert_eq!(try_parse_gs_code(Some("390511")), Some(390511));
        assert_eq!(try_parse_gs_code(Some("not-a-number")), None);
        assert_eq!(try_parse_gs_code(None), None);
    }

    #[test]
    fn parse_gs_code_or_unavailable_uses_the_sentinel_when_parse_fails() {
        assert_eq!(parse_gs_code_or_unavailable(Some("390511")), 390511);
        assert_eq!(
            parse_gs_code_or_unavailable(Some("not-a-number")),
            GS_CODE_UNAVAILABLE
        );
        assert_eq!(parse_gs_code_or_unavailable(None), GS_CODE_UNAVAILABLE);
    }

    #[test]
    fn aws_wif_tls_config_keeps_peer_verification_enabled() {
        let input = crate::tls::TlsConfig {
            verify_certificates: false,
            verify_hostname: false,
            ..Default::default()
        };

        let output = aws_wif_tls_config(&input);

        assert!(output.verify_certificates);
        assert!(output.verify_hostname);
        assert!(!input.verify_certificates);
        assert!(!input.verify_hostname);
    }

    #[tokio::test]
    async fn aws_wif_sdk_http_client_is_absent_for_password_login() {
        let client = aws_wif_sdk_http_client(
            &test_login_params(),
            crate::crl::CrlManager::new().connection_crl(),
            RootStoreProvider::new(),
        )
        .await
        .expect("password login does not build an SDK client");
        assert!(client.is_none());
    }

    #[test]
    fn token_expiry_epoch_ms_is_about_an_hour_ahead() {
        let now_epoch_ms = current_epoch_millis();
        let expiry = TokenExpiry::from_duration(Duration::from_secs(3600));
        let ahead_by = expiry.epoch_ms - now_epoch_ms;
        assert!(
            (3_595_000..=3_605_000).contains(&ahead_by),
            "expected roughly an hour ahead of {now_epoch_ms}, got {}",
            expiry.epoch_ms
        );
    }

    #[test]
    fn token_expiry_epoch_ms_is_stable_across_reads() {
        let tokens = SessionTokens {
            session_token: "session".into(),
            master_token: "master".into(),
            session_id: Some(1),
            session_expires_at: Some(TokenExpiry::from_duration(Duration::from_secs(3600))),
            master_expires_at: None,
            master_validity: None,
        };
        let first = tokens.session_expires_at_epoch_ms();
        std::thread::sleep(Duration::from_millis(5));
        assert_eq!(first, tokens.session_expires_at_epoch_ms());
    }

    fn session_without_master_token() -> SessionTokens {
        SessionTokens {
            session_token: "session-token".into(),
            master_token: SensitiveString::from(""),
            session_id: None,
            session_expires_at: None,
            master_expires_at: None,
            master_validity: None,
        }
    }

    #[tokio::test]
    async fn refresh_session_rejects_absent_master_token_before_http() {
        let err = refresh_session(
            &reqwest::Client::new(),
            "http://127.0.0.1:1",
            &test_client_info(),
            &session_without_master_token(),
            None,
            &RetryPolicy::default(),
        )
        .await
        .expect_err("a session with no master token cannot be refreshed");

        assert!(
            matches!(
                err,
                RestError::MissingMasterToken {
                    operation: "session refresh",
                    ..
                }
            ),
            "expected MissingMasterToken, got {err:?}"
        );
        assert_eq!(
            err.to_string(),
            "This session has no master token, so session refresh cannot be performed"
        );
    }

    #[tokio::test]
    async fn issue_token_rejects_absent_master_token_before_http() {
        let err = issue_token(
            &reqwest::Client::new(),
            "http://127.0.0.1:1",
            &test_client_info(),
            &session_without_master_token(),
            None,
            None,
            &RetryPolicy::default(),
        )
        .await
        .expect_err("a session with no master token cannot issue a token request");

        assert!(
            matches!(
                err,
                RestError::MissingMasterToken {
                    operation: "token request",
                    ..
                }
            ),
            "expected MissingMasterToken, got {err:?}"
        );
        assert_eq!(
            err.to_string(),
            "This session has no master token, so token request cannot be performed"
        );
    }

    #[test]
    fn is_reauthentication_required_covers_id_token_and_oauth_codes() {
        let browser = LoginMethod::ExternalBrowser {
            username: "testuser".to_string(),
            authentication_timeout_secs: 120,
            client_store_temporary_credential: true,
            browser_redirect_port: 0,
        };
        assert!(is_reauthentication_required(
            ID_TOKEN_INVALID_LOGIN_REQUEST,
            &browser,
            false
        ));

        let oauth_access = LoginMethod::OAuthAccessToken {
            username: "testuser".to_string(),
            token: "token".into(),
        };
        for code in [OAUTH_ACCESS_TOKEN_INVALID, OAUTH_ACCESS_TOKEN_EXPIRED] {
            // OAuth v1 (raw access token, caller-supplied) must stay excluded:
            // legacy's positive `isinstance(auth_instance, AuthByOAuthBase)`
            // gate excludes it too.
            assert!(!is_reauthentication_required(code, &oauth_access, false));
        }
    }

    #[test]
    fn is_reauthentication_required_excludes_ordinary_login_failures() {
        let browser = LoginMethod::ExternalBrowser {
            username: "testuser".to_string(),
            authentication_timeout_secs: 120,
            client_store_temporary_credential: true,
            browser_redirect_port: 0,
        };
        assert!(!is_reauthentication_required(390100, &browser, false));
    }

    #[test]
    fn is_reauthentication_required_excludes_mfa_even_for_id_token_code() {
        // Cache-invalidation (evict + replay) is not reauthentication: the
        // driver reacquires nothing, the user must satisfy the second factor
        // again. Legacy's `AuthByUsrPwdMfa.reauthenticate()` returns
        // `{"success": False}` — no self-driven recovery.
        let mfa = LoginMethod::UserPasswordMfa {
            username: "testuser".to_string(),
            password: "testpass".into(),
            passcode_in_password: false,
            passcode: None,
            client_store_temporary_credential: true,
        };
        assert!(!is_reauthentication_required(
            ID_TOKEN_INVALID_LOGIN_REQUEST,
            &mfa,
            false
        ));
    }

    #[test]
    fn fresh_interactive_oauth_does_not_request_outer_reauthentication() {
        use crate::config::rest_parameters::{
            DEFAULT_AUTHENTICATION_TIMEOUT_SECS, OAuthAuthorizationCodeConfig, OAuthFlowOptions,
        };
        let method = LoginMethod::OAuthAuthorizationCode(Box::new(OAuthAuthorizationCodeConfig {
            username: "alice".to_string(),
            client_id: "cid".to_string(),
            client_secret: "shh".into(),
            authorization_url: None,
            token_url: None,
            token_url_raw: None,
            redirect_uri: None,
            scope: None,
            enable_single_use_refresh_tokens: false,
            disable_pkce: false,
            client_store_temporary_credential: false,
            flow_options: OAuthFlowOptions {
                enable_dpop: false,
                authentication_timeout_secs: DEFAULT_AUTHENTICATION_TIMEOUT_SECS,
            },
            browser_launcher: None,
            browser_response_renderer: None,
            redirect_input: None,
        }));
        for code in [OAUTH_ACCESS_TOKEN_INVALID, OAUTH_ACCESS_TOKEN_EXPIRED] {
            assert!(
                !is_reauthentication_required(code, &method, true),
                "a fresh browser token must not ask the wrapper to reauthenticate, code {code}"
            );
            assert!(
                is_reauthentication_required(code, &method, false),
                "a cached or refreshed token keeps reauthentication-required, code {code}"
            );
        }
    }

    #[test]
    fn set_duo_authn_fields_splits_appended_totp_out_of_password() {
        let mut data = AuthRequestData {
            password: Some("secret123456".into()), // pragma: allowlist secret
            ..Default::default()
        };

        set_duo_authn_fields(&mut data, true, None);

        assert_eq!(data.ext_authn_duo_method.as_deref(), Some("passcode"));
        assert_eq!(
            data.password.as_ref().map(|p| p.reveal().as_str()),
            Some("secret")
        );
        assert_eq!(
            data.passcode.as_ref().map(|p| p.reveal().as_str()),
            Some("123456")
        );
    }

    #[test]
    fn set_duo_authn_fields_sends_explicit_passcode_without_splitting_password() {
        let mut data = AuthRequestData {
            password: Some("secret".into()), // pragma: allowlist secret
            ..Default::default()
        };

        set_duo_authn_fields(&mut data, false, Some("654321".into()));

        assert_eq!(data.ext_authn_duo_method.as_deref(), Some("passcode"));
        assert_eq!(
            data.password.as_ref().map(|p| p.reveal().as_str()),
            Some("secret")
        );
        assert_eq!(
            data.passcode.as_ref().map(|p| p.reveal().as_str()),
            Some("654321")
        );
    }

    #[test]
    fn set_duo_authn_fields_does_not_split_short_password() {
        let mut data = AuthRequestData {
            password: Some("123456".into()), // pragma: allowlist secret
            ..Default::default()
        };

        set_duo_authn_fields(&mut data, true, None);

        assert_eq!(data.ext_authn_duo_method.as_deref(), Some("push"));
        assert_eq!(
            data.password.as_ref().map(|p| p.reveal().as_str()),
            Some("123456")
        );
        assert!(data.passcode.is_none());
    }

    #[test]
    fn set_duo_authn_fields_splits_multibyte_password_plus_ascii_totp() {
        let mut data = AuthRequestData {
            password: Some("café123456".into()), // pragma: allowlist secret
            ..Default::default()
        };

        set_duo_authn_fields(&mut data, true, None);

        assert_eq!(data.ext_authn_duo_method.as_deref(), Some("passcode"));
        assert_eq!(
            data.password.as_ref().map(|p| p.reveal().as_str()),
            Some("café")
        );
        assert_eq!(
            data.passcode.as_ref().map(|p| p.reveal().as_str()),
            Some("123456")
        );
    }

    #[test]
    fn peel_appended_duo_passcode_does_not_set_second_factor_fields() {
        // Cached MFA login peels first-factor PASSWORD but must not attach
        // PASSCODE / EXT_AUTHN_DUO_METHOD — the cached token is the second factor.
        let mut data = AuthRequestData {
            password: Some("secret123456".into()), // pragma: allowlist secret
            ..Default::default()
        };

        let code = peel_appended_duo_passcode(&mut data);

        assert_eq!(
            data.password.as_ref().map(|p| p.reveal().as_str()),
            Some("secret")
        );
        assert_eq!(code.as_ref().map(|p| p.reveal().as_str()), Some("123456"));
        assert!(data.ext_authn_duo_method.is_none());
        assert!(data.passcode.is_none());
    }

    struct StubTokenCache {
        store: Mutex<HashMap<String, String>>,
    }

    impl StubTokenCache {
        fn new() -> Self {
            Self {
                store: Mutex::new(HashMap::new()),
            }
        }

        /// Inserts a token keyed by the same `CacheKey` that `try_get_cached_token` and
        /// friends derive from `(server_url, username, role, token_type)`. `server_url`
        /// is a full URL (e.g. `"https://host.example.com"`) that is passed directly into
        /// `normalize_url`, matching how production helpers pass the full server URL.
        /// MFA and ID token flows use `idp: String::new()` per spec.
        fn with_token(
            server_url: &str,
            username: &str,
            role: &str,
            token_type: TokenType,
            value: &str,
        ) -> Self {
            let cache = Self::new();
            let key = CacheKey {
                token_type,
                idp: String::new(),
                snowflake: normalize_url(server_url),
                username: normalize_identifier(username),
                role: normalize_identifier(role),
            };
            cache
                .add_token(&key, value)
                .expect("test: add_token should succeed");
            cache
        }
    }

    impl TokenCache for StubTokenCache {
        fn add_token(&self, key: &CacheKey, token_value: &str) -> Result<(), TokenCacheError> {
            self.store
                .lock()
                .expect("test: lock poisoned")
                .insert(build_cache_key(key), token_value.to_string());
            Ok(())
        }

        fn remove_token(&self, key: &CacheKey) -> Result<(), TokenCacheError> {
            self.store
                .lock()
                .expect("test: lock poisoned")
                .remove(&build_cache_key(key));
            Ok(())
        }

        fn get_token(&self, key: &CacheKey) -> Result<Option<String>, TokenCacheError> {
            Ok(self
                .store
                .lock()
                .expect("test: lock poisoned")
                .get(&build_cache_key(key))
                .cloned())
        }
    }

    fn key_for(server_url: &str, username: &str, role: &str, token_type: TokenType) -> CacheKey {
        CacheKey {
            token_type,
            idp: String::new(),
            snowflake: normalize_url(server_url),
            username: normalize_identifier(username),
            role: normalize_identifier(role),
        }
    }

    fn test_login_params() -> LoginParameters {
        LoginParameters {
            account_name: "testaccount".to_string(),
            login_method: LoginMethod::Password {
                username: "testuser".to_string(),
                password: "testpass".into(),
                passcode_in_password: false,
                passcode: None,
            },
            server_url: "https://testaccount.snowflakecomputing.com".to_string(),
            database: None,
            schema: None,
            warehouse: None,
            role: None,
            secondary_roles: None,
            client_info: test_client_info(),
            session_parameters: None,
            spcs_token: None,
            disable_parallel_user_prompt: false,
            enable_dpop_bound_session: false,
            validate_session_token: true,
            browser_hooks: Default::default(),
        }
    }

    fn test_query_params() -> QueryParameters {
        QueryParameters {
            server_url: "http://127.0.0.1:1".to_string(),
            client_info: test_client_info(),
            log_max_query_length: 1024,
            log_query_text: false,
            log_query_parameters: false,
            include_retry_reason: false,
            external_session_id: None,
            service_name: None,
            dpop_key: None,
        }
    }

    #[derive(Default)]
    struct RecordingBackend {
        authenticate_calls: AtomicUsize,
        execute_query_calls: AtomicUsize,
        get_query_status_calls: AtomicUsize,
        get_query_result_calls: AtomicUsize,
        cancel_query_calls: AtomicUsize,
    }

    impl RecordingBackend {
        fn failure() -> crate::xp_backend::XpHostError {
            crate::xp_backend::XpHostError::protocol("backend invoked")
        }
    }

    #[async_trait::async_trait]
    impl crate::xp_backend::XpHost for RecordingBackend {
        async fn authenticate(
            &self,
            _params: &LoginParameters,
            _session_parameters: Option<&HashMap<String, String>>,
        ) -> crate::xp_backend::XpHostResult<LoginResult> {
            self.authenticate_calls.fetch_add(1, Ordering::Relaxed);
            Err(Self::failure())
        }

        async fn execute_query(
            &self,
            _input: &QueryInput<'_>,
            _params: &QueryParameters,
            _options: crate::xp_backend::XpHostQueryOptions,
        ) -> crate::xp_backend::XpHostResult<query_response::Response> {
            self.execute_query_calls.fetch_add(1, Ordering::Relaxed);
            Err(Self::failure())
        }

        async fn get_query_status(
            &self,
            _query_id: &str,
        ) -> crate::xp_backend::XpHostResult<String> {
            self.get_query_status_calls.fetch_add(1, Ordering::Relaxed);
            Err(Self::failure())
        }

        async fn get_query_result(
            &self,
            _query_id: &str,
        ) -> crate::xp_backend::XpHostResult<query_response::Response> {
            self.get_query_result_calls.fetch_add(1, Ordering::Relaxed);
            Err(Self::failure())
        }

        async fn cancel_query(
            &self,
            _target: crate::xp_backend::BackendCancelTarget<'_>,
        ) -> crate::xp_backend::XpHostResult<crate::xp_backend::BackendCancelOutcome> {
            self.cancel_query_calls.fetch_add(1, Ordering::Relaxed);
            Err(Self::failure())
        }

        async fn get_session_parameters(
            &self,
        ) -> crate::xp_backend::XpHostResult<HashMap<String, String>> {
            Err(Self::failure())
        }
    }

    #[tokio::test]
    async fn login_uses_backend_without_http() {
        let backend = RecordingBackend::default();
        let result = snowflake_login_with_client(
            &LoginClients::new(&reqwest::Client::new()),
            &test_login_params(),
            None,
            None,
            None,
            &RetryPolicy::default(),
            Some(&backend),
            None,
        )
        .await;

        assert!(matches!(result, Err(RestError::Backend { .. })));
        assert_eq!(backend.authenticate_calls.load(Ordering::Relaxed), 1);
    }

    #[tokio::test]
    async fn sync_query_uses_backend_without_http() {
        let backend = RecordingBackend::default();
        let result = snowflake_query_with_client(
            &reqwest::Client::new(),
            test_query_params(),
            "token",
            QueryInput::new("select 1"),
            QueryOptions::default(),
            Some(&backend),
        )
        .await;

        assert!(matches!(result, Err(RestError::Backend { .. })));
        assert_eq!(backend.execute_query_calls.load(Ordering::Relaxed), 1);
    }

    #[tokio::test]
    async fn async_submit_uses_backend_without_http() {
        let backend = RecordingBackend::default();
        let result = async_exec::submit_statement_async(
            &reqwest::Client::new(),
            &test_query_params(),
            "token",
            &QueryInput::new("select 1"),
            Uuid::new_v4(),
            &RetryPolicy::default(),
            Some(&backend),
        )
        .await;

        assert!(matches!(result, Err(RestError::Backend { .. })));
        assert_eq!(backend.execute_query_calls.load(Ordering::Relaxed), 1);
    }

    #[tokio::test]
    async fn query_result_uses_backend_without_http() {
        let backend = RecordingBackend::default();
        let result = snowflake_get_query_result(
            &reqwest::Client::new(),
            &test_query_params(),
            "token",
            "query-id",
            &RetryPolicy::default(),
            Some(&backend),
        )
        .await;

        assert!(matches!(result, Err(RestError::Backend { .. })));
        assert_eq!(backend.get_query_result_calls.load(Ordering::Relaxed), 1);
    }

    #[tokio::test]
    async fn query_status_uses_backend_without_http() {
        let backend = RecordingBackend::default();
        let params = test_query_params();
        let result = get_query_status(
            &reqwest::Client::new(),
            &params,
            &SensitiveString::from("token"),
            "query-id",
            &RetryPolicy::default(),
            Some(&backend),
        )
        .await;

        assert!(matches!(result, Err(RestError::Backend { .. })));
        assert_eq!(backend.get_query_status_calls.load(Ordering::Relaxed), 1);
    }

    #[tokio::test]
    async fn both_cancel_paths_use_backend_without_http() {
        let backend = RecordingBackend::default();
        let params = test_query_params();
        let abort = snowflake_abort_query(
            &reqwest::Client::new(),
            &params,
            "token",
            "query-id",
            Some(&backend),
        )
        .await;
        let cancel = snowflake_cancel_query(
            &reqwest::Client::new(),
            &params,
            "token",
            "request-id",
            "select 1",
            Some(&backend),
        )
        .await;

        assert!(matches!(abort, Err(RestError::Backend { .. })));
        assert!(matches!(cancel, Err(RestError::Backend { .. })));
        assert_eq!(backend.cancel_query_calls.load(Ordering::Relaxed), 2);
    }

    mod token_cache_helpers_tests {
        use super::*;

        async fn assert_get_store_remove_for(token_type: TokenType) {
            use std::sync::Arc;
            const SERVER: &str = "https://host.example.com";

            // try_get: returns cached token on hit
            let cache: Arc<dyn TokenCache> = Arc::new(StubTokenCache::with_token(
                SERVER, "alice", "", token_type, "tok_val",
            ));
            let result =
                try_get_cached_token(SERVER, "alice", "", token_type, Some(cache.clone())).await;
            assert_eq!(result.unwrap().reveal(), "tok_val");

            // try_get: returns None on cache miss
            let empty: Arc<dyn TokenCache> = Arc::new(StubTokenCache::new());
            assert!(
                try_get_cached_token(SERVER, "alice", "", token_type, Some(empty.clone()))
                    .await
                    .is_none()
            );

            // try_get: returns None when no cache provided
            assert!(
                try_get_cached_token(SERVER, "alice", "", token_type, None)
                    .await
                    .is_none()
            );

            // try_get: returns None for invalid URL
            assert!(
                try_get_cached_token("not-a-url", "alice", "", token_type, Some(empty.clone()))
                    .await
                    .is_none()
            );

            // try_get: returns None for empty cached value
            let empty_val: Arc<dyn TokenCache> = Arc::new(StubTokenCache::with_token(
                SERVER, "alice", "", token_type, "",
            ));
            assert!(
                try_get_cached_token(SERVER, "alice", "", token_type, Some(empty_val))
                    .await
                    .is_none()
            );

            // store + get round-trip
            let cache = Arc::new(StubTokenCache::new());
            store_token_in_cache(
                SERVER,
                "alice",
                "",
                token_type,
                "new_tok",
                Some(cache.clone() as Arc<dyn TokenCache>),
            )
            .await;
            let stored = cache
                .get_token(&key_for(SERVER, "alice", "", token_type))
                .unwrap();
            assert_eq!(stored.as_deref(), Some("new_tok"));

            // store: no panic when no cache
            store_token_in_cache(SERVER, "alice", "", token_type, "tok", None).await;

            // store: no panic for invalid URL
            store_token_in_cache(
                "not-a-url",
                "alice",
                "",
                token_type,
                "tok",
                Some(Arc::new(StubTokenCache::new()) as Arc<dyn TokenCache>),
            )
            .await;

            // remove evicts token
            let cache = Arc::new(StubTokenCache::with_token(
                SERVER,
                "alice",
                "",
                token_type,
                "to_remove",
            ));
            remove_token_from_cache(
                SERVER,
                "alice",
                "",
                token_type,
                Some(cache.clone() as Arc<dyn TokenCache>),
            )
            .await;
            assert!(
                cache
                    .get_token(&key_for(SERVER, "alice", "", token_type))
                    .unwrap()
                    .is_none()
            );

            // remove: no panic when no cache
            remove_token_from_cache(SERVER, "alice", "", token_type, None).await;

            // remove: no panic for invalid URL
            remove_token_from_cache(
                "not-a-url",
                "alice",
                "",
                token_type,
                Some(Arc::new(StubTokenCache::new()) as Arc<dyn TokenCache>),
            )
            .await;
        }

        #[tokio::test]
        async fn mfa_token_cache_operations() {
            assert_get_store_remove_for(TokenType::MfaToken).await;
        }

        #[tokio::test]
        async fn id_token_cache_operations() {
            assert_get_store_remove_for(TokenType::IdToken).await;
        }
    }

    mod into_query_result_tests {
        use super::*;
        use serde_json::json;

        fn response_from_json(value: serde_json::Value) -> query_response::Response {
            serde_json::from_value(value).expect("valid response JSON")
        }

        #[test]
        fn success_returns_response_unchanged() {
            let resp = response_from_json(json!({
                "success": true,
                "data": {
                    "rowset": null,
                    "rowsetBase64": null
                }
            }));

            match into_query_result(resp, &QueryIds::default()) {
                Ok(r) => assert!(r.success),
                Err(e) => panic!("expected Ok, got {:?}", e),
            }
        }

        #[test]
        fn failure_returns_query_failed_with_all_fields() {
            let resp = response_from_json(json!({
                "success": false,
                "message": "SQL compilation error",
                "code": "1003",
                "data": {
                    "rowset": null,
                    "rowsetBase64": null,
                    "sqlState": "42000"
                }
            }));

            let request_id = Uuid::new_v4();
            match into_query_result(
                resp,
                &QueryIds {
                    request_id: Some(request_id),
                    query_id: Some("01abc-def-12345".to_owned()),
                },
            ) {
                Err(RestError::QueryFailed {
                    message,
                    code,
                    sql_state,
                    ids,
                    ..
                }) => {
                    assert_eq!(message, "SQL compilation error");
                    assert_eq!(code, Some(1003));
                    assert_eq!(sql_state, Some("42000".to_owned()));
                    assert_eq!(ids.query_id, Some("01abc-def-12345".to_owned()));
                    assert_eq!(ids.request_id, Some(request_id));
                }
                Err(other) => panic!("expected QueryFailed, got {:?}", other),
                Ok(_) => panic!("expected Err, got Ok"),
            }
        }

        #[test]
        fn failure_with_missing_optional_fields() {
            let resp = response_from_json(json!({
                "success": false,
                "data": {
                    "rowset": null,
                    "rowsetBase64": null
                }
            }));

            match into_query_result(resp, &QueryIds::default()) {
                Err(RestError::QueryFailed {
                    message,
                    code,
                    sql_state,
                    ids,
                    ..
                }) => {
                    assert_eq!(message, "Unknown error");
                    assert_eq!(code, None);
                    assert_eq!(sql_state, None);
                    assert_eq!(ids.query_id, None);
                    assert_eq!(ids.request_id, None);
                }
                Err(other) => panic!("expected QueryFailed, got {:?}", other),
                Ok(_) => panic!("expected Err, got Ok"),
            }
        }
    }

    #[test]
    fn deserialize_query_status_success_response() {
        let json = r#"{
            "success": true,
            "data": {
                "queries": [{
                    "status": "SUCCESS",
                    "errorCode": 0,
                    "errorMessage": "No error reported"
                }]
            }
        }"#;
        let response: QueryStatusResponse = serde_json::from_str(json).unwrap();
        assert!(response.success);
        let data = response.data.unwrap();
        assert_eq!(data.queries.len(), 1);
        assert_eq!(data.queries[0].status, "SUCCESS");
        assert_eq!(data.queries[0].error_code.as_deref(), Some("0"));
        assert_eq!(
            data.queries[0].error_message.as_deref(),
            Some("No error reported")
        );
    }

    #[test]
    fn deserialize_query_status_running_response() {
        let json = r#"{
            "success": true,
            "data": {
                "queries": [{
                    "status": "RUNNING",
                    "errorCode": 0,
                    "errorMessage": ""
                }]
            }
        }"#;
        let response: QueryStatusResponse = serde_json::from_str(json).unwrap();
        assert!(response.success);
        assert_eq!(response.data.unwrap().queries[0].status, "RUNNING");
    }

    #[test]
    fn deserialize_query_status_error_response_with_int_code() {
        let json = r#"{
            "success": true,
            "data": {
                "queries": [{
                    "status": "FAILED_WITH_ERROR",
                    "errorCode": 2003,
                    "errorMessage": "SQL compilation error:\nObject 'NONEXISTENTTABLE' does not exist or not authorized."
                }]
            }
        }"#;
        let response: QueryStatusResponse = serde_json::from_str(json).unwrap();
        assert!(response.success);
        let data = response.data.unwrap();
        assert_eq!(data.queries[0].status, "FAILED_WITH_ERROR");
        assert_eq!(data.queries[0].error_code.as_deref(), Some("2003"));
        assert!(
            data.queries[0]
                .error_message
                .as_ref()
                .unwrap()
                .contains("NONEXISTENTTABLE")
        );
    }

    #[test]
    fn deserialize_query_status_error_response_with_string_code() {
        let json = r#"{
            "success": true,
            "data": {
                "queries": [{
                    "status": "FAILED_WITH_ERROR",
                    "errorCode": "002003",
                    "errorMessage": "SQL compilation error"
                }]
            }
        }"#;
        let response: QueryStatusResponse = serde_json::from_str(json).unwrap();
        assert!(response.success);
        let data = response.data.unwrap();
        assert_eq!(data.queries[0].status, "FAILED_WITH_ERROR");
        assert_eq!(data.queries[0].error_code.as_deref(), Some("002003"));
    }

    #[test]
    fn deserialize_query_status_missing_optional_fields() {
        let json = r#"{
            "success": true,
            "data": {
                "queries": [{
                    "status": "QUEUED"
                }]
            }
        }"#;
        let response: QueryStatusResponse = serde_json::from_str(json).unwrap();
        assert!(response.success);
        let data = response.data.unwrap();
        assert_eq!(data.queries[0].status, "QUEUED");
        assert_eq!(data.queries[0].error_code, None);
        assert_eq!(data.queries[0].error_message, None);
    }

    #[test]
    fn deserialize_query_status_server_error_response() {
        let json = r#"{
            "success": false,
            "message": "Query not found",
            "code": "000707",
            "data": {
                "queries": []
            }
        }"#;
        let response: QueryStatusResponse = serde_json::from_str(json).unwrap();
        assert!(!response.success);
        assert_eq!(response.message.as_deref(), Some("Query not found"));
        assert_eq!(response.code.as_deref(), Some("000707"));
    }

    #[test]
    fn deserialize_query_status_error_without_data() {
        let json = r#"{
            "success": false,
            "message": "Unauthorized",
            "code": "000401"
        }"#;
        let response: QueryStatusResponse = serde_json::from_str(json).unwrap();
        assert!(!response.success);
        assert!(response.data.is_none());
        assert_eq!(response.message.as_deref(), Some("Unauthorized"));
    }

    #[test]
    fn empty_queries_array_maps_to_no_data() {
        let body: QueryStatusResponse = serde_json::from_str(
            r#"{
            "success": true,
            "data": { "queries": [] }
        }"#,
        )
        .unwrap();
        let ids = QueryIds {
            request_id: None,
            query_id: Some("00000000-0000-0000-0000-000000000000".to_owned()),
        };
        let result = query_status_from_monitoring_body(body, &ids).expect("unknown id is NO_DATA");
        assert_eq!(result.status_name, "NO_DATA");
        assert_eq!(result.query_id, "00000000-0000-0000-0000-000000000000");
        assert_eq!(result.error_code, None);
    }

    #[test]
    fn unsuccessful_monitoring_body_is_query_failed_even_with_empty_queries() {
        let body: QueryStatusResponse = serde_json::from_str(
            r#"{
            "success": false,
            "message": "Query not found",
            "code": "000707",
            "data": { "queries": [] }
        }"#,
        )
        .unwrap();
        match query_status_from_monitoring_body(body, &QueryIds::default()) {
            Err(RestError::QueryFailed { message, code, .. }) => {
                assert_eq!(message, "Query not found");
                assert_eq!(code, Some(707));
            }
            other => panic!("expected QueryFailed, got {other:?}"),
        }
    }

    #[test]
    fn password_auth_payload_does_not_include_authenticator() {
        let login_params = test_login_params();
        let rt = tokio::runtime::Runtime::new().unwrap();
        let client = reqwest::Client::new();
        let data = rt
            .block_on(auth_request_data(
                &LoginClients::new(&client),
                &login_params,
                None,
                None,
                None,
                &RetryPolicy::default(),
            ))
            .unwrap();

        assert_eq!(data.login_name.as_deref(), Some("testuser"));
        assert_eq!(data.password.as_ref().unwrap().reveal(), "testpass");
        assert!(
            data.authenticator.is_none(),
            "Password auth should NOT include the AUTHENTICATOR field (matching old JDBC, Python, and ODBC driver behavior; the old Node.js driver sends SNOWFLAKE)"
        );
    }

    #[test]
    fn mfa_auth_request_sends_credential_session_parameters_when_storing() {
        let login_params = LoginParameters {
            login_method: LoginMethod::UserPasswordMfa {
                username: "testuser".to_string(),
                password: "testpass".into(),
                passcode_in_password: false,
                passcode: None,
                client_store_temporary_credential: true,
            },
            ..test_login_params()
        };
        let rt = tokio::runtime::Runtime::new().unwrap();
        let client = reqwest::Client::new();
        let data = rt
            .block_on(auth_request_data(
                &LoginClients::new(&client),
                &login_params,
                None,
                None,
                None,
                &RetryPolicy::default(),
            ))
            .unwrap();

        let session_params = data
            .session_parameters
            .expect("SESSION_PARAMETERS should be set when storing MFA credentials");
        assert_eq!(
            session_params.get("CLIENT_REQUEST_MFA_TOKEN"),
            Some(&serde_json::Value::Bool(true))
        );
        assert_eq!(
            session_params.get("CLIENT_STORE_TEMPORARY_CREDENTIAL"),
            Some(&serde_json::Value::Bool(true))
        );
    }

    fn login_session_parameters_for(
        session_parameters: &HashMap<String, String>,
    ) -> HashMap<String, serde_json::Value> {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let client = reqwest::Client::new();
        rt.block_on(auth_request_data(
            &LoginClients::new(&client),
            &test_login_params(),
            Some(session_parameters),
            None,
            None,
            &RetryPolicy::default(),
        ))
        .unwrap()
        .session_parameters
        .expect("SESSION_PARAMETERS should be set when session parameters are passed")
    }

    #[test]
    fn auth_request_sends_validate_default_parameters_as_json_bool() {
        for (value, expected) in [("true", true), ("false", false)] {
            let session_params = login_session_parameters_for(&HashMap::from([
                (
                    "CLIENT_VALIDATE_DEFAULT_PARAMETERS".to_string(),
                    value.to_string(),
                ),
                ("QUERY_TAG".to_string(), "true".to_string()),
            ]));

            assert_eq!(
                session_params.get("CLIENT_VALIDATE_DEFAULT_PARAMETERS"),
                Some(&serde_json::Value::Bool(expected))
            );
            assert_eq!(
                session_params.get("QUERY_TAG"),
                Some(&serde_json::Value::String("true".to_string()))
            );
        }
    }

    #[test]
    fn auth_request_omits_validate_default_parameters_when_unset() {
        let session_params = login_session_parameters_for(&HashMap::from([(
            "QUERY_TAG".to_string(),
            "batch".to_string(),
        )]));

        assert!(!session_params.contains_key("CLIENT_VALIDATE_DEFAULT_PARAMETERS"));
    }

    #[test]
    fn base_auth_request_data_includes_core_environment() {
        let login_params = test_login_params();
        let data = base_auth_request_data(&login_params);
        let isa = &data.client_environment.isa;
        let core_version = &data.client_environment.core_version;
        assert!(!isa.is_empty(), "ISA must be non-empty");
        assert!(!core_version.is_empty(), "CORE_VERSION must be non-empty");
        assert_eq!(
            data.client_environment.is_fips,
            crate::tls::tls_provider_is_fips()
        );
    }

    #[test]
    fn base_auth_request_data_declares_gcs_endpoint_capability() {
        let data = base_auth_request_data(&test_login_params());
        assert!(data.client_capabilities.gcs_endpoint_in_stage_locationinfo);
        let json = serde_json::to_value(&data).unwrap();
        assert_eq!(
            json["CLIENT_CAPABILITIES"]["GCS_ENDPOINT_IN_STAGE_LOCATIONINFO"],
            true
        );
    }

    #[cfg(not(feature = "fips"))]
    #[test]
    fn base_auth_request_data_reports_is_fips_false_without_fips() {
        let data = base_auth_request_data(&test_login_params());
        assert!(!data.client_environment.is_fips);
        let json = serde_json::to_value(&data).unwrap();
        assert_eq!(json["CLIENT_ENVIRONMENT"]["IS_FIPS"], false);
    }

    #[cfg(feature = "fips")]
    #[test]
    fn base_auth_request_data_reports_is_fips_true_with_fips() {
        let data = base_auth_request_data(&test_login_params());
        assert!(data.client_environment.is_fips);
        let json = serde_json::to_value(&data).unwrap();
        assert_eq!(json["CLIENT_ENVIRONMENT"]["IS_FIPS"], true);
    }

    #[test]
    fn base_auth_request_data_sets_cert_revocation_check_mode_disabled_by_default() {
        let login_params = test_login_params();
        let data = base_auth_request_data(&login_params);
        assert_eq!(
            data.client_environment.cert_revocation_check_mode,
            "DISABLED"
        );
    }

    #[test]
    fn base_auth_request_data_sets_cert_revocation_check_mode_enabled() {
        use crate::crl::config::{CertRevocationCheckMode, CrlConfig};
        let login_params = LoginParameters {
            client_info: ClientInfo {
                crl_config: CrlConfig {
                    check_mode: CertRevocationCheckMode::Enabled,
                    ..CrlConfig::default()
                },
                ..test_client_info()
            },
            ..test_login_params()
        };
        let data = base_auth_request_data(&login_params);
        assert_eq!(
            data.client_environment.cert_revocation_check_mode,
            "ENABLED"
        );
    }

    #[test]
    fn base_auth_request_data_sets_cert_revocation_check_mode_advisory() {
        use crate::crl::config::{CertRevocationCheckMode, CrlConfig};
        let login_params = LoginParameters {
            client_info: ClientInfo {
                crl_config: CrlConfig {
                    check_mode: CertRevocationCheckMode::Advisory,
                    ..CrlConfig::default()
                },
                ..test_client_info()
            },
            ..test_login_params()
        };
        let data = base_auth_request_data(&login_params);
        assert_eq!(
            data.client_environment.cert_revocation_check_mode,
            "ADVISORY"
        );
    }

    #[test]
    fn auth_request_uses_application_for_client_environment_application() {
        // CLIENT_APP_ID → driver identity (``client_app_id``).
        // CLIENT_ENVIRONMENT.APPLICATION → user-facing app name
        // (``application``). They must remain independent.
        let login_params = LoginParameters {
            client_info: ClientInfo {
                client_app_id: "PythonConnector".to_string(),
                application: "SNOWCLI.STAGE.COPY".to_string(),
                ..test_client_info()
            },
            ..test_login_params()
        };
        let rt = tokio::runtime::Runtime::new().unwrap();
        let client = reqwest::Client::new();
        let data = rt
            .block_on(auth_request_data(
                &LoginClients::new(&client),
                &login_params,
                None,
                None,
                None,
                &RetryPolicy::default(),
            ))
            .unwrap();

        assert_eq!(data.client_app_id, "PythonConnector");
        assert_eq!(data.client_environment.application, "SNOWCLI.STAGE.COPY");
    }

    #[test]
    fn auth_request_sends_application_path() {
        let login_params = LoginParameters {
            client_info: ClientInfo {
                application_path: "/home/user/app.py".to_string(),
                ..test_client_info()
            },
            ..test_login_params()
        };
        let rt = tokio::runtime::Runtime::new().unwrap();
        let client = reqwest::Client::new();
        let data = rt
            .block_on(auth_request_data(
                &LoginClients::new(&client),
                &login_params,
                None,
                None,
                None,
                &RetryPolicy::default(),
            ))
            .unwrap();

        let json = serde_json::to_value(&data).unwrap();
        assert_eq!(
            json["CLIENT_ENVIRONMENT"]["APPLICATION_PATH"],
            "/home/user/app.py"
        );
    }

    #[test]
    fn auth_request_sends_libc_on_linux_only() {
        let login_params = test_login_params();
        let rt = tokio::runtime::Runtime::new().unwrap();
        let client = reqwest::Client::new();
        let data = rt
            .block_on(auth_request_data(
                &LoginClients::new(&client),
                &login_params,
                None,
                None,
                None,
                &RetryPolicy::default(),
            ))
            .unwrap();
        let json = serde_json::to_value(&data).unwrap();
        let env = &json["CLIENT_ENVIRONMENT"];
        let libc = crate::telemetry::environment::detect_libc();
        assert_eq!(env["LIBC_FAMILY"].as_str(), libc.family.as_deref());
        assert_eq!(env["LIBC_VERSION"].as_str(), libc.version.as_deref());
    }

    #[test]
    fn auth_request_sends_client_app_version_without_stripping_suffix() {
        let login_params = LoginParameters {
            client_info: ClientInfo {
                client_app_id: "PythonConnector".to_string(),
                version: "5.0.0dev".to_string(),
                ..test_client_info()
            },
            ..test_login_params()
        };
        let rt = tokio::runtime::Runtime::new().unwrap();
        let client = reqwest::Client::new();
        let data = rt
            .block_on(auth_request_data(
                &LoginClients::new(&client),
                &login_params,
                None,
                None,
                None,
                &RetryPolicy::default(),
            ))
            .unwrap();

        assert_eq!(data.client_app_version, "5.0.0dev");
    }

    #[test]
    fn pat_auth_payload_includes_authenticator() {
        let login_params = LoginParameters {
            login_method: LoginMethod::Pat {
                username: "testuser".to_string(),
                token: "pat_secret".into(),
            },
            ..test_login_params()
        };
        let rt = tokio::runtime::Runtime::new().unwrap();
        let client = reqwest::Client::new();
        let data = rt
            .block_on(auth_request_data(
                &LoginClients::new(&client),
                &login_params,
                None,
                None,
                None,
                &RetryPolicy::default(),
            ))
            .unwrap();

        assert_eq!(data.login_name.as_deref(), Some("testuser"));
        assert_eq!(data.token.as_ref().unwrap().reveal(), "pat_secret");
        assert_eq!(
            data.authenticator.as_deref(),
            Some("PROGRAMMATIC_ACCESS_TOKEN")
        );
    }

    #[test]
    fn parse_external_session_header_rejects_control_characters() {
        let err = parse_external_session_header(Some("ext\nid")).unwrap_err();
        assert!(
            matches!(err, RestError::InvalidHeaderValue { name, .. } if name == EXTERNAL_SESSION_ID_HEADER)
        );
        assert!(
            parse_external_session_header(Some("ext-session-1"))
                .unwrap()
                .is_some()
        );
        assert!(parse_external_session_header(None).unwrap().is_none());
    }

    #[test]
    fn apply_query_headers_includes_service_name_when_present() {
        let builder = reqwest::Client::new().get("http://snowflake.com/test");
        let service_name_header = header::HeaderValue::from_str("my-cluster");
        let result = apply_query_headers(
            builder,
            &test_client_info(),
            "token",
            None,
            service_name_header.as_ref().ok(),
        );
        let request = result.build().unwrap();
        assert_eq!(
            request.headers().get(SERVICE_NAME_HEADER).unwrap(),
            "my-cluster"
        );
    }

    #[test]
    fn apply_query_headers_omits_service_name_when_absent() {
        let builder = reqwest::Client::new().get("http://snowflake.com/test");
        let result = apply_query_headers(builder, &test_client_info(), "token", None, None);
        let request = result.build().unwrap();
        assert!(request.headers().get(SERVICE_NAME_HEADER).is_none());
    }

    #[test]
    fn pat_with_external_session_skips_login_and_uses_caller_session_names() {
        let login_params = LoginParameters {
            login_method: LoginMethod::PatWithExternalSession {
                username: String::new(),
                token: "pat_secret".into(),
                external_session_id: "ext-session-1".into(),
            },
            database: Some("db1".into()),
            schema: Some("sch1".into()),
            warehouse: Some("wh1".into()),
            role: Some("role1".into()),
            server_url: "http://127.0.0.1:1".into(),
            ..test_login_params()
        };
        let rt = tokio::runtime::Runtime::new().unwrap();
        let client = reqwest::Client::new();
        let result = rt
            .block_on(snowflake_login_with_client(
                &LoginClients::new(&client),
                &login_params,
                None,
                None,
                None,
                &RetryPolicy::default(),
                None,
                None,
            ))
            .unwrap();

        assert_eq!(result.tokens.session_token.reveal(), "pat_secret");
        assert_eq!(result.tokens.master_token.reveal(), "");
        assert!(result.tokens.master_token_for_renewal().is_none());
        assert_eq!(result.tokens.session_id, None);
        assert_eq!(result.database_name.as_deref(), Some("db1"));
        assert_eq!(result.schema_name.as_deref(), Some("sch1"));
        assert_eq!(result.warehouse_name.as_deref(), Some("wh1"));
        assert_eq!(result.role_name.as_deref(), Some("role1"));
        assert!(result.session_parameters.is_none());
        assert!(result.server_version.is_none());
    }

    #[test]
    fn pat_auth_without_user_omits_login_name() {
        let login_params = LoginParameters {
            login_method: LoginMethod::Pat {
                username: "".to_string(),
                token: "pat_secret".into(),
            },
            ..test_login_params()
        };
        let rt = tokio::runtime::Runtime::new().unwrap();
        let client = reqwest::Client::new();
        let data = rt
            .block_on(auth_request_data(
                &LoginClients::new(&client),
                &login_params,
                None,
                None,
                None,
                &RetryPolicy::default(),
            ))
            .unwrap();

        assert_eq!(
            data.login_name, None,
            "LOGIN_NAME must be absent when user is empty"
        );
        assert_eq!(data.token.as_ref().unwrap().reveal(), "pat_secret");
        assert_eq!(
            data.authenticator.as_deref(),
            Some("PROGRAMMATIC_ACCESS_TOKEN")
        );
    }

    #[test]
    fn secondary_roles_is_uppercased_in_auth_body() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let client = reqwest::Client::new();
        for (input, expected) in [
            ("ALL", "ALL"),
            ("all", "ALL"),
            ("All", "ALL"),
            ("NONE", "NONE"),
            ("none", "NONE"),
            ("None", "NONE"),
            ("DEFAULT", "DEFAULT"),
            ("default", "DEFAULT"),
        ] {
            let login_params = LoginParameters {
                secondary_roles: Some(input.to_string()),
                ..test_login_params()
            };
            let data = rt
                .block_on(auth_request_data(
                    &LoginClients::new(&client),
                    &login_params,
                    None,
                    None,
                    None,
                    &RetryPolicy::default(),
                ))
                .unwrap();
            assert_eq!(
                data.secondary_roles.as_deref(),
                Some(expected),
                "input {input:?} should uppercase to {expected:?}"
            );
        }
    }

    #[test]
    fn secondary_roles_omitted_when_not_specified() {
        let login_params = test_login_params();
        let rt = tokio::runtime::Runtime::new().unwrap();
        let client = reqwest::Client::new();
        let data = rt
            .block_on(auth_request_data(
                &LoginClients::new(&client),
                &login_params,
                None,
                None,
                None,
                &RetryPolicy::default(),
            ))
            .unwrap();

        assert_eq!(data.secondary_roles, None);
    }

    #[test]
    fn secondary_roles_omitted_when_empty_string() {
        let login_params = LoginParameters {
            secondary_roles: Some(String::new()),
            ..test_login_params()
        };
        let rt = tokio::runtime::Runtime::new().unwrap();
        let client = reqwest::Client::new();
        let data = rt
            .block_on(auth_request_data(
                &LoginClients::new(&client),
                &login_params,
                None,
                None,
                None,
                &RetryPolicy::default(),
            ))
            .unwrap();

        assert_eq!(data.secondary_roles, None);
    }

    mod send_login_request_retry_tests {
        use super::*;
        use std::sync::Arc;
        use std::sync::atomic::{AtomicU32, Ordering};
        use wiremock::matchers::{method, path_regex};
        use wiremock::{Mock, MockServer, Request, ResponseTemplate};

        #[tokio::test]
        async fn retries_on_503_then_succeeds() {
            let server = MockServer::start().await;
            let attempt = Arc::new(AtomicU32::new(0));

            let attempt_clone = attempt.clone();
            Mock::given(method("POST"))
                .and(path_regex(r"/session/v1/login-request"))
                .respond_with(move |_: &Request| {
                    let n = attempt_clone.fetch_add(1, Ordering::SeqCst);
                    if n < 2 {
                        ResponseTemplate::new(503).set_body_string("Service Unavailable")
                    } else {
                        ResponseTemplate::new(200).set_body_json(serde_json::json!({
                            "success": true,
                            "data": {
                                "token": "mock_token",
                                "masterToken": "mock_master_token",
                                "sessionId": 12345
                            }
                        }))
                    }
                })
                .expect(3)
                .mount(&server)
                .await;

            let client = reqwest::Client::new();
            let params = LoginParameters {
                server_url: server.uri(),
                ..test_login_params()
            };
            let auth_req = AuthRequest {
                data: AuthRequestData {
                    account_name: "testaccount".to_string(),
                    login_name: Some("testuser".to_string()),
                    password: Some("testpass".into()),
                    ..Default::default()
                },
                in_flight_ctx: None,
            };

            let result = send_login_request(
                &client,
                &params,
                &auth_req,
                &RetryPolicy::default(),
                LoginHttpOptions::standard(),
            )
            .await;

            assert!(result.is_ok(), "Expected retry to succeed, got: {result:?}");
            assert_eq!(
                attempt.load(Ordering::SeqCst),
                3,
                "Expected exactly 3 attempts (2 failures + 1 success), got {}",
                attempt.load(Ordering::SeqCst)
            );
        }

        #[tokio::test]
        async fn key_pair_login_retry_sends_a_fresh_jwt() {
            use base64::Engine as _;
            use base64::engine::general_purpose::URL_SAFE_NO_PAD;
            use std::sync::Mutex;

            let rsa = openssl::rsa::Rsa::generate(2048).unwrap();
            let pem = String::from_utf8(rsa.private_key_to_pem().unwrap()).unwrap();
            let pkey = openssl::pkey::PKey::from_rsa(rsa).unwrap();
            let expected_fp = base64::engine::general_purpose::STANDARD
                .encode(openssl::sha::sha256(&pkey.public_key_to_der().unwrap()));

            let server = MockServer::start().await;
            let tokens = Arc::new(Mutex::new(Vec::<String>::new()));
            let tokens_for_mock = tokens.clone();

            Mock::given(method("POST"))
                .and(path_regex(r"/session/v1/login-request"))
                .respond_with(move |req: &Request| {
                    let body: serde_json::Value = serde_json::from_slice(&req.body).unwrap();
                    tokens_for_mock.lock().unwrap().push(
                        body["data"]["TOKEN"]
                            .as_str()
                            .unwrap_or_default()
                            .to_string(),
                    );
                    if tokens_for_mock.lock().unwrap().len() == 1 {
                        ResponseTemplate::new(200).set_delay(Duration::from_secs(3))
                    } else {
                        ResponseTemplate::new(200).set_body_json(serde_json::json!({
                            "success": true,
                            "data": {
                                "token": "mock_token",
                                "masterToken": "mock_master_token",
                                "sessionId": 12345
                            }
                        }))
                    }
                })
                .expect(2)
                .mount(&server)
                .await;

            let params = LoginParameters {
                server_url: server.uri(),
                login_method: LoginMethod::PrivateKey {
                    username: "testuser".to_string(),
                    private_key: pem.into(),
                    passphrase: None,
                    jwt_timeout_secs: 345,
                },
                ..test_login_params()
            };
            let auth_req = AuthRequest {
                data: AuthRequestData {
                    account_name: "testaccount".to_string(),
                    login_name: Some("testuser".to_string()),
                    authenticator: Some(authenticator::SNOWFLAKE_JWT.to_string()),
                    ..Default::default()
                },
                in_flight_ctx: None,
            };

            let result = send_login_request(
                &reqwest::Client::new(),
                &params,
                &auth_req,
                &RetryPolicy {
                    max_elapsed: None,
                    ..RetryPolicy::default()
                },
                LoginHttpOptions {
                    timeout: Some(Duration::from_millis(1100)),
                    allow_post_retry: true,
                },
            )
            .await;

            assert!(result.is_ok(), "Expected retry to succeed, got: {result:?}");
            let captured = tokens.lock().unwrap().clone();
            assert_eq!(captured.len(), 2, "Expected exactly 2 login attempts");
            assert!(
                captured.iter().all(|token| token.starts_with("eyJ")),
                "every attempt must carry a signed JWT, got {captured:?}"
            );

            let claims_of = |token: &str| -> serde_json::Value {
                serde_json::from_slice(
                    &URL_SAFE_NO_PAD
                        .decode(token.split('.').nth(1).unwrap())
                        .unwrap(),
                )
                .unwrap()
            };
            let first = claims_of(&captured[0]);
            let second = claims_of(&captured[1]);
            assert!(
                second["iat"].as_i64().unwrap() > first["iat"].as_i64().unwrap(),
                "retry after a timeout must carry a later iat: {first} vs {second}"
            );
            assert_eq!(
                first["exp"].as_i64().unwrap() - first["iat"].as_i64().unwrap(),
                345
            );
            assert_eq!(
                second["exp"].as_i64().unwrap() - second["iat"].as_i64().unwrap(),
                345
            );
            assert_eq!(
                first["iss"].as_str().unwrap(),
                format!("TESTACCOUNT.TESTUSER.SHA256:{expected_fp}")
            );
            assert_eq!(second["iss"], first["iss"]);
        }

        #[tokio::test]
        async fn key_pair_login_with_invalid_key_fails_before_sending() {
            let server = MockServer::start().await;
            Mock::given(method("POST"))
                .and(path_regex(r"/session/v1/login-request"))
                .respond_with(ResponseTemplate::new(200))
                .expect(0)
                .mount(&server)
                .await;

            let params = LoginParameters {
                server_url: server.uri(),
                login_method: LoginMethod::PrivateKey {
                    username: "testuser".to_string(),
                    private_key: "not a pem".to_string().into(),
                    passphrase: None,
                    jwt_timeout_secs: crate::config::rest_parameters::DEFAULT_JWT_TIMEOUT_SECS,
                },
                ..test_login_params()
            };
            let auth_req = AuthRequest {
                data: AuthRequestData {
                    account_name: "testaccount".to_string(),
                    login_name: Some("testuser".to_string()),
                    authenticator: Some(authenticator::SNOWFLAKE_JWT.to_string()),
                    ..Default::default()
                },
                in_flight_ctx: None,
            };

            let err = send_login_request(
                &reqwest::Client::new(),
                &params,
                &auth_req,
                &RetryPolicy::default(),
                LoginHttpOptions::standard(),
            )
            .await
            .expect_err("an unparseable private key must fail the login");
            assert!(
                matches!(
                    err,
                    RestError::Authentication {
                        source: AuthError::InvalidPrivateKeyFormat { .. },
                        ..
                    }
                ),
                "expected InvalidPrivateKeyFormat, got {err:?}"
            );
            assert_eq!(
                err.to_string(),
                "Authentication failed: Could not load the private key: \
                 Private key was rejected as DER (tried PKCS#8, PKCS#1 and SEC1)"
            );
        }

        #[tokio::test]
        async fn completes_duo_push_continuation() {
            let server = MockServer::start().await;
            let attempt = Arc::new(AtomicU32::new(0));
            let attempt_clone = attempt.clone();
            Mock::given(method("POST"))
                .and(path_regex(r"/session/v1/login-request"))
                .respond_with(move |_: &Request| {
                    if attempt_clone.fetch_add(1, Ordering::SeqCst) == 0 {
                        ResponseTemplate::new(200).set_body_json(serde_json::json!({
                            "success": true,
                            "data": {
                                "nextAction": "EXT_AUTHN_SUCCESS",
                                "inFlightCtx": "approved-context"
                            }
                        }))
                    } else {
                        ResponseTemplate::new(200).set_body_json(serde_json::json!({
                            "success": true,
                            "data": {
                                "token": "session-token",
                                "masterToken": "master-token",
                                "sessionId": 42
                            }
                        }))
                    }
                })
                .expect(2)
                .mount(&server)
                .await;

            let client = reqwest::Client::new();
            let params = LoginParameters {
                server_url: server.uri(),
                ..test_login_params()
            };
            let request = AuthRequest {
                data: AuthRequestData::default(),
                in_flight_ctx: None,
            };
            let initial_response = serde_json::from_value(serde_json::json!({
                "success": true,
                "data": {
                    "nextAction": "EXT_AUTHN_DUO_ALL",
                    "inFlightCtx": "challenge-context"
                }
            }))
            .unwrap();

            let response = complete_duo_challenge(
                &client,
                &params,
                &request,
                initial_response,
                &RetryPolicy::default(),
                None,
            )
            .await
            .unwrap();

            assert_eq!(
                response
                    .data
                    .token
                    .as_ref()
                    .map(|token| token.reveal().as_str()),
                Some("session-token")
            );
        }

        #[tokio::test]
        async fn accepts_tokens_from_duo_push_response() {
            let server = MockServer::start().await;
            Mock::given(method("POST"))
                .and(path_regex(r"/session/v1/login-request"))
                .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                    "success": true,
                    "data": {
                        "token": "session-token",
                        "masterToken": "master-token",
                        "sessionId": 42
                    }
                })))
                .expect(1)
                .mount(&server)
                .await;

            let params = LoginParameters {
                server_url: server.uri(),
                ..test_login_params()
            };
            let initial_response = serde_json::from_value(serde_json::json!({
                "success": true,
                "data": {
                    "nextAction": "EXT_AUTHN_DUO_PUSH_N_PASSCODE",
                    "inFlightCtx": "challenge-context"
                }
            }))
            .unwrap();
            let response = complete_duo_challenge(
                &reqwest::Client::new(),
                &params,
                &AuthRequest {
                    data: AuthRequestData::default(),
                    in_flight_ctx: None,
                },
                initial_response,
                &RetryPolicy::default(),
                None,
            )
            .await
            .unwrap();

            assert_eq!(
                response
                    .data
                    .token
                    .as_ref()
                    .map(|token| token.reveal().as_str()),
                Some("session-token")
            );
        }

        #[tokio::test]
        async fn duo_challenge_without_in_flight_ctx_is_missing_response_field() {
            let initial_response = serde_json::from_value(serde_json::json!({
                "success": true,
                "data": {
                    "nextAction": "EXT_AUTHN_DUO_ALL"
                }
            }))
            .unwrap();

            let result = complete_duo_challenge(
                &reqwest::Client::new(),
                &test_login_params(),
                &AuthRequest {
                    data: AuthRequestData::default(),
                    in_flight_ctx: None,
                },
                initial_response,
                &RetryPolicy::default(),
                None,
            )
            .await;

            assert!(
                matches!(
                    result,
                    Err(RestError::MissingResponseField {
                        field: "MFA in-flight context",
                        ..
                    })
                ),
                "expected missing MFA in-flight context, got {result:?}"
            );
        }

        #[tokio::test]
        async fn duo_success_without_in_flight_ctx_is_missing_response_field() {
            let server = MockServer::start().await;
            Mock::given(method("POST"))
                .and(path_regex(r"/session/v1/login-request"))
                .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                    "success": true,
                    "data": {
                        "nextAction": "EXT_AUTHN_SUCCESS"
                    }
                })))
                .expect(1)
                .mount(&server)
                .await;

            let params = LoginParameters {
                server_url: server.uri(),
                ..test_login_params()
            };
            let initial_response = serde_json::from_value(serde_json::json!({
                "success": true,
                "data": {
                    "nextAction": "EXT_AUTHN_DUO_PUSH_N_PASSCODE",
                    "inFlightCtx": "challenge-context"
                }
            }))
            .unwrap();

            let result = complete_duo_challenge(
                &reqwest::Client::new(),
                &params,
                &AuthRequest {
                    data: AuthRequestData::default(),
                    in_flight_ctx: None,
                },
                initial_response,
                &RetryPolicy::default(),
                None,
            )
            .await;

            assert!(
                matches!(
                    result,
                    Err(RestError::MissingResponseField {
                        field: "MFA success in-flight context",
                        ..
                    })
                ),
                "expected missing MFA success in-flight context, got {result:?}"
            );
        }

        #[tokio::test]
        async fn login_completes_duo_challenge_through_snowflake_login() {
            let server = MockServer::start().await;
            let attempt = Arc::new(AtomicU32::new(0));
            let attempt_clone = attempt.clone();
            Mock::given(method("POST"))
                .and(path_regex(r"/session/v1/login-request"))
                .respond_with(move |req: &Request| {
                    let n = attempt_clone.fetch_add(1, Ordering::SeqCst);
                    let body: serde_json::Value =
                        serde_json::from_slice(&req.body).expect("login body is JSON");
                    match n {
                        0 => ResponseTemplate::new(200).set_body_json(serde_json::json!({
                            "success": true,
                            "data": {
                                "nextAction": "EXT_AUTHN_DUO_ALL",
                                "inFlightCtx": "challenge-context"
                            }
                        })),
                        1 => {
                            assert_eq!(body["inFlightCtx"], "challenge-context");
                            assert_eq!(body["data"]["EXT_AUTHN_DUO_METHOD"], "push");
                            ResponseTemplate::new(200).set_body_json(serde_json::json!({
                                "success": true,
                                "data": {
                                    "nextAction": "EXT_AUTHN_SUCCESS",
                                    "inFlightCtx": "approved-context"
                                }
                            }))
                        }
                        _ => {
                            assert_eq!(body["inFlightCtx"], "approved-context");
                            assert!(body["data"]["PASSWORD"].is_null());
                            assert!(body["data"]["PASSCODE"].is_null());
                            assert!(body["data"]["EXT_AUTHN_DUO_METHOD"].is_null());
                            ResponseTemplate::new(200).set_body_json(serde_json::json!({
                                "success": true,
                                "data": {
                                    "token": "session-token",
                                    "masterToken": "master-token",
                                    "sessionId": 42
                                }
                            }))
                        }
                    }
                })
                .expect(3)
                .mount(&server)
                .await;

            let params = LoginParameters {
                server_url: server.uri(),
                login_method: LoginMethod::UserPasswordMfa {
                    username: "testuser".to_string(),
                    password: "testpass".into(),
                    passcode_in_password: false,
                    passcode: None,
                    client_store_temporary_credential: false,
                },
                ..test_login_params()
            };
            let result = snowflake_login_with_client(
                &LoginClients::new(&reqwest::Client::new()),
                &params,
                None,
                None,
                None,
                &RetryPolicy::default(),
                None,
                None,
            )
            .await
            .expect("MFA login should complete the Duo continuation");

            assert_eq!(
                result.tokens.session_token.reveal().as_str(),
                "session-token"
            );
            assert_eq!(result.tokens.session_id, Some(42));
            assert_eq!(attempt.load(Ordering::SeqCst), 3);
        }

        fn duo_challenge_response() -> AuthResponse {
            serde_json::from_value(serde_json::json!({
                "success": true,
                "data": {
                    "nextAction": "EXT_AUTHN_DUO_ALL",
                    "inFlightCtx": "challenge-context"
                }
            }))
            .unwrap()
        }

        #[test]
        fn remaining_login_timeout_is_unbounded_without_deadline() {
            assert_eq!(remaining_login_timeout(None).unwrap(), None);
        }

        #[tokio::test]
        async fn duo_push_wait_can_exceed_standard_login_http_timeout() {
            let server = MockServer::start().await;
            Mock::given(method("POST"))
                .and(path_regex(r"/session/v1/login-request"))
                .respond_with(
                    ResponseTemplate::new(200)
                        .set_delay(LOGIN_REQUEST_TIMEOUT + Duration::from_millis(100))
                        .set_body_json(serde_json::json!({
                            "success": true,
                            "data": {
                                "token": "session-token",
                                "masterToken": "master-token",
                                "sessionId": 42
                            }
                        })),
                )
                .expect(1)
                .mount(&server)
                .await;

            let params = LoginParameters {
                server_url: server.uri(),
                ..test_login_params()
            };
            let response = complete_duo_challenge(
                &reqwest::Client::new(),
                &params,
                &AuthRequest {
                    data: AuthRequestData::default(),
                    in_flight_ctx: None,
                },
                duo_challenge_response(),
                &RetryPolicy::default(),
                Some(Instant::now() + LOGIN_REQUEST_TIMEOUT + Duration::from_secs(10)),
            )
            .await
            .unwrap();

            assert_eq!(
                response
                    .data
                    .token
                    .as_ref()
                    .map(|token| token.reveal().as_str()),
                Some("session-token")
            );
        }

        #[tokio::test]
        async fn duo_push_wait_has_no_http_timeout_when_login_deadline_is_absent() {
            let server = MockServer::start().await;
            Mock::given(method("POST"))
                .and(path_regex(r"/session/v1/login-request"))
                .respond_with(
                    ResponseTemplate::new(200)
                        .set_delay(LOGIN_REQUEST_TIMEOUT + Duration::from_millis(100))
                        .set_body_json(serde_json::json!({
                            "success": true,
                            "data": {
                                "token": "session-token",
                                "masterToken": "master-token",
                                "sessionId": 42
                            }
                        })),
                )
                .expect(1)
                .mount(&server)
                .await;

            let params = LoginParameters {
                server_url: server.uri(),
                ..test_login_params()
            };
            let response = complete_duo_challenge(
                &reqwest::Client::new(),
                &params,
                &AuthRequest {
                    data: AuthRequestData::default(),
                    in_flight_ctx: None,
                },
                duo_challenge_response(),
                &RetryPolicy::default(),
                None,
            )
            .await
            .unwrap();

            assert_eq!(
                response
                    .data
                    .token
                    .as_ref()
                    .map(|token| token.reveal().as_str()),
                Some("session-token")
            );
        }

        #[tokio::test]
        async fn duo_push_timeout_does_not_retry_the_post() {
            let server = MockServer::start().await;
            let attempt = Arc::new(AtomicU32::new(0));
            let attempt_clone = attempt.clone();
            Mock::given(method("POST"))
                .and(path_regex(r"/session/v1/login-request"))
                .respond_with(move |_: &Request| {
                    attempt_clone.fetch_add(1, Ordering::SeqCst);
                    ResponseTemplate::new(200)
                        .set_delay(Duration::from_secs(2))
                        .set_body_json(serde_json::json!({
                            "success": true,
                            "data": {
                                "token": "session-token",
                                "masterToken": "master-token",
                                "sessionId": 42
                            }
                        }))
                })
                .expect(1)
                .mount(&server)
                .await;

            let params = LoginParameters {
                server_url: server.uri(),
                ..test_login_params()
            };
            let result = complete_duo_challenge(
                &reqwest::Client::new(),
                &params,
                &AuthRequest {
                    data: AuthRequestData::default(),
                    in_flight_ctx: None,
                },
                duo_challenge_response(),
                &RetryPolicy::default(),
                Some(Instant::now() + Duration::from_millis(300)),
            )
            .await;

            assert!(result.is_err(), "expected Duo wait timeout, got {result:?}");
            assert_eq!(attempt.load(Ordering::SeqCst), 1);
        }

        #[tokio::test]
        async fn duo_push_success_false_is_login_error() {
            let server = MockServer::start().await;
            Mock::given(method("POST"))
                .and(path_regex(r"/session/v1/login-request"))
                .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                    "success": false,
                    "code": "390144",
                    "message": "Duo authentication failed",
                    "data": {}
                })))
                .expect(1)
                .mount(&server)
                .await;

            let params = LoginParameters {
                server_url: server.uri(),
                ..test_login_params()
            };
            let result = complete_duo_challenge(
                &reqwest::Client::new(),
                &params,
                &AuthRequest {
                    data: AuthRequestData::default(),
                    in_flight_ctx: None,
                },
                duo_challenge_response(),
                &RetryPolicy::default(),
                None,
            )
            .await;

            assert!(
                matches!(
                    result,
                    Err(RestError::LoginError {
                        code: 390144,
                        ref message,
                        ..
                    }) if message == "Duo authentication failed"
                ),
                "expected MFA login error with server code and message, got {result:?}"
            );
        }

        #[tokio::test]
        async fn unexpected_duo_next_action_without_tokens_is_login_error() {
            let server = MockServer::start().await;
            Mock::given(method("POST"))
                .and(path_regex(r"/session/v1/login-request"))
                .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                    "success": true,
                    "code": "390999",
                    "message": "unexpected MFA state",
                    "data": {
                        "nextAction": "EXT_AUTHN_LOCKED"
                    }
                })))
                .expect(1)
                .mount(&server)
                .await;

            let params = LoginParameters {
                server_url: server.uri(),
                ..test_login_params()
            };
            let result = complete_duo_challenge(
                &reqwest::Client::new(),
                &params,
                &AuthRequest {
                    data: AuthRequestData::default(),
                    in_flight_ctx: None,
                },
                duo_challenge_response(),
                &RetryPolicy::default(),
                None,
            )
            .await;

            assert!(
                matches!(
                    result,
                    Err(RestError::LoginError {
                        code: 390999,
                        ref message,
                        ..
                    }) if message == "unexpected MFA state"
                ),
                "expected MFA login error for unexpected nextAction, got {result:?}"
            );
        }

        #[tokio::test]
        async fn passcode_login_does_not_enter_duo_continuation() {
            let server = MockServer::start().await;
            Mock::given(method("POST"))
                .and(path_regex(r"/session/v1/login-request"))
                .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                    "success": true,
                    "data": {
                        "token": "session-token",
                        "masterToken": "master-token",
                        "sessionId": 42
                    }
                })))
                .expect(1)
                .mount(&server)
                .await;

            let params = LoginParameters {
                server_url: server.uri(),
                login_method: LoginMethod::UserPasswordMfa {
                    username: "testuser".to_string(),
                    password: "testpass".into(),
                    passcode_in_password: false,
                    passcode: Some("123456".into()),
                    client_store_temporary_credential: false,
                },
                ..test_login_params()
            };
            let result = snowflake_login_with_client(
                &LoginClients::new(&reqwest::Client::new()),
                &params,
                None,
                None,
                None,
                &RetryPolicy::default(),
                None,
                None,
            )
            .await
            .expect("passcode MFA login should complete without a Duo continuation");

            assert_eq!(
                result.tokens.session_token.reveal().as_str(),
                "session-token"
            );
        }

        struct StickyRejectedCache {
            token: Mutex<String>,
            gets: AtomicUsize,
            removes: AtomicUsize,
            saved: Mutex<Vec<String>>,
        }

        impl TokenCache for StickyRejectedCache {
            fn add_token(&self, _key: &CacheKey, token_value: &str) -> Result<(), TokenCacheError> {
                self.saved
                    .lock()
                    .expect("saved")
                    .push(token_value.to_string());
                Ok(())
            }

            fn remove_token(&self, _key: &CacheKey) -> Result<(), TokenCacheError> {
                self.removes.fetch_add(1, Ordering::SeqCst);
                Err(TokenCacheError::TokenRemoval {
                    source: std::io::Error::other("remove failed").into(),
                    location: snafu::location!(),
                })
            }

            fn get_token(&self, _key: &CacheKey) -> Result<Option<String>, TokenCacheError> {
                self.gets.fetch_add(1, Ordering::SeqCst);
                Ok(Some(self.token.lock().expect("token").clone()))
            }
        }

        #[tokio::test]
        async fn rejected_cached_mfa_token_retry_skips_reread_when_remove_fails() {
            let server = MockServer::start().await;
            let bodies = Arc::new(Mutex::new(Vec::<serde_json::Value>::new()));
            let bodies_for_mock = Arc::clone(&bodies);
            Mock::given(method("POST"))
                .and(path_regex(r"/session/v1/login-request"))
                .respond_with(move |req: &Request| {
                    let body: serde_json::Value =
                        serde_json::from_slice(&req.body).expect("login body is JSON");
                    let n = {
                        let mut recorded = bodies_for_mock.lock().expect("bodies");
                        recorded.push(body);
                        recorded.len()
                    };
                    if n == 1 {
                        ResponseTemplate::new(200).set_body_json(serde_json::json!({
                            "success": false,
                            "code": "390120",
                            "message": "Authentication denied by external provider"
                        }))
                    } else {
                        ResponseTemplate::new(200).set_body_json(serde_json::json!({
                            "success": true,
                            "data": {
                                "token": "session-token",
                                "masterToken": "master-token",
                                "sessionId": 42,
                                "mfaToken": "fresh-mfa-token"
                            }
                        }))
                    }
                })
                .expect(2)
                .mount(&server)
                .await;

            let cache = Arc::new(StickyRejectedCache {
                token: Mutex::new("rejected-mfa-token".to_string()),
                gets: AtomicUsize::new(0),
                removes: AtomicUsize::new(0),
                saved: Mutex::new(Vec::new()),
            });
            let params = LoginParameters {
                server_url: server.uri(),
                login_method: LoginMethod::UserPasswordMfa {
                    username: "alice".to_string(),
                    password: "testpass".into(),
                    passcode_in_password: false,
                    passcode: None,
                    client_store_temporary_credential: true,
                },
                ..test_login_params()
            };
            let result = snowflake_login_with_client(
                &LoginClients::new(&reqwest::Client::new()),
                &params,
                None,
                Some(Arc::clone(&cache) as Arc<dyn TokenCache>),
                None,
                &RetryPolicy::default(),
                None,
                None,
            )
            .await
            .expect("retry login");

            assert_eq!(
                result.tokens.session_token.reveal().as_str(),
                "session-token"
            );
            let recorded = bodies.lock().expect("bodies").clone();
            assert_eq!(recorded.len(), 2);
            assert_eq!(recorded[0]["data"]["TOKEN"], "rejected-mfa-token");
            assert!(recorded[0]["data"]["EXT_AUTHN_DUO_METHOD"].is_null());
            assert!(
                recorded[0]["data"]["SESSION_PARAMETERS"]["CLIENT_REQUEST_MFA_TOKEN"].is_null()
            );
            assert!(recorded[1]["data"]["TOKEN"].is_null());
            assert_eq!(recorded[1]["data"]["EXT_AUTHN_DUO_METHOD"], "push");
            assert_eq!(
                recorded[1]["data"]["SESSION_PARAMETERS"]["CLIENT_REQUEST_MFA_TOKEN"],
                true
            );
            assert_eq!(
                recorded[1]["data"]["SESSION_PARAMETERS"]["CLIENT_STORE_TEMPORARY_CREDENTIAL"],
                true
            );
            assert_eq!(cache.gets.load(Ordering::SeqCst), 1);
            assert_eq!(cache.removes.load(Ordering::SeqCst), 1);
            assert_eq!(
                cache
                    .get_token(&CacheKey {
                        token_type: TokenType::MfaToken,
                        idp: String::new(),
                        snowflake: normalize_url(&server.uri()),
                        username: normalize_identifier("alice"),
                        role: String::new(),
                    })
                    .expect("get")
                    .as_deref(),
                Some("rejected-mfa-token")
            );
            assert_eq!(
                cache.saved.lock().expect("saved").as_slice(),
                ["fresh-mfa-token"]
            );
        }

        #[tokio::test]
        async fn rejected_cached_id_token_retry_skips_reread_when_remove_fails() {
            use std::io::{Read, Write};

            let server = MockServer::start().await;
            Mock::given(method("POST"))
                .and(path_regex(r"/session/authenticator-request"))
                .respond_with(|req: &Request| {
                    let body: serde_json::Value =
                        serde_json::from_slice(&req.body).expect("authenticator body is JSON");
                    let port = body["data"]["BROWSER_MODE_REDIRECT_PORT"]
                        .as_str()
                        .expect("BROWSER_MODE_REDIRECT_PORT")
                        .to_string();
                    ResponseTemplate::new(200).set_body_json(serde_json::json!({
                        "success": true,
                        "data": {
                            "ssoUrl": format!(
                                "https://idp.snowflake.com/sso?browser_mode_redirect_port={port}"
                            ),
                            "proofKey": "proof"
                        }
                    }))
                })
                .expect(1)
                .mount(&server)
                .await;
            let bodies = Arc::new(Mutex::new(Vec::<serde_json::Value>::new()));
            let bodies_for_mock = Arc::clone(&bodies);
            Mock::given(method("POST"))
                .and(path_regex(r"/session/v1/login-request"))
                .respond_with(move |req: &Request| {
                    let body: serde_json::Value =
                        serde_json::from_slice(&req.body).expect("login body is JSON");
                    let n = {
                        let mut recorded = bodies_for_mock.lock().expect("bodies");
                        recorded.push(body);
                        recorded.len()
                    };
                    if n == 1 {
                        ResponseTemplate::new(200).set_body_json(serde_json::json!({
                            "success": false,
                            "code": "390195",
                            "message": "The provided ID Token is invalid"
                        }))
                    } else {
                        ResponseTemplate::new(200).set_body_json(serde_json::json!({
                            "success": true,
                            "data": {
                                "token": "session-token",
                                "masterToken": "master-token",
                                "sessionId": 42,
                                "idToken": "fresh-id-token"
                            }
                        }))
                    }
                })
                .expect(2)
                .mount(&server)
                .await;

            let opener: crate::config::rest_parameters::BrowserOpenFn = Arc::new(|url: &str| {
                let port: u16 = url::Url::parse(url)
                    .expect("sso url")
                    .query_pairs()
                    .find(|(k, _)| k == "browser_mode_redirect_port")
                    .expect("port query")
                    .1
                    .parse()
                    .expect("port");
                let mut stream =
                    std::net::TcpStream::connect(("127.0.0.1", port)).expect("loopback connect");
                stream
                    .write_all(b"GET /?token=sso-token HTTP/1.1\r\nHost: localhost\r\n\r\n")
                    .expect("write token");
                let mut buf = Vec::new();
                let _ = stream.read_to_end(&mut buf);
                Ok(())
            });
            let cache = Arc::new(StickyRejectedCache {
                token: Mutex::new("rejected-id-token".to_string()),
                gets: AtomicUsize::new(0),
                removes: AtomicUsize::new(0),
                saved: Mutex::new(Vec::new()),
            });
            let params = LoginParameters {
                server_url: server.uri(),
                login_method: LoginMethod::ExternalBrowser {
                    username: "alice".to_string(),
                    authentication_timeout_secs: 30,
                    client_store_temporary_credential: true,
                    browser_redirect_port: 0,
                },
                disable_parallel_user_prompt: true,
                browser_hooks: crate::config::rest_parameters::BrowserHooks {
                    opener: Some(opener),
                    ..Default::default()
                },
                ..test_login_params()
            };
            let result = snowflake_login_with_client(
                &LoginClients::new(&reqwest::Client::new()),
                &params,
                None,
                Some(Arc::clone(&cache) as Arc<dyn TokenCache>),
                None,
                &RetryPolicy::default(),
                None,
                None,
            )
            .await
            .expect("retry login");

            assert_eq!(
                result.tokens.session_token.reveal().as_str(),
                "session-token"
            );
            let recorded = bodies.lock().expect("bodies").clone();
            assert_eq!(recorded.len(), 2);
            assert_eq!(recorded[0]["data"]["AUTHENTICATOR"], "ID_TOKEN");
            assert_eq!(recorded[0]["data"]["TOKEN"], "rejected-id-token");
            assert_eq!(recorded[1]["data"]["AUTHENTICATOR"], "EXTERNALBROWSER");
            assert_eq!(recorded[1]["data"]["TOKEN"], "sso-token");
            assert_eq!(recorded[1]["data"]["PROOF_KEY"], "proof");
            assert_eq!(
                recorded[1]["data"]["SESSION_PARAMETERS"]["CLIENT_STORE_TEMPORARY_CREDENTIAL"],
                true
            );
            assert_eq!(cache.gets.load(Ordering::SeqCst), 1);
            assert_eq!(cache.removes.load(Ordering::SeqCst), 1);
            assert_eq!(
                cache.saved.lock().expect("saved").as_slice(),
                ["fresh-id-token"]
            );
        }

        #[tokio::test]
        async fn rejected_cached_id_token_retry_skips_cache_write_when_browser_denies_consent() {
            use std::io::{Read, Write};

            let server = MockServer::start().await;
            let origin = server.uri();
            Mock::given(method("POST"))
                .and(path_regex(r"/session/authenticator-request"))
                .respond_with(|req: &Request| {
                    let body: serde_json::Value =
                        serde_json::from_slice(&req.body).expect("authenticator body is JSON");
                    let port = body["data"]["BROWSER_MODE_REDIRECT_PORT"]
                        .as_str()
                        .expect("BROWSER_MODE_REDIRECT_PORT")
                        .to_string();
                    ResponseTemplate::new(200).set_body_json(serde_json::json!({
                        "success": true,
                        "data": {
                            "ssoUrl": format!(
                                "https://idp.snowflake.com/sso?browser_mode_redirect_port={port}"
                            ),
                            "proofKey": "proof"
                        }
                    }))
                })
                .expect(1)
                .mount(&server)
                .await;
            let bodies = Arc::new(Mutex::new(Vec::<serde_json::Value>::new()));
            let bodies_for_mock = Arc::clone(&bodies);
            Mock::given(method("POST"))
                .and(path_regex(r"/session/v1/login-request"))
                .respond_with(move |req: &Request| {
                    let body: serde_json::Value =
                        serde_json::from_slice(&req.body).expect("login body is JSON");
                    let n = {
                        let mut recorded = bodies_for_mock.lock().expect("bodies");
                        recorded.push(body);
                        recorded.len()
                    };
                    if n == 1 {
                        ResponseTemplate::new(200).set_body_json(serde_json::json!({
                            "success": false,
                            "code": "390195",
                            "message": "The provided ID Token is invalid"
                        }))
                    } else {
                        ResponseTemplate::new(200).set_body_json(serde_json::json!({
                            "success": true,
                            "data": {
                                "token": "session-token",
                                "masterToken": "master-token",
                                "sessionId": 42,
                                "idToken": "fresh-id-token"
                            }
                        }))
                    }
                })
                .expect(2)
                .mount(&server)
                .await;

            let opener: crate::config::rest_parameters::BrowserOpenFn = Arc::new(
                move |url: &str| {
                    let port: u16 = url::Url::parse(url)
                        .expect("sso url")
                        .query_pairs()
                        .find(|(k, _)| k == "browser_mode_redirect_port")
                        .expect("port query")
                        .1
                        .parse()
                        .expect("port");
                    let mut stream = std::net::TcpStream::connect(("127.0.0.1", port))
                        .expect("loopback connect");
                    let body = r#"{"token":"sso-token","consent":false}"#;
                    let request = format!(
                        "POST / HTTP/1.1\r\nHost: localhost\r\nOrigin: {origin}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    stream.write_all(request.as_bytes()).expect("write token");
                    let mut buf = Vec::new();
                    let _ = stream.read_to_end(&mut buf);
                    Ok(())
                },
            );
            let cache = Arc::new(StickyRejectedCache {
                token: Mutex::new("rejected-id-token".to_string()),
                gets: AtomicUsize::new(0),
                removes: AtomicUsize::new(0),
                saved: Mutex::new(Vec::new()),
            });
            let params = LoginParameters {
                server_url: server.uri(),
                login_method: LoginMethod::ExternalBrowser {
                    username: "alice".to_string(),
                    authentication_timeout_secs: 30,
                    client_store_temporary_credential: true,
                    browser_redirect_port: 0,
                },
                disable_parallel_user_prompt: true,
                browser_hooks: crate::config::rest_parameters::BrowserHooks {
                    opener: Some(opener),
                    ..Default::default()
                },
                ..test_login_params()
            };
            let result = snowflake_login_with_client(
                &LoginClients::new(&reqwest::Client::new()),
                &params,
                None,
                Some(Arc::clone(&cache) as Arc<dyn TokenCache>),
                None,
                &RetryPolicy::default(),
                None,
                None,
            )
            .await
            .expect("retry login");

            assert_eq!(
                result.tokens.session_token.reveal().as_str(),
                "session-token"
            );
            let recorded = bodies.lock().expect("bodies").clone();
            assert_eq!(recorded.len(), 2);
            assert_eq!(recorded[0]["data"]["AUTHENTICATOR"], "ID_TOKEN");
            assert_eq!(recorded[0]["data"]["TOKEN"], "rejected-id-token");
            assert_eq!(recorded[1]["data"]["AUTHENTICATOR"], "EXTERNALBROWSER");
            assert_eq!(recorded[1]["data"]["TOKEN"], "sso-token");
            assert_eq!(recorded[1]["data"]["PROOF_KEY"], "proof");
            assert_eq!(cache.gets.load(Ordering::SeqCst), 1);
            assert_eq!(cache.removes.load(Ordering::SeqCst), 1);
            assert!(
                cache.saved.lock().expect("saved").is_empty(),
                "denied consent must not store the fresh ID token"
            );
        }
    }

    mod dpop_bound_session_tests {
        use super::*;
        use crate::crypto::dpop::test_fixtures::{decode_jwt, header_jkt, token_hash};
        use std::sync::{Arc, Mutex};
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, Request, ResponseTemplate};

        fn member_names(value: &serde_json::Value) -> Vec<String> {
            match value {
                serde_json::Value::Object(map) => map
                    .iter()
                    .flat_map(|(name, member)| {
                        std::iter::once(name.clone()).chain(member_names(member))
                    })
                    .collect(),
                serde_json::Value::Array(items) => items.iter().flat_map(member_names).collect(),
                _ => Vec::new(),
            }
        }

        fn key_pair_params(server_url: String, enable_dpop_bound_session: bool) -> LoginParameters {
            let rsa = openssl::rsa::Rsa::generate(2048).unwrap();
            let pem = String::from_utf8(rsa.private_key_to_pem().unwrap()).unwrap();
            LoginParameters {
                server_url,
                login_method: LoginMethod::PrivateKey {
                    username: "testuser".to_string(),
                    private_key: pem.into(),
                    passphrase: None,
                    jwt_timeout_secs: 60,
                },
                enable_dpop_bound_session,
                ..test_login_params()
            }
        }

        async fn login(params: &LoginParameters) -> Result<LoginResult, RestError> {
            snowflake_login_with_client(
                &LoginClients::new(&reqwest::Client::new()),
                params,
                None,
                None,
                None,
                &RetryPolicy::default(),
                None,
                None,
            )
            .await
        }

        fn login_response(dpop_bound: Option<bool>) -> ResponseTemplate {
            let mut data = serde_json::json!({
                "token": "session",
                "masterToken": "master",
                "sessionId": 1
            });
            if let Some(bound) = dpop_bound {
                data["dpopBound"] = bound.into();
            }
            ResponseTemplate::new(200)
                .set_body_json(serde_json::json!({ "success": true, "data": data }))
        }

        type SeenLogin = Arc<Mutex<Option<(Option<String>, String)>>>;

        /// Records the `DPoP` header and the key-pair JWT of the last login request.
        async fn mount_login(server: &MockServer, dpop_bound: Option<bool>) -> SeenLogin {
            let seen = Arc::new(Mutex::new(None));
            let seen_by_mock = seen.clone();
            Mock::given(method("POST"))
                .and(path("/session/v1/login-request"))
                .respond_with(move |req: &Request| {
                    let proof = req
                        .headers
                        .get("DPoP")
                        .map(|v| v.to_str().unwrap().to_string());
                    let body: serde_json::Value = serde_json::from_slice(&req.body).unwrap();
                    let jwt = body["data"]["TOKEN"]
                        .as_str()
                        .unwrap_or_default()
                        .to_string();
                    *seen_by_mock.lock().unwrap() = Some((proof, jwt));
                    login_response(dpop_bound)
                })
                .mount(server)
                .await;
            seen
        }

        fn oauth_client_credentials_params(server_url: String) -> LoginParameters {
            oauth_client_credentials_params_with(server_url, true)
        }

        fn oauth_client_credentials_params_with(
            server_url: String,
            oauth_enable_dpop: bool,
        ) -> LoginParameters {
            let token_url = Url::parse(&format!("{server_url}/token")).unwrap();
            LoginParameters {
                server_url,
                login_method: LoginMethod::OAuthClientCredentials(
                    crate::config::rest_parameters::OAuthClientCredentialsConfig {
                        username: "testuser".to_string(),
                        client_id: "cid".to_string(),
                        client_secret: "secret".into(),
                        token_url,
                        scope: None,
                        credentials_in_body: false,
                        flow_options: crate::config::rest_parameters::OAuthFlowOptions {
                            enable_dpop: oauth_enable_dpop,
                            authentication_timeout_secs:
                                crate::config::rest_parameters::DEFAULT_AUTHENTICATION_TIMEOUT_SECS,
                        },
                    },
                ),
                ..test_login_params()
            }
        }

        async fn mount_idp_token(server: &MockServer) -> Arc<Mutex<Option<String>>> {
            let token_request_proof = Arc::new(Mutex::new(None));
            let seen_by_idp = token_request_proof.clone();
            Mock::given(method("POST"))
                .and(path("/token"))
                .respond_with(move |req: &Request| {
                    *seen_by_idp.lock().unwrap() = req
                        .headers
                        .get("DPoP")
                        .map(|v| v.to_str().unwrap().to_string());
                    ResponseTemplate::new(200).set_body_raw(
                        r#"{"access_token":"AT-CC","token_type":"DPoP","expires_in":900}"#,
                        "application/json",
                    )
                })
                .mount(server)
                .await;
            token_request_proof
        }

        #[tokio::test]
        async fn oauth_login_proves_with_the_key_the_idp_bound_the_token_to() {
            let server = MockServer::start().await;
            let token_request_proof = mount_idp_token(&server).await;
            let seen = mount_login(&server, None).await;

            login(&oauth_client_credentials_params(server.uri()))
                .await
                .expect("OAuth login");

            let token_request_proof = token_request_proof
                .lock()
                .unwrap()
                .clone()
                .expect("DPoP header on the token request");
            let (login_proof, _) = seen.lock().unwrap().clone().expect("login request");
            let login_proof = login_proof.expect("DPoP header on the login request");
            assert_eq!(
                header_jkt(&decode_jwt(&login_proof).0),
                header_jkt(&decode_jwt(&token_request_proof).0),
                "the login must prove with the key the token is bound to"
            );
        }

        fn proof_jkt(proof: &Arc<Mutex<Option<String>>>) -> String {
            let proof = proof.lock().unwrap().clone().expect("DPoP header");
            header_jkt(&decode_jwt(&proof).0)
        }

        fn session_jkt(result: &LoginResult) -> String {
            let key = result.dpop_key.as_ref().expect("the session keeps a key");
            crate::crypto::dpop::jwk_thumbprint(key.key()).unwrap()
        }

        #[tokio::test]
        async fn a_session_bound_at_an_oauth_login_keeps_the_idp_key() {
            let server = MockServer::start().await;
            let token_request_proof = mount_idp_token(&server).await;
            mount_login(&server, Some(true)).await;

            let result = login(&oauth_client_credentials_params(server.uri()))
                .await
                .expect("OAuth login");

            assert_eq!(session_jkt(&result), proof_jkt(&token_request_proof));
        }

        #[tokio::test]
        async fn a_session_the_server_did_not_bind_keeps_no_key() {
            let server = MockServer::start().await;
            mount_idp_token(&server).await;
            mount_login(&server, None).await;

            let result = login(&oauth_client_credentials_params(server.uri()))
                .await
                .expect("OAuth login");

            assert!(result.dpop_key.is_none());
        }

        #[tokio::test]
        async fn a_retried_oauth_login_keeps_the_key_of_the_new_token() {
            let server = MockServer::start().await;
            let token_request_proof = mount_idp_token(&server).await;
            Mock::given(method("POST"))
                .and(path("/session/v1/login-request"))
                .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                    "success": false,
                    "code": "390303",
                    "message": "Invalid OAuth access token."
                })))
                .up_to_n_times(1)
                .with_priority(1)
                .mount(&server)
                .await;
            let login_proof = Arc::new(Mutex::new(None));
            let seen_by_login = login_proof.clone();
            Mock::given(method("POST"))
                .and(path("/session/v1/login-request"))
                .respond_with(move |req: &Request| {
                    *seen_by_login.lock().unwrap() = req
                        .headers
                        .get("DPoP")
                        .map(|v| v.to_str().unwrap().to_string());
                    login_response(Some(true))
                })
                .with_priority(2)
                .mount(&server)
                .await;

            let result = login(&oauth_client_credentials_params(server.uri()))
                .await
                .expect("retried OAuth login");

            assert_eq!(session_jkt(&result), proof_jkt(&login_proof));
            assert_eq!(session_jkt(&result), proof_jkt(&token_request_proof));
        }

        async fn mount_idp_bearer_token(server: &MockServer) {
            Mock::given(method("POST"))
                .and(path("/token"))
                .respond_with(ResponseTemplate::new(200).set_body_raw(
                    r#"{"access_token":"AT-CC","token_type":"Bearer","expires_in":900}"#,
                    "application/json",
                ))
                .mount(server)
                .await;
        }

        fn login_proof_jkt(seen: &SeenLogin) -> String {
            let (proof, _) = seen.lock().unwrap().clone().expect("login request");
            header_jkt(&decode_jwt(&proof.expect("DPoP header on the login request")).0)
        }

        #[tokio::test]
        async fn a_bound_session_option_with_a_bound_oauth_token_keeps_the_idp_key() {
            let server = MockServer::start().await;
            let token_request_proof = mount_idp_token(&server).await;
            let seen = mount_login(&server, Some(true)).await;
            let params = LoginParameters {
                enable_dpop_bound_session: true,
                ..oauth_client_credentials_params(server.uri())
            };

            let result = login(&params).await.expect("bound OAuth login");

            let idp_jkt = proof_jkt(&token_request_proof);
            assert_eq!(login_proof_jkt(&seen), idp_jkt, "one key, not two");
            assert_eq!(session_jkt(&result), idp_jkt);
        }

        #[tokio::test]
        async fn a_bound_session_option_with_an_unbound_oauth_token_proves_a_new_key() {
            let server = MockServer::start().await;
            mount_idp_bearer_token(&server).await;
            let seen = mount_login(&server, Some(true)).await;
            let params = LoginParameters {
                enable_dpop_bound_session: true,
                ..oauth_client_credentials_params_with(server.uri(), false)
            };

            let result = login(&params).await.expect("bound OAuth login");

            assert_eq!(session_jkt(&result), login_proof_jkt(&seen));
        }

        #[tokio::test]
        async fn a_bound_session_option_with_a_pre_acquired_token_proves_a_new_key() {
            let server = MockServer::start().await;
            let seen = mount_login(&server, Some(true)).await;
            let params = LoginParameters {
                server_url: server.uri(),
                login_method: LoginMethod::OAuthAccessToken {
                    username: "testuser".to_string(),
                    token: "pre-acquired".into(),
                },
                enable_dpop_bound_session: true,
                ..test_login_params()
            };

            let result = login(&params).await.expect("bound OAuth login");

            assert_eq!(session_jkt(&result), login_proof_jkt(&seen));
        }

        #[tokio::test]
        async fn a_bound_session_option_fails_an_oauth_login_the_server_did_not_bind() {
            let server = MockServer::start().await;
            mount_idp_bearer_token(&server).await;
            mount_login(&server, None).await;
            let params = LoginParameters {
                enable_dpop_bound_session: true,
                ..oauth_client_credentials_params_with(server.uri(), false)
            };

            let result = login(&params).await;

            assert!(
                matches!(result, Err(RestError::DPoPSessionNotBound { .. })),
                "got {result:?}"
            );
        }

        #[tokio::test]
        async fn a_retried_proof_alone_login_proves_a_key_again() {
            let server = MockServer::start().await;
            mount_idp_bearer_token(&server).await;
            Mock::given(method("POST"))
                .and(path("/session/v1/login-request"))
                .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                    "success": false,
                    "code": "390303",
                    "message": "Invalid OAuth access token."
                })))
                .up_to_n_times(1)
                .with_priority(1)
                .mount(&server)
                .await;
            let seen = mount_login(&server, Some(true)).await;
            let params = LoginParameters {
                enable_dpop_bound_session: true,
                ..oauth_client_credentials_params_with(server.uri(), false)
            };

            let result = login(&params).await.expect("retried bound OAuth login");

            assert_eq!(session_jkt(&result), login_proof_jkt(&seen));
        }

        #[tokio::test]
        async fn oauth_login_proof_covers_the_access_token() {
            let server = MockServer::start().await;
            mount_idp_token(&server).await;
            let seen = mount_login(&server, None).await;

            login(&oauth_client_credentials_params(server.uri()))
                .await
                .expect("OAuth login");

            let (login_proof, _) = seen.lock().unwrap().clone().expect("login request");
            let claims = decode_jwt(&login_proof.expect("DPoP header on the login request")).1;
            assert_eq!(claims["ath"], token_hash("AT-CC"));
        }

        #[tokio::test]
        async fn key_pair_login_sends_a_proof_and_binds_the_jwt_to_its_key() {
            let server = MockServer::start().await;
            let seen = mount_login(&server, Some(true)).await;

            let result = login(&key_pair_params(server.uri(), true))
                .await
                .expect("bound login");

            let (proof, jwt) = seen.lock().unwrap().clone().expect("login request");
            let proof = proof.expect("DPoP header on the login request");
            let (header, claims) = decode_jwt(&proof);
            assert_eq!(header["typ"], "dpop+jwt");
            assert_eq!(claims["htm"], "POST");
            assert!(
                claims.get("ath").is_none(),
                "a key-pair login presents no access token"
            );
            assert_eq!(
                claims["htu"],
                format!("{}/session/v1/login-request", server.uri())
            );
            let jkt = header_jkt(&header);
            assert_eq!(
                decode_jwt(&jwt).1["cnf"]["jkt"],
                jkt,
                "the key-pair JWT must carry the proof key's thumbprint"
            );
            let session_key = result.dpop_key.expect("the session keeps its key");
            assert_eq!(
                crate::crypto::dpop::jwk_thumbprint(session_key.key()).unwrap(),
                jkt,
                "later requests must prove possession of the key the login proved"
            );
        }

        #[tokio::test]
        async fn the_login_body_never_carries_the_dpop_key() {
            let server = MockServer::start().await;
            mount_login(&server, Some(true)).await;

            login(&key_pair_params(server.uri(), true))
                .await
                .expect("bound login");

            let requests = server.received_requests().await.expect("request recording");
            let body: serde_json::Value =
                serde_json::from_slice(&requests[0].body).expect("JSON login body");
            let names = member_names(&body);
            assert!(
                !names
                    .iter()
                    .any(|name| matches!(name.as_str(), "jwk" | "d" | "dpop_key")),
                "the login body must not carry the DPoP JWK, got members {names:?}"
            );
        }

        #[tokio::test]
        async fn login_fails_when_the_server_does_not_bind_the_session() {
            for dpop_bound in [None, Some(false)] {
                let server = MockServer::start().await;
                mount_login(&server, dpop_bound).await;

                let result = login(&key_pair_params(server.uri(), true)).await;

                assert!(
                    matches!(result, Err(RestError::DPoPSessionNotBound { .. })),
                    "dpopBound={dpop_bound:?} must fail the connection, got {result:?}"
                );
            }
        }

        #[tokio::test]
        async fn unsupported_login_methods_fail_before_any_request() {
            let server = MockServer::start().await;
            Mock::given(method("POST"))
                .respond_with(login_response(Some(true)))
                .expect(0)
                .mount(&server)
                .await;
            let session_token = LoginMethod::SessionToken {
                session_token: "handed-over-session".into(),
                master_token: "handed-over-master".into(),
                master_validity_in_seconds: None,
            };
            for login_method in [test_login_params().login_method, session_token] {
                let params = LoginParameters {
                    server_url: server.uri(),
                    login_method,
                    enable_dpop_bound_session: true,
                    ..test_login_params()
                };

                let result = login(&params).await;

                assert!(
                    matches!(result, Err(RestError::DPoPBindingUnsupported { .. })),
                    "got {result:?}"
                );
            }
        }

        #[tokio::test]
        async fn a_host_backend_login_is_refused_rather_than_left_unbound() {
            let backend = RecordingBackend::default();

            let result = snowflake_login_with_client(
                &LoginClients::new(&reqwest::Client::new()),
                &key_pair_params("http://127.0.0.1:1".to_string(), true),
                None,
                None,
                None,
                &RetryPolicy::default(),
                Some(&backend),
                None,
            )
            .await;

            assert!(
                matches!(result, Err(RestError::DPoPBindingUnsupported { .. })),
                "got {result:?}"
            );
            assert_eq!(backend.authenticate_calls.load(Ordering::Relaxed), 0);
        }

        #[tokio::test]
        async fn key_pair_login_without_the_option_is_unchanged() {
            let server = MockServer::start().await;
            let seen = mount_login(&server, None).await;

            let result = login(&key_pair_params(server.uri(), false))
                .await
                .expect("unbound login");
            assert!(result.dpop_key.is_none());

            let (proof, jwt) = seen.lock().unwrap().clone().expect("login request");
            assert!(proof.is_none(), "no DPoP header without the option");
            assert!(
                decode_jwt(&jwt).1.get("cnf").is_none(),
                "no cnf without the option"
            );
        }
    }

    mod dpop_session_request_tests {
        use super::*;
        use crate::crypto::dpop::jwk_thumbprint;
        use crate::crypto::dpop::test_fixtures::{decode_jwt, header_jkt, token_hash};
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        async fn proofs(server: &MockServer) -> Vec<Option<String>> {
            server
                .received_requests()
                .await
                .expect("request recording")
                .iter()
                .map(|request| {
                    request
                        .headers
                        .get("DPoP")
                        .map(|value| value.to_str().unwrap().to_owned())
                })
                .collect()
        }

        fn bound_query_parameters(server_url: String, key: &DPoPSessionKey) -> QueryParameters {
            QueryParameters {
                server_url,
                dpop_key: Some(key.clone()),
                ..test_query_params()
            }
        }

        #[tokio::test]
        async fn each_query_attempt_carries_a_fresh_proof_for_the_session_token() {
            let server = MockServer::start().await;
            Mock::given(method("POST"))
                .and(path(QUERY_REQUEST_PATH))
                .respond_with(ResponseTemplate::new(503))
                .up_to_n_times(1)
                .mount(&server)
                .await;
            Mock::given(method("POST"))
                .and(path(QUERY_REQUEST_PATH))
                .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                    "success": true,
                    "data": { "queryId": "01abcdef-0000-0000-0000-000000000000" }
                })))
                .mount(&server)
                .await;
            let key = crate::http::dpop::test_fixtures::session_key();

            execute_sync_query(
                &reqwest::Client::new(),
                &bound_query_parameters(server.uri(), &key),
                "session-token",
                &QueryInput::new("SELECT 1"),
                uuid::Uuid::new_v4(),
                &RetryPolicy::default(),
            )
            .await
            .expect("the retried query succeeds");

            let claims: Vec<_> = proofs(&server)
                .await
                .iter()
                .map(|proof| {
                    let (header, claims) =
                        decode_jwt(proof.as_deref().expect("a proof on every attempt"));
                    assert_eq!(header_jkt(&header), jwk_thumbprint(key.key()).unwrap());
                    claims
                })
                .collect();
            assert_eq!(claims.len(), 2);
            for claim in &claims {
                assert_eq!(claim["htm"], "POST");
                assert_eq!(
                    claim["htu"],
                    format!("{}{QUERY_REQUEST_PATH}", server.uri())
                );
                assert_eq!(claim["ath"], token_hash("session-token"));
            }
            assert_ne!(claims[0]["jti"], claims[1]["jti"]);
        }

        #[tokio::test]
        async fn queries_on_an_unbound_session_carry_no_proof() {
            let server = MockServer::start().await;
            Mock::given(method("POST"))
                .and(path(QUERY_REQUEST_PATH))
                .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                    "success": true,
                    "data": { "queryId": "01abcdef-0000-0000-0000-000000000000" }
                })))
                .mount(&server)
                .await;

            execute_sync_query(
                &reqwest::Client::new(),
                &QueryParameters {
                    server_url: server.uri(),
                    ..test_query_params()
                },
                "session-token",
                &QueryInput::new("SELECT 1"),
                uuid::Uuid::new_v4(),
                &RetryPolicy::default(),
            )
            .await
            .expect("query");

            assert_eq!(proofs(&server).await, vec![None]);
        }

        #[tokio::test]
        async fn a_query_asked_for_a_nonce_is_sent_again_with_it() {
            let server = MockServer::start().await;
            Mock::given(method("POST"))
                .and(path(QUERY_REQUEST_PATH))
                .respond_with(
                    ResponseTemplate::new(200)
                        .insert_header("DPoP-Nonce", "nonce-1")
                        .insert_header("WWW-Authenticate", r#"DPoP error="use_dpop_nonce""#)
                        .set_body_json(serde_json::json!({
                            "success": false,
                            "message": "DPoP nonce required",
                            "data": { "dpopError": "use_dpop_nonce" },
                        })),
                )
                .up_to_n_times(1)
                .mount(&server)
                .await;
            Mock::given(method("POST"))
                .and(path(QUERY_REQUEST_PATH))
                .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                    "success": true,
                    "data": { "queryId": "01abcdef-0000-0000-0000-000000000000" }
                })))
                .mount(&server)
                .await;
            let key = crate::http::dpop::test_fixtures::session_key();

            execute_sync_query(
                &reqwest::Client::new(),
                &bound_query_parameters(server.uri(), &key),
                "session-token",
                &QueryInput::new("SELECT 1"),
                uuid::Uuid::new_v4(),
                &RetryPolicy::default(),
            )
            .await
            .expect("the query succeeds once the proof carries the nonce");

            let claims: Vec<_> = proofs(&server)
                .await
                .iter()
                .map(|proof| decode_jwt(proof.as_deref().expect("a proof")).1)
                .collect();
            assert_eq!(claims.len(), 2);
            assert!(claims[0].get("nonce").is_none());
            assert_eq!(claims[1]["nonce"], "nonce-1");
            assert_eq!(claims[1]["ath"], token_hash("session-token"));
        }

        #[tokio::test]
        async fn the_login_nonce_is_in_the_first_proof_after_login() {
            let server = MockServer::start().await;
            Mock::given(method("POST"))
                .and(path("/session/v1/login-request"))
                .respond_with(
                    ResponseTemplate::new(200)
                        .insert_header("DPoP-Nonce", "login-nonce")
                        .set_body_json(serde_json::json!({
                            "success": true,
                            "data": {
                                "token": "session",
                                "masterToken": "master",
                                "sessionId": 1,
                                "dpopBound": true,
                            },
                        })),
                )
                .mount(&server)
                .await;
            Mock::given(method("POST"))
                .and(path("/session/heartbeat"))
                .respond_with(
                    ResponseTemplate::new(200)
                        .set_body_json(serde_json::json!({ "success": true })),
                )
                .mount(&server)
                .await;
            let rsa = openssl::rsa::Rsa::generate(2048).unwrap();
            let params = LoginParameters {
                server_url: server.uri(),
                login_method: LoginMethod::PrivateKey {
                    username: "testuser".to_string(),
                    private_key: String::from_utf8(rsa.private_key_to_pem().unwrap())
                        .unwrap()
                        .into(),
                    passphrase: None,
                    jwt_timeout_secs: 60,
                },
                enable_dpop_bound_session: true,
                ..test_login_params()
            };
            let result = snowflake_login_with_client(
                &LoginClients::new(&reqwest::Client::new()),
                &params,
                None,
                None,
                None,
                &RetryPolicy::default(),
                None,
                None,
            )
            .await
            .expect("bound login");

            heartbeat::send_heartbeat(
                &reqwest::Client::new(),
                &Url::parse(&server.uri()).unwrap(),
                &test_client_info(),
                "session",
                result.dpop_key.as_ref(),
            )
            .await
            .expect("heartbeat");

            let requests = server.received_requests().await.unwrap();
            let heartbeat_proof = requests
                .iter()
                .find(|request| request.url.path() == "/session/heartbeat")
                .and_then(|request| request.headers.get("DPoP"))
                .expect("a proof on the heartbeat");
            let (_, claims) = decode_jwt(heartbeat_proof.to_str().unwrap());
            assert_eq!(claims["nonce"], "login-nonce");
        }

        #[tokio::test]
        async fn refresh_proves_possession_with_the_master_token() {
            let server = MockServer::start().await;
            Mock::given(method("POST"))
                .and(path(TOKEN_REQUEST_PATH))
                .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                    "success": true,
                    "data": {
                        "sessionToken": "renewed-session",
                        "masterToken": "renewed-master",
                        "sessionId": 1,
                    },
                })))
                .mount(&server)
                .await;
            let key = crate::http::dpop::test_fixtures::session_key();
            let tokens = SessionTokens {
                session_token: "old-session".into(),
                master_token: "master".into(),
                session_id: Some(1),
                session_expires_at: None,
                master_expires_at: None,
                master_validity: None,
            };

            refresh_session(
                &reqwest::Client::new(),
                &server.uri(),
                &test_client_info(),
                &tokens,
                Some(&key),
                &RetryPolicy::default(),
            )
            .await
            .expect("refresh");

            let proofs = proofs(&server).await;
            let (header, claims) = decode_jwt(proofs[0].as_deref().expect("a proof"));
            assert_eq!(
                claims["htu"],
                format!("{}{TOKEN_REQUEST_PATH}", server.uri())
            );
            assert_eq!(
                claims["ath"],
                token_hash("master"),
                "renewal presents the master token, so the proof covers it"
            );
            assert_eq!(header_jkt(&header), jwk_thumbprint(key.key()).unwrap());
        }
    }

    mod session_token_login_tests {
        use super::*;
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        fn session_token_params(
            server_url: String,
            validate_session_token: bool,
        ) -> LoginParameters {
            LoginParameters {
                login_method: LoginMethod::SessionToken {
                    session_token: "handed-over-session".into(),
                    master_token: "handed-over-master".into(),
                    master_validity_in_seconds: Some(14400),
                },
                server_url,
                validate_session_token,
                ..test_login_params()
            }
        }

        async fn login(params: &LoginParameters) -> Result<LoginResult, RestError> {
            snowflake_login_with_client(
                &LoginClients::new(&reqwest::Client::new()),
                params,
                None,
                None,
                None,
                &RetryPolicy::default(),
                None,
                None,
            )
            .await
        }

        /// `.expect(0)` is the load-bearing assertion: adopting a pair costs no
        /// round-trip.
        #[tokio::test]
        async fn an_unvalidated_login_adopts_the_supplied_pair_without_a_request() {
            let server = MockServer::start().await;
            Mock::given(method("POST"))
                .respond_with(ResponseTemplate::new(200))
                .expect(0)
                .mount(&server)
                .await;

            let result = login(&session_token_params(server.uri(), false))
                .await
                .expect("adopting a pair must not need the server");

            assert_eq!(result.tokens.session_token.reveal(), "handed-over-session");
            assert_eq!(result.tokens.master_token.reveal(), "handed-over-master");
            assert_eq!(
                result.tokens.master_validity,
                Some(std::time::Duration::from_secs(14400))
            );
            // Only the server reports a session id, and nothing asked it.
            assert_eq!(result.tokens.session_id, None);
        }

        #[tokio::test]
        async fn a_validating_login_renews_and_reports_the_rotated_pair() {
            let server = MockServer::start().await;
            Mock::given(method("POST"))
                .and(path(TOKEN_REQUEST_PATH))
                .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                    "success": true,
                    "data": {
                        "sessionToken": "renewed-session",
                        "masterToken": "renewed-master",
                        "sessionId": 4115554,
                        "validityInSecondsST": 3600,
                        "validityInSecondsMT": 14400,
                    },
                })))
                .expect(1)
                .mount(&server)
                .await;

            let result = login(&session_token_params(server.uri(), true))
                .await
                .expect("the mocked RENEW must satisfy the login");

            assert_eq!(result.tokens.session_token.reveal(), "renewed-session");
            assert_eq!(result.tokens.master_token.reveal(), "renewed-master");
            assert_eq!(result.tokens.session_id, Some(4115554));
        }
    }

    mod snowflake_abort_query_tests {
        use super::*;
        use wiremock::matchers::{method, path_regex};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        fn query_parameters(server_url: String) -> QueryParameters {
            QueryParameters {
                server_url,
                client_info: test_client_info(),
                log_max_query_length: 1024,
                log_query_text: false,
                log_query_parameters: false,
                include_retry_reason: true,
                external_session_id: None,
                service_name: None,
                dpop_key: None,
            }
        }

        #[tokio::test]
        async fn success_true_returns_ok_aborted() {
            let server = MockServer::start().await;
            Mock::given(method("POST"))
                .and(path_regex(r"/queries/.*/abort-request"))
                .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                    "success": true,
                })))
                .expect(1)
                .mount(&server)
                .await;

            let result = snowflake_abort_query(
                &reqwest::Client::new(),
                &query_parameters(server.uri()),
                "mock_session_token",
                "01abcdef-0000-0000-0000-000000000000",
                None,
            )
            .await;

            assert!(
                matches!(result, Ok(AbortOutcome::Aborted)),
                "expected Ok(Aborted), got {result:?}"
            );
        }

        /// Server declining the abort (query not running — e.g. already
        /// completed, code `000605`) is a normal outcome — `Ok(NotRunning)`,
        /// not an error, and no retry.
        #[tokio::test]
        async fn success_false_returns_ok_not_running_without_retry() {
            let server = MockServer::start().await;
            Mock::given(method("POST"))
                .and(path_regex(r"/queries/.*/abort-request"))
                .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                    "success": false,
                    "code": "000605",
                    "message": "Query is not currently executing",
                })))
                .expect(1)
                .mount(&server)
                .await;

            let result = snowflake_abort_query(
                &reqwest::Client::new(),
                &query_parameters(server.uri()),
                "mock_session_token",
                "01abcdef-0000-0000-0000-000000000000",
                None,
            )
            .await;

            assert!(
                matches!(result, Ok(AbortOutcome::NotRunning)),
                "expected Ok(NotRunning), got {result:?}"
            );
        }

        #[tokio::test]
        async fn non_2xx_response_returns_err() {
            let server = MockServer::start().await;
            Mock::given(method("POST"))
                .and(path_regex(r"/queries/.*/abort-request"))
                .respond_with(ResponseTemplate::new(500).set_body_string("Internal Server Error"))
                .expect(1)
                .mount(&server)
                .await;

            let result = snowflake_abort_query(
                &reqwest::Client::new(),
                &query_parameters(server.uri()),
                "mock_session_token",
                "01abcdef-0000-0000-0000-000000000000",
                None,
            )
            .await;

            assert!(
                matches!(result, Err(RestError::InvalidSnowflakeResponse { .. })),
                "expected InvalidSnowflakeResponse error, got {result:?}"
            );
        }

        /// `success:false` with body code `390112` (session token expired) still
        /// routes through the existing `SessionExpired` mapping in
        /// `read_response_json`, surfaced here as `RestError::SessionExpired`.
        #[tokio::test]
        async fn session_expired_code_returns_err() {
            let server = MockServer::start().await;
            Mock::given(method("POST"))
                .and(path_regex(r"/queries/.*/abort-request"))
                .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                    "success": false,
                    "code": "390112",
                    "message": "Session token expired",
                })))
                .expect(1)
                .mount(&server)
                .await;

            let result = snowflake_abort_query(
                &reqwest::Client::new(),
                &query_parameters(server.uri()),
                "mock_session_token",
                "01abcdef-0000-0000-0000-000000000000",
                None,
            )
            .await;

            assert!(
                matches!(result, Err(RestError::SessionExpired { .. })),
                "expected SessionExpired, got {result:?}"
            );
        }
    }

    /// Mirrors [`snowflake_abort_query_tests`]: the `success`-envelope →
    /// [`AbortOutcome`] mapping for the requestId-based cancel endpoint. The
    /// outbound body shape (`{sqlText, requestId}`) and the cross-thread
    /// orchestration are covered by
    /// `tests/integration/query/operation_cancellation.rs`.
    mod snowflake_cancel_query_tests {
        use super::*;
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        fn query_parameters(server_url: String) -> QueryParameters {
            QueryParameters {
                server_url,
                client_info: test_client_info(),
                log_max_query_length: 1024,
                log_query_text: false,
                log_query_parameters: false,
                include_retry_reason: false,
                external_session_id: None,
                service_name: None,
                dpop_key: None,
            }
        }

        #[tokio::test]
        async fn success_true_returns_ok_aborted() {
            let server = MockServer::start().await;
            Mock::given(method("POST"))
                .and(path("/queries/v1/abort-request"))
                .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                    "success": true,
                })))
                .expect(1)
                .mount(&server)
                .await;

            let result = snowflake_cancel_query(
                &reqwest::Client::new(),
                &query_parameters(server.uri()),
                "mock_session_token",
                "running-request-id",
                "SELECT 1",
                None,
            )
            .await;

            assert!(
                matches!(result, Ok(AbortOutcome::Aborted)),
                "expected Ok(Aborted), got {result:?}"
            );
        }

        /// Server declining the cancel (query not running — e.g. already
        /// completed, code `000605`) is a normal outcome — `Ok(NotRunning)`,
        /// not an error.
        #[tokio::test]
        async fn success_false_returns_ok_not_running() {
            let server = MockServer::start().await;
            Mock::given(method("POST"))
                .and(path("/queries/v1/abort-request"))
                .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                    "success": false,
                    "code": "000605",
                    "message": "Query is not currently executing",
                })))
                .expect(1)
                .mount(&server)
                .await;

            let result = snowflake_cancel_query(
                &reqwest::Client::new(),
                &query_parameters(server.uri()),
                "mock_session_token",
                "running-request-id",
                "SELECT 1",
                None,
            )
            .await;

            assert!(
                matches!(result, Ok(AbortOutcome::NotRunning)),
                "expected Ok(NotRunning), got {result:?}"
            );
        }

        #[tokio::test]
        async fn non_2xx_response_returns_err() {
            let server = MockServer::start().await;
            Mock::given(method("POST"))
                .and(path("/queries/v1/abort-request"))
                .respond_with(ResponseTemplate::new(500).set_body_string("Internal Server Error"))
                .expect(1)
                .mount(&server)
                .await;

            let result = snowflake_cancel_query(
                &reqwest::Client::new(),
                &query_parameters(server.uri()),
                "mock_session_token",
                "running-request-id",
                "SELECT 1",
                None,
            )
            .await;

            assert!(
                matches!(result, Err(RestError::InvalidSnowflakeResponse { .. })),
                "expected InvalidSnowflakeResponse error, got {result:?}"
            );
        }

        /// `success:false` with body code `390112` (session token expired) still
        /// routes through the existing `SessionExpired` mapping in
        /// `read_response_json`, so `with_valid_session` can renew-and-retry.
        #[tokio::test]
        async fn session_expired_code_returns_err() {
            let server = MockServer::start().await;
            Mock::given(method("POST"))
                .and(path("/queries/v1/abort-request"))
                .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                    "success": false,
                    "code": "390112",
                    "message": "Session token expired",
                })))
                .expect(1)
                .mount(&server)
                .await;

            let result = snowflake_cancel_query(
                &reqwest::Client::new(),
                &query_parameters(server.uri()),
                "mock_session_token",
                "running-request-id",
                "SELECT 1",
                None,
            )
            .await;

            assert!(
                matches!(result, Err(RestError::SessionExpired { .. })),
                "expected SessionExpired, got {result:?}"
            );
        }
    }

    mod user_agent_tests {
        use super::*;

        const ARCH: &str = std::env::consts::ARCH;

        #[test]
        fn user_agent_without_runtime_info() {
            let info = ClientInfo {
                client_app_id: "MyApp".to_string(),
                version: "1.0.0".to_string(),
                os: "Linux".to_string(),
                ..test_client_info()
            };
            assert_eq!(user_agent(&info), format!("MyApp/1.0.0 (Linux-{ARCH})"));
        }

        #[test]
        fn user_agent_with_runtime_info() {
            let info = ClientInfo {
                client_app_id: "PythonConnector".to_string(),
                version: "3.15.0".to_string(),
                os: "Darwin".to_string(),
                runtime_name: Some("CPython".to_string()),
                runtime_version: Some("3.11.6".to_string()),
                ..test_client_info()
            };
            assert_eq!(
                user_agent(&info),
                format!("PythonConnector/3.15.0 (Darwin-{ARCH}) CPython/3.11.6")
            );
        }

        #[test]
        fn user_agent_with_only_runtime_name_no_version() {
            let info = ClientInfo {
                runtime_name: Some("CPython".to_string()),
                runtime_version: None,
                ..test_client_info()
            };
            // Only appended when both name and version are present
            assert!(!user_agent(&info).contains("CPython"));
        }

        #[test]
        fn user_agent_sanitizes_spaces_in_runtime_name() {
            let info = ClientInfo {
                client_app_id: "JDBC".to_string(),
                version: "4.0.2".to_string(),
                os: "Linux".to_string(),
                runtime_name: Some("OpenJDK 64-Bit Server VM".to_string()),
                runtime_version: Some("17.0.6".to_string()),
                ..test_client_info()
            };
            assert_eq!(
                user_agent(&info),
                format!("JDBC/4.0.2 (Linux-{ARCH}) OpenJDK_64-Bit_Server_VM/17.0.6")
            );
        }
    }

    #[cfg(test)]
    mod retry_state_tests {
        use super::*;
        use crate::config::rest_parameters::test_fixtures::test_client_info;

        fn query_params(include_retry_reason: bool) -> QueryParameters {
            QueryParameters {
                server_url: "https://example.test".into(),
                client_info: test_client_info(),
                log_max_query_length: 80,
                log_query_text: false,
                log_query_parameters: false,
                include_retry_reason,
                external_session_id: None,
                service_name: None,
                dpop_key: None,
            }
        }

        #[test]
        fn first_attempt_returns_no_params() {
            let state = RetryState::default();
            assert!(get_retry_params(&state, &query_params(true)).is_empty());
        }

        #[test]
        fn retry_includes_count_when_reason_disabled() {
            let state = RetryState::new_for_retry_after_error(2, 503);
            let params = get_retry_params(&state, &query_params(false));
            assert_eq!(params, vec![("retryCount", "1".to_string())]);
        }

        #[test]
        fn retry_includes_count_and_reason_with_status_code() {
            let state = RetryState::new_for_retry_after_error(3, 429);
            let params = get_retry_params(&state, &query_params(true));
            assert_eq!(
                params,
                vec![
                    ("retryCount", "2".to_string()),
                    ("retryReason", "429".to_string()),
                ]
            );
        }

        #[test]
        fn retry_reason_is_zero_for_transport_error() {
            let state = RetryState::new_for_retry_after_transport_error(2);
            let params = get_retry_params(&state, &query_params(true));
            assert_eq!(
                params,
                vec![
                    ("retryCount", "1".to_string()),
                    ("retryReason", "0".to_string()),
                ]
            );
        }
    }

    mod query_log_fields_tests {
        use super::*;
        use serde_json::value::RawValue;

        fn make_params(
            log_max_query_length: usize,
            text: bool,
            params: bool,
            retry_reason: bool,
        ) -> QueryParameters {
            QueryParameters {
                server_url: "https://example.test".into(),
                client_info: test_client_info(),
                log_max_query_length,
                log_query_text: text,
                log_query_parameters: params,
                include_retry_reason: retry_reason,
                external_session_id: None,
                service_name: None,
                dpop_key: None,
            }
        }

        #[test]
        fn flags_off_returns_none_none() {
            let params = make_params(80, false, false, false);
            let input = QueryInput::new("SELECT 1");
            assert_eq!(query_log_fields(&params, &input), (None, None));
        }

        #[test]
        fn bindings_flag_without_text_flag_is_noop() {
            let params = make_params(80, false, true, false);
            let input = QueryInput::new("SELECT 1");
            assert_eq!(query_log_fields(&params, &input), (None, None));
        }

        #[test]
        fn text_only_returns_full_sql_when_within_limit() {
            let params = make_params(80, true, false, false);
            let input = QueryInput::new("SELECT 1");
            let (sql, bindings) = query_log_fields(&params, &input);
            assert_eq!(sql.as_deref(), Some("SELECT 1"));
            assert!(bindings.is_none());
        }

        #[test]
        fn text_only_truncates_to_log_max_query_length() {
            let params = make_params(6, true, false, false);
            let input = QueryInput::new("SELECT * FROM t WHERE x = 1");
            let (sql, bindings) = query_log_fields(&params, &input);
            assert_eq!(sql.as_deref(), Some("SELECT"));
            assert!(bindings.is_none());
        }

        #[test]
        fn text_only_truncates_at_char_boundary_for_multibyte() {
            // "héllo" — 'é' is 2 bytes in UTF-8 but a single `char`. With limit
            // 3 we expect "hél" (3 chars), not bytes.
            let params = make_params(3, true, false, false);
            let input = QueryInput::new("héllo world");
            let (sql, _) = query_log_fields(&params, &input);
            assert_eq!(sql.as_deref(), Some("hél"));
        }

        #[test]
        fn text_and_params_includes_bindings_json() {
            let params = make_params(80, true, true, false);
            let raw: Box<RawValue> = serde_json::value::to_raw_value(&serde_json::json!({
                "1": {"type": "TEXT", "value": "hello"}
            }))
            .unwrap();
            let mut input = QueryInput::new("SELECT ?");
            input.bindings = Some(&raw);
            let (sql, bindings) = query_log_fields(&params, &input);
            assert_eq!(sql.as_deref(), Some("SELECT ?"));
            assert!(bindings.is_some());
            let bindings = bindings.unwrap();
            assert!(
                bindings.contains("hello"),
                "expected bindings JSON to contain the value, got {bindings}"
            );
        }

        #[test]
        fn text_and_params_truncates_bindings_to_log_max_query_length() {
            let params = make_params(8, true, true, false);
            let raw: Box<RawValue> = serde_json::value::to_raw_value(&serde_json::json!({
                "1": {"type": "TEXT", "value": "abcdefghijklmnop"}
            }))
            .unwrap();
            let mut input = QueryInput::new("SELECT ?");
            input.bindings = Some(&raw);
            let (sql, bindings) = query_log_fields(&params, &input);
            assert_eq!(sql.as_deref().map(str::len), Some(8));
            let bindings = bindings.expect("bindings field should be present");
            assert_eq!(bindings.chars().count(), 8);
            assert!(
                raw.get().starts_with(&bindings),
                "truncated bindings should be the prefix of the raw JSON: {bindings}"
            );
        }

        #[test]
        fn text_and_params_returns_empty_string_when_no_bindings() {
            let params = make_params(80, true, true, false);
            let input = QueryInput::new("SELECT 1");
            let (sql, bindings) = query_log_fields(&params, &input);
            assert_eq!(sql.as_deref(), Some("SELECT 1"));
            assert_eq!(bindings.as_deref(), Some(""));
        }
    }

    mod execute_sync_query_retry_tests {
        use super::*;
        use std::sync::Arc;
        use std::sync::atomic::{AtomicU32, Ordering};
        use wiremock::matchers::{method, path_regex};
        use wiremock::{Mock, MockServer, Request, ResponseTemplate};

        #[tokio::test]
        async fn retries_on_503_then_succeeds_and_sets_retry_flag_on_replays() {
            let server = MockServer::start().await;
            let attempt = Arc::new(AtomicU32::new(0));
            let captured_urls: Arc<std::sync::Mutex<Vec<String>>> =
                Arc::new(std::sync::Mutex::new(Vec::new()));

            let attempt_clone = attempt.clone();
            let captured_clone = captured_urls.clone();
            Mock::given(method("POST"))
                .and(path_regex(r"/queries/v1/query-request"))
                .respond_with(move |req: &Request| {
                    captured_clone.lock().unwrap().push(req.url.to_string());
                    let n = attempt_clone.fetch_add(1, Ordering::SeqCst);
                    if n < 2 {
                        ResponseTemplate::new(503).set_body_string("Service Unavailable")
                    } else {
                        ResponseTemplate::new(200).set_body_json(serde_json::json!({
                            "success": true,
                            "data": {
                                "queryId": "01abcdef-0000-0000-0000-000000000000",
                            }
                        }))
                    }
                })
                .expect(3)
                .mount(&server)
                .await;

            let client = reqwest::Client::new();
            let query_parameters = QueryParameters {
                server_url: server.uri(),
                client_info: test_client_info(),
                log_max_query_length: 1024,
                log_query_text: false,
                log_query_parameters: false,
                include_retry_reason: false,
                external_session_id: None,
                service_name: None,
                dpop_key: None,
            };
            let query_input = QueryInput::new("SELECT 1");

            let retry_policy = RetryPolicy::default();
            let result = execute_sync_query(
                &client,
                &query_parameters,
                "mock_session_token",
                &query_input,
                uuid::Uuid::new_v4(),
                &retry_policy,
            )
            .await;

            if let Err(e) = &result {
                panic!("Expected retry to succeed, got error: {e:?}");
            }
            assert_eq!(
                attempt.load(Ordering::SeqCst),
                3,
                "Expected exactly 3 attempts (2 failures + 1 success)",
            );

            let urls = captured_urls.lock().unwrap();
            assert_eq!(urls.len(), 3, "Should have captured 3 request URLs");
            assert!(
                !urls[0].contains("retryCount"),
                "First attempt must not include retryCount (fresh request): {}",
                urls[0]
            );
            assert!(
                urls[1].contains("retryCount=1"),
                "Second attempt must include retryCount=1: {}",
                urls[1]
            );
            assert!(
                urls[2].contains("retryCount=2"),
                "Third attempt must include retryCount=2: {}",
                urls[2]
            );

            let request_ids: Vec<&str> = urls
                .iter()
                .filter_map(|u| {
                    u.split_once("requestId=")
                        .map(|(_, rest)| rest.split('&').next().unwrap_or(rest))
                })
                .collect();
            assert_eq!(request_ids.len(), 3);
            assert!(
                request_ids[0] == request_ids[1] && request_ids[1] == request_ids[2],
                "requestId must be stable across HTTP-level retries: {:?}",
                request_ids
            );
        }
    }

    /// 2xx response carrying `success:false, code:"390112"` must be surfaced as
    /// `SessionExpired` so the RefreshContext can refresh and retry — the only
    /// behavior this envelope refactor introduces beyond the existing HTTP 401 path.
    #[tokio::test]
    async fn read_response_json_maps_body_390112_to_session_expired() {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "success": false,
                "code": "390112",
                "message": "Session token expired",
            })))
            .mount(&server)
            .await;

        let response = reqwest::Client::new()
            .post(server.uri())
            .send()
            .await
            .expect("mock request sends");

        let result = read_response_json::<serde_json::Value>(response).await;
        assert!(
            matches!(result, Err(RestError::SessionExpired { .. })),
            "expected SessionExpired, got {result:?}"
        );
    }

    /// GS 390113/390114/390115 on a 2xx query response all mean the master
    /// token can never be renewed. Each must map to `MasterTokenTerminal`,
    /// carrying the real code — not a fabricated one.
    #[tokio::test]
    async fn read_response_json_maps_master_token_terminal_codes() {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        for code in [
            MASTER_TOKEN_NOT_FOUND,
            MASTER_TOKEN_EXPIRED,
            MASTER_TOKEN_INVALID,
        ] {
            let server = MockServer::start().await;
            Mock::given(method("POST"))
                .and(path("/"))
                .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                    "success": false,
                    "code": code.to_string(),
                    "message": "Master token is no longer valid",
                })))
                .mount(&server)
                .await;

            let response = reqwest::Client::new()
                .post(server.uri())
                .send()
                .await
                .expect("mock request sends");

            let result = read_response_json::<serde_json::Value>(response).await;
            match result {
                Err(RestError::MasterTokenTerminal { code: got, .. }) => {
                    assert_eq!(
                        got, code,
                        "must preserve the real GS code, not fabricate one"
                    );
                }
                other => panic!("expected MasterTokenTerminal for code {code}, got {other:?}"),
            }
        }
    }

    /// Non-2xx bodies can carry tokens in JSON `data`; the error Display must
    /// not embed raw body content — only status and a generic body-length hint.
    #[tokio::test]
    async fn read_response_json_error_omits_raw_body_from_display() {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let secret_token = "super-secret-token-12345";
        let body = format!(
            r#"{{"success":false,"code":"390100","message":"Auth failed","data":{{"token":"{secret_token}"}}}}"#
        );
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/login"))
            .respond_with(ResponseTemplate::new(403).set_body_string(body.clone()))
            .mount(&server)
            .await;

        let response = reqwest::Client::new()
            .post(format!("{}/login", server.uri()))
            .send()
            .await
            .expect("mock request sends");

        let err = read_response_json::<serde_json::Value>(response)
            .await
            .expect_err("non-2xx should fail");
        let inner = std::error::Error::source(&err)
            .map(|s| s.to_string())
            .unwrap_or_default();
        assert!(
            inner.contains("403") && inner.contains(&format!("body length {}.", body.len())),
            "expected status and body length in inner display, outer={err}, inner={inner}"
        );
        let display = format!("{err}; {inner}");
        assert!(
            !display.contains(secret_token),
            "raw body must not appear in error display, got: {display}"
        );
        assert!(
            !display.contains("390100") && !display.contains("Auth failed"),
            "server error payload must not appear in display, got: {display}"
        );
    }

    /// Proves the WORKLOAD_IDENTITY host guard actually gates dispatch to the
    /// provider, rather than merely existing alongside it. Uses the OIDC
    /// provider (no network dependency) with a config that would fail with a
    /// *different*, provider-specific error (`MissingToken`) if it were ever
    /// reached. A disallowed `server_url` must short-circuit with the guard's
    /// `DisallowedHost` error and must never reach — let alone fail inside —
    /// `workload_identity::create_attestation`.
    mod workload_identity_host_guard_tests {
        use super::*;
        use crate::config::rest_parameters::{WifProvider, WorkloadIdentityConfig};

        /// Concatenates the `Display` message of `err` with every message in
        /// its `source()` chain. `AuthError::to_string()` only renders the
        /// outermost variant (e.g. "Workload Identity Federation attestation
        /// failed"), so assertions that need to see *which* inner error was
        /// produced must walk the chain, matching the pattern already used
        /// for root-cause extraction elsewhere in this crate (see
        /// `protobuf::apis::database_driver_v1::converter::extract_root_cause`).
        fn full_chain_message(err: &dyn std::error::Error) -> String {
            let mut messages = vec![err.to_string()];
            let mut current = err.source();
            while let Some(cause) = current {
                messages.push(cause.to_string());
                current = cause.source();
            }
            messages.join(" -> ")
        }

        fn wif_login_params(server_url: &str) -> LoginParameters {
            LoginParameters {
                login_method: LoginMethod::WorkloadIdentity(WorkloadIdentityConfig {
                    provider: WifProvider::Oidc,
                    entra_resource: None,
                    azure_client_id: None,
                    impersonation_path: Vec::new(),
                    aws_use_outbound_token: false,
                    wif_host: None,
                    // Deliberately absent: if dispatch ever reached the
                    // provider without the host guard short-circuiting first,
                    // `oidc::get_token` would fail with `MissingToken`
                    // instead — a distinct, observable error — proving the
                    // ambient-credential path was actually reached.
                    oidc_token: None,
                }),
                server_url: server_url.to_string(),
                ..test_login_params()
            }
        }

        #[tokio::test]
        async fn rejected_host_never_reaches_attestation_provider() {
            let params = wif_login_params("https://not-snowflake.example");

            let err = auth_request_data(
                &LoginClients::new(&reqwest::Client::new()),
                &params,
                None,
                None,
                None,
                &RetryPolicy::default(),
            )
            .await
            .expect_err("disallowed WIF host must fail closed");

            let display = full_chain_message(&err);
            assert!(
                display.contains("Refusing to send a Workload Identity attestation")
                    && display.contains("not-snowflake.example"),
                "expected the host-guard's DisallowedHost error, got: {display}"
            );
            assert!(
                !display.contains("pre-acquired token"),
                "OIDC provider's MissingToken error leaked through — the guard did not \
                 short-circuit before create_attestation, got: {display}"
            );
        }

        /// Control: the same config against an *allowed* host does reach the
        /// provider (and fails there, with its own `MissingToken` error,
        /// since no OIDC token was supplied). This confirms the previous
        /// test's rejection is actually caused by the host guard and not by
        /// some unrelated failure that would occur regardless of host.
        #[tokio::test]
        async fn allowed_host_does_reach_attestation_provider() {
            let params = wif_login_params("https://acct.snowflakecomputing.com");

            let err = auth_request_data(
                &LoginClients::new(&reqwest::Client::new()),
                &params,
                None,
                None,
                None,
                &RetryPolicy::default(),
            )
            .await
            .expect_err("missing OIDC token must fail");

            let display = full_chain_message(&err);
            assert!(
                display.contains("pre-acquired token"),
                "expected the OIDC provider's MissingToken error, got: {display}"
            );
            assert!(
                !display.contains("Refusing to send a Workload Identity attestation"),
                "allowed host must not trip the host guard, got: {display}"
            );
        }
    }
}
