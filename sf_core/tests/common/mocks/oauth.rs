//! OAuth 2.0 authentication mock helpers.
//!
//! Each function returns a `wiremock::Mock` for one logical step in the
//! OAuth Authorization Code (AC), Client Credentials (CC), or legacy
//! pre-acquired-token flow. These mirror the behavioral fixtures shipped
//! with the ODBC driver under
//! `Tests/UnitTests/UnitOAuthTest/wiremock/{idp_responses,snowflake_responses}`
//! and the cross-driver expectations (loopback binding, CC flow, legacy
//! OAUTH body shape, refresh-token rotation, refresh-on-failure,
//! login-request payload, error taxonomy). The caller mounts them via
//! `MockServerWithTls::mount`.
//!
//! Conventions:
//! * IdP token endpoint is at `POST /oauth/token-request` (the Snowflake
//!   default). External-IdP scenarios still hit this path
//!   because the harness routes the configured `oauth_token_request_url`
//!   to the same wiremock server.
//! * Snowflake login mocks match on `data.AUTHENTICATOR == "OAUTH"`
//!   (`AUTHENTICATOR` is always uppercase `OAUTH` in the login body, never
//!   the user-supplied authenticator string verbatim).

use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use serde_json::json;
use wiremock::matchers::{body_partial_json, body_string_contains, method, path_regex};
use wiremock::{Mock, Respond, ResponseTemplate};

// ─── IdP token endpoint — success variants ──────────────────────────────────

/// Successful AC token exchange (`grant_type=authorization_code`).
///
/// Mirrors ODBC's `idp_auth_successful.json` (the canonical AC happy
/// path). Returns `access_token`, `refresh_token`, `token_type` and
/// `expires_in` so callers can also exercise the refresh-token rotation
/// persistence path.
pub fn idp_token_endpoint_success_authorization_code() -> Mock {
    Mock::given(method("POST"))
        .and(path_regex(r"^/oauth/token-request$"))
        .and(body_string_contains("grant_type=authorization_code"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "access_token": "ac-access-token-success",
            "refresh_token": "ac-refresh-token-success",
            "token_type": "Bearer",
            "expires_in": 600,
            "refresh_token_expires_in": 86399
        })))
}

/// Successful CC token exchange (`grant_type=client_credentials`).
///
/// Mirrors ODBC's `idp_client_successful.json`. CC tokens are
/// intentionally never cached (CC is stateless by design), so this fixture does
/// not include a `refresh_token`.
pub fn idp_token_endpoint_success_client_credentials() -> Mock {
    Mock::given(method("POST"))
        .and(path_regex(r"^/oauth/token-request$"))
        .and(body_string_contains("grant_type=client_credentials"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "access_token": "cc-access-token-success",
            "token_type": "Bearer",
            "expires_in": 900
        })))
}

/// Successful refresh-token exchange (`grant_type=refresh_token`).
///
/// Mirrors ODBC's `idp_refresh_successful.json`. Returns a fresh access
/// token AND a rotated refresh token so callers can also assert the
/// rotated RT is persisted to the cache (single-use refresh-token rotation).
pub fn idp_token_endpoint_success_refresh() -> Mock {
    Mock::given(method("POST"))
        .and(path_regex(r"^/oauth/token-request$"))
        .and(body_string_contains("grant_type=refresh_token"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "access_token": "ac-access-token-refreshed",
            "refresh_token": "ac-refresh-token-rotated",
            "token_type": "Bearer",
            "expires_in": 599
        })))
}

/// Refresh exchange that returns an access token and no refresh token.
/// The cached refresh token stays in place unless single-use rotation is on.
pub fn idp_token_endpoint_refresh_omits_refresh_token() -> Mock {
    Mock::given(method("POST"))
        .and(path_regex(r"^/oauth/token-request$"))
        .and(body_string_contains("grant_type=refresh_token"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "access_token": "ac-access-token-refreshed",
            "token_type": "Bearer",
            "expires_in": 599
        })))
}

// ─── IdP token endpoint — error variants ────────────────────────────────────

/// IdP returns 400 with an `invalid_scope` body. Mirrors ODBC's
/// `idp_auth_invalid_scope.json`. The OAuth flow should surface
/// `OAuthError::IdpError { error: "invalid_scope", .. }`.
pub fn idp_token_endpoint_invalid_scope() -> Mock {
    Mock::given(method("POST"))
        .and(path_regex(r"^/oauth/token-request$"))
        .respond_with(ResponseTemplate::new(400).set_body_json(json!({
            "error": "invalid_scope",
            "error_description": "One or more scopes are not configured for the authorization server resource."
        })))
}

/// 200 OK with an empty/missing `access_token` — mirrors ODBC's
/// `idp_auth_missing_access_token.json` (the field is present but
/// empty, which our flow treats as missing). The flow
/// surfaces `OAuthError::MissingAccessToken`.
pub fn idp_token_endpoint_missing_access_token() -> Mock {
    Mock::given(method("POST"))
        .and(path_regex(r"^/oauth/token-request$"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "access_token": "",
            "refresh_token": "rt-but-no-at",
            "token_type": "Bearer",
            "expires_in": 600
        })))
}

/// IdP returns HTTP 500 with an OAuth `server_error` body. A plain-text 500
/// is only a token-response decode failure, so this body is what proves the
/// IdP error.
pub fn idp_token_endpoint_server_error() -> Mock {
    Mock::given(method("POST"))
        .and(path_regex(r"^/oauth/token-request$"))
        .respond_with(ResponseTemplate::new(500).set_body_json(json!({
            "error": "server_error",
            "error_description": "Internal Server Error from IdP"
        })))
}

/// Refresh-token exchange fails with `invalid_grant`. Mirrors ODBC's
/// `idp_refresh_failed.json`. After this fires the OAuth flow evicts the
/// cached refresh token and falls back to the full interactive flow
/// (evicts RT, then falls back to full interactive flow).
pub fn idp_token_endpoint_refresh_failed() -> Mock {
    Mock::given(method("POST"))
        .and(path_regex(r"^/oauth/token-request$"))
        .and(body_string_contains("grant_type=refresh_token"))
        .respond_with(ResponseTemplate::new(400).set_body_json(json!({
            "error": "invalid_grant",
            "error_description": "Refresh token expired or revoked"
        })))
}

// ─── Snowflake login endpoint — OAuth variants ──────────────────────────────

/// Successful Snowflake login for OAuth, asserting the request body
/// carries `AUTHENTICATOR=OAUTH` *and* the supplied `expected_token`
/// value in `data.TOKEN`. The `expected_token` echo
/// lets callers prove that a specific cached / freshly-acquired access
/// token was actually forwarded to GS — particularly useful for the
/// cached-AT short-circuit assertion.
pub fn snowflake_login_success_oauth(expected_token: &str) -> Mock {
    Mock::given(method("POST"))
        .and(path_regex(r"^/session/v1/login-request$"))
        .and(body_partial_json(json!({
            "data": {
                "AUTHENTICATOR": "OAUTH",
                "TOKEN": expected_token
            }
        })))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "success": true,
            "data": {
                "token": "mock_session_token_oauth",
                "masterToken": "mock_master_token_oauth",
                "sessionId": 12345,
                "validityInSeconds": 3600,
                "masterValidityInSeconds": 14400
            }
        })))
}

/// Successful Snowflake OAuth login that reports the session as bound to the
/// login proof's DPoP key (`dpopBound: true`).
pub fn snowflake_login_success_oauth_dpop_bound(expected_token: &str) -> Mock {
    Mock::given(method("POST"))
        .and(path_regex(r"^/session/v1/login-request$"))
        .and(body_partial_json(json!({
            "data": {
                "AUTHENTICATOR": "OAUTH",
                "TOKEN": expected_token
            }
        })))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "success": true,
            "data": {
                "token": "mock_session_token_oauth",
                "masterToken": "mock_master_token_oauth",
                "sessionId": 12345,
                "validityInSeconds": 3600,
                "masterValidityInSeconds": 14400,
                "dpopBound": true
            }
        })))
}

fn oauth_gs_failure_message(code: &str) -> &'static str {
    match code {
        "390303" => "OAuth access token is invalid.",
        "390309" => {
            "The user you were trying to authenticate as differs from the user tied to the access token."
        }
        "390318" => "OAuth access token has expired.",
        "390321" => {
            "The role requested in the connection differs from the role tied to the access token."
        }
        _ => "OAuth access token error.",
    }
}

/// Snowflake login returns an OAuth identity-binding failure (`390309` or
/// `390321`). This is not a refresh trigger.
pub fn snowflake_login_oauth_identity_mismatch(code: &str) -> Mock {
    Mock::given(method("POST"))
        .and(path_regex(r"^/session/v1/login-request$"))
        .and(body_partial_json(json!({
            "data": {
                "AUTHENTICATOR": "OAUTH"
            }
        })))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "success": false,
            "code": code,
            "message": oauth_gs_failure_message(code),
        })))
}

/// Snowflake login returns `390309`: the connection username is not the user
/// tied to the access token. This is not a refresh trigger.
pub fn snowflake_login_oauth_username_mismatch_390309() -> Mock {
    snowflake_login_oauth_identity_mismatch("390309")
}

/// First OAuth login returns `first_code`, and the next returns `second_code`.
/// Both are failures. Used to cover refresh-then-identity-mismatch (`390318`
/// followed by `390309`) without a successful retry.
pub fn snowflake_login_oauth_failure_sequence(first_code: &str, second_code: &str) -> Mock {
    Mock::given(method("POST"))
        .and(path_regex(r"^/session/v1/login-request$"))
        .and(body_partial_json(json!({
            "data": {
                "AUTHENTICATOR": "OAUTH"
            }
        })))
        .respond_with(FailureSequenceResponder {
            calls: AtomicUsize::new(0),
            first_code: first_code.to_string(),
            first_message: oauth_gs_failure_message(first_code).to_string(),
            second_code: second_code.to_string(),
            second_message: oauth_gs_failure_message(second_code).to_string(),
        })
}

/// Successful OAuth login. The first response is delayed so a second
/// connection can block on the prompt lock while GS is still in flight.
/// Later responses return immediately. The body matches any OAuth token.
pub fn snowflake_login_oauth_success_delay_first(delay: Duration) -> Mock {
    Mock::given(method("POST"))
        .and(path_regex(r"^/session/v1/login-request$"))
        .and(body_partial_json(json!({
            "data": {
                "AUTHENTICATOR": "OAUTH"
            }
        })))
        .respond_with(DelayFirstLogin {
            calls: AtomicUsize::new(0),
            delay,
        })
}

struct DelayFirstLogin {
    calls: AtomicUsize,
    delay: Duration,
}

impl Respond for DelayFirstLogin {
    fn respond(&self, _req: &wiremock::Request) -> ResponseTemplate {
        let n = self.calls.fetch_add(1, Ordering::SeqCst);
        let mut response = ResponseTemplate::new(200).set_body_json(json!({
            "success": true,
            "data": {
                "token": "mock_session_token_oauth",
                "masterToken": "mock_master_token_oauth",
                "sessionId": 12345,
                "validityInSeconds": 3600,
                "masterValidityInSeconds": 14400
            }
        }));
        if n == 0 {
            response = response.set_delay(self.delay);
        }
        response
    }
}

/// Snowflake login returns `390303` (`OAUTH_ACCESS_TOKEN_INVALID`).
/// Mirrors the cross-driver eviction trigger — drivers
/// remove the cached access token and replay the login.
pub fn snowflake_login_oauth_access_token_invalid_390303() -> Mock {
    Mock::given(method("POST"))
        .and(path_regex(r"^/session/v1/login-request$"))
        .and(body_partial_json(json!({
            "data": {
                "AUTHENTICATOR": "OAUTH"
            }
        })))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "success": false,
            "code": "390303",
            "message": "OAuth access token is invalid."
        })))
}

/// Refresh-on-failure fixture: the first matching OAuth login returns
/// the supplied Snowflake error `code` (`390303` or `390318`);
/// subsequent matching OAuth logins succeed. Returning both responses
/// from a single counter-backed responder (instead of two
/// `up_to_n_times`-gated mocks) sidesteps wiremock's mount-ordering
/// ambiguity when two equal-priority mocks match the same request —
/// cross-driver expectation: eviction always runs exactly once before
/// the retry succeeds (390303/390318 refresh-on-failure semantics).
///
/// The retry success body uses distinct token values
/// (`mock_session_token_oauth_retry`, `mock_master_token_oauth_retry`)
/// so test assertions can unambiguously distinguish the retry leg from
/// the initial failed leg.
pub fn snowflake_login_oauth_then_success(code: &str) -> Mock {
    let message = oauth_gs_failure_message(code);
    Mock::given(method("POST"))
        .and(path_regex(r"^/session/v1/login-request$"))
        .and(body_partial_json(json!({
            "data": {
                "AUTHENTICATOR": "OAUTH"
            }
        })))
        .respond_with(ThenSuccessResponder::new(code, message))
}

/// Counter-backed responder that returns a failing OAuth login (JSON
/// body with `success=false` and the supplied Snowflake error `code`)
/// on the first match, and a success body on every subsequent match.
struct ThenSuccessResponder {
    calls: AtomicUsize,
    failure_code: String,
    failure_message: String,
}

impl ThenSuccessResponder {
    fn new(code: &str, message: &str) -> Self {
        Self {
            calls: AtomicUsize::new(0),
            failure_code: code.to_string(),
            failure_message: message.to_string(),
        }
    }
}

impl Respond for ThenSuccessResponder {
    fn respond(&self, _req: &wiremock::Request) -> ResponseTemplate {
        let n = self.calls.fetch_add(1, Ordering::SeqCst);
        if n == 0 {
            ResponseTemplate::new(200).set_body_json(json!({
                "success": false,
                "code": self.failure_code,
                "message": self.failure_message,
            }))
        } else {
            ResponseTemplate::new(200).set_body_json(json!({
                "success": true,
                "data": {
                    "token": "mock_session_token_oauth_retry",
                    "masterToken": "mock_master_token_oauth_retry",
                    "sessionId": 12345,
                    "validityInSeconds": 3600,
                    "masterValidityInSeconds": 14400,
                }
            }))
        }
    }
}

struct FailureSequenceResponder {
    calls: AtomicUsize,
    first_code: String,
    first_message: String,
    second_code: String,
    second_message: String,
}

impl Respond for FailureSequenceResponder {
    fn respond(&self, _req: &wiremock::Request) -> ResponseTemplate {
        let n = self.calls.fetch_add(1, Ordering::SeqCst);
        let (code, message) = if n == 0 {
            (&self.first_code, &self.first_message)
        } else {
            (&self.second_code, &self.second_message)
        };
        ResponseTemplate::new(200).set_body_json(json!({
            "success": false,
            "code": code,
            "message": message,
        }))
    }
}
