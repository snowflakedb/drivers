//! Wiremock-driven integration tests for the OAuth login pipeline.
//!
//! Exercises the three OAuth-shaped login methods that the universal
//! driver exposes today:
//!
//! * legacy pre-acquired access token (`AUTHENTICATOR=OAUTH`, raw `token=`),
//! * authorization code with PKCE and token caching (AC), and
//! * client credentials (CC).
//!
//! Cross-driver conventions referenced in this module:
//!
//! * §6 / §10.1 — legacy `OAUTH` body shape.
//! * §3.2 / §7   — AC cache short-circuit + refresh-token exchange.
//! * §8 / §14 #9 — refresh-on-failure for `390303` / `390318`.
//! * §4 / §14 #12 — CC tokens are intentionally never cached.
//! * §13         — IdP-error / missing-access-token surface area.
//!
//! Approach (per the integration-test plan): most AC tests pre-seed
//! `KeyringTokenCache` so `acquire_authorization_code` short-circuits
//! before the loopback binds. The interactive leg is covered by
//! `should_login_with_authorization_code_through_injected_opener`,
//! which drives loopback through `connection_set_browser_opener`.
//!
//! Cache hygiene: each test uses a unique username and removes the
//! tokens it seeded as part of teardown (mirroring
//! `user_password_mfa_token_cache.rs`).

use sf_core::config::{ParamKey, param_names};
use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use base64::Engine;
use scopeguard::defer;

use crate::common::browser_opener::{
    connect_with_opener, connect_with_opener_api, get_loopback, opener_recording,
};
use crate::common::mocks::{self, oauth};
use crate::common::snowflake_test_client::SnowflakeTestClient;
use crate::common::tls_proxy::MockServerWithTls;
use sf_core::apis::database_driver_v1::{ApiError, DatabaseDriverV1, Setting};
use sf_core::token_cache::{
    CacheKey, KeyringTokenCache, TokenCache, TokenType, normalize_identifier, normalize_url,
};
use url::Url;
use wiremock::MockServer;

// Cache-short-circuit AC tests rely on the test-utils no-op browser
// launcher in `OAuthAuthorizationCodeConfig::from_settings`, so a
// missed cache hit does not open a system browser. The injected-opener
// test replaces that launcher via `connection_set_browser_opener`.

// =============================================================================
// Test Fixture
// =============================================================================

/// Reduces boilerplate for OAuth integration tests.  Holds a wiremock
/// server, a configured [`SnowflakeTestClient`], a [`KeyringTokenCache`]
/// handle, and the normalized URL components used to build cache keys.
///
/// On `Drop` the fixture removes every token type it could conceivably
/// have seeded, scoped to the unique username — avoids cross-test
/// pollution if a test panics before its explicit teardown.
pub(crate) struct OAuthTestFixture {
    pub(crate) mock: MockServerWithTls,
    pub(crate) client: SnowflakeTestClient,
    cache: KeyringTokenCache,
    /// Normalized IdP token-endpoint URL for cache key construction.
    idp_url: String,
    /// Normalized Snowflake server URL for cache key construction.
    snowflake_url: String,
    user: String,
}

impl OAuthTestFixture {
    /// Build a fixture configured for the OAuth Authorization Code flow.
    /// The wiremock server hosts both the IdP token endpoint
    /// (`/oauth/token-request`) and the Snowflake login endpoint
    /// (`/session/v1/login-request`).
    pub(crate) fn with_authorization_code(user: &str) -> Self {
        let mock = MockServerWithTls::start();
        let token_url = format!("{}/oauth/token-request", mock.http_url());
        let auth_url = format!("{}/oauth/authorize", mock.http_url());

        let client = SnowflakeTestClient::with_int_tests_params(Some(&mock.http_url()));
        client.set_connection_option(param_names::AUTHENTICATOR, "OAUTH_AUTHORIZATION_CODE");
        client.set_connection_option(param_names::USER, user);
        client.set_connection_option(param_names::OAUTH_CLIENT_ID, "test-oauth-client-id");
        client.set_connection_option(param_names::OAUTH_CLIENT_SECRET, "test-oauth-client-secret"); // pragma: allowlist secret
        client.set_connection_option(param_names::OAUTH_TOKEN_REQUEST_URL, &token_url);
        client.set_connection_option(param_names::OAUTH_AUTHORIZATION_URL, &auth_url);
        client.set_connection_option(param_names::OAUTH_SCOPE, "session:role:test_role");
        client.set_connection_option(param_names::CLIENT_STORE_TEMPORARY_CREDENTIAL, "true");

        let cache = KeyringTokenCache::new().expect("token cache should be available");
        let idp_url = normalize_url(&token_url);
        let snowflake_url = normalize_url(&mock.http_url());

        Self {
            mock,
            client,
            cache,
            idp_url,
            snowflake_url,
            user: user.to_string(),
        }
    }

    /// Build a fixture configured for the OAuth Client Credentials flow.
    pub(crate) fn with_client_credentials(user: &str) -> Self {
        let mock = MockServerWithTls::start();
        let token_url = format!("{}/oauth/token-request", mock.http_url());

        let client = SnowflakeTestClient::with_int_tests_params(Some(&mock.http_url()));
        client.set_connection_option(param_names::AUTHENTICATOR, "OAUTH_CLIENT_CREDENTIALS");
        client.set_connection_option(param_names::USER, user);
        client.set_connection_option(param_names::OAUTH_CLIENT_ID, "test-oauth-client-id");
        client.set_connection_option(param_names::OAUTH_CLIENT_SECRET, "test-oauth-client-secret"); // pragma: allowlist secret
        client.set_connection_option(param_names::OAUTH_TOKEN_REQUEST_URL, &token_url);
        client.set_connection_option(param_names::OAUTH_SCOPE, "session:role:test_role");

        let cache = KeyringTokenCache::new().expect("token cache should be available");
        let idp_url = normalize_url(&token_url);
        let snowflake_url = normalize_url(&mock.http_url());

        Self {
            mock,
            client,
            cache,
            idp_url,
            snowflake_url,
            user: user.to_string(),
        }
    }

    /// Build a fixture configured for the legacy pre-acquired token
    /// flow (`AUTHENTICATOR=OAUTH` + raw `token=`).
    pub(crate) fn with_legacy_oauth(user: &str, token: &str) -> Self {
        let mock = MockServerWithTls::start();

        let client = SnowflakeTestClient::with_int_tests_params(Some(&mock.http_url()));
        client.set_connection_option(param_names::AUTHENTICATOR, "OAUTH");
        client.set_connection_option(param_names::USER, user);
        client.set_connection_option(param_names::TOKEN, token);

        let cache = KeyringTokenCache::new().expect("token cache should be available");
        let server_url = mock.http_url();
        let idp_url = normalize_url(&server_url);
        let snowflake_url = normalize_url(&server_url);

        Self {
            mock,
            client,
            cache,
            idp_url,
            snowflake_url,
            user: user.to_string(),
        }
    }

    /// Set an arbitrary connection option.
    fn set_oauth_options(&self, options: &[(ParamKey, &str)]) {
        for (k, v) in options {
            self.client.set_connection_option(*k, v);
        }
    }

    fn cache_key(&self, token_type: TokenType) -> CacheKey {
        // The default test parameters supply role="test_role"; the production code
        // passes login_parameters.role to run_oauth_authorization_code, which uses it
        // in the CacheKey so all cache reads/writes are role-scoped.
        CacheKey {
            token_type,
            idp: self.idp_url.clone(),
            snowflake: self.snowflake_url.clone(),
            username: normalize_identifier(&self.user),
            role: normalize_identifier("test_role"),
        }
    }

    pub(crate) fn seed_access_token(&self, value: &str) {
        self.cache
            .add_token(&self.cache_key(TokenType::OAuthAccessToken), value)
            .expect("seed OAuth access token");
    }

    fn seed_refresh_token(&self, value: &str) {
        self.cache
            .add_token(&self.cache_key(TokenType::OAuthRefreshToken), value)
            .expect("seed OAuth refresh token");
    }

    fn cached_access_token(&self) -> Option<String> {
        self.cache
            .get_token(&self.cache_key(TokenType::OAuthAccessToken))
            .expect("get OAuth access token")
    }

    fn cached_refresh_token(&self) -> Option<String> {
        self.cache
            .get_token(&self.cache_key(TokenType::OAuthRefreshToken))
            .expect("get OAuth refresh token")
    }

    fn seed_dpop_bundle(&self, value: &str) {
        self.cache
            .add_token(&self.cache_key(TokenType::DpopBundledAccessToken), value)
            .expect("seed DPoP-bundled OAuth access token");
    }

    fn cached_dpop_bundle(&self) -> Option<String> {
        self.cache
            .get_token(&self.cache_key(TokenType::DpopBundledAccessToken))
            .expect("get DPoP-bundled OAuth access token")
    }

    pub(crate) fn connect(&self) -> Result<(), String> {
        self.client.connect()
    }

    fn assert_success(result: Result<(), String>, context: &str) {
        assert!(result.is_ok(), "Expected {context}, got: {result:?}");
    }

    // TODO(SNOW-3549115): Replace string-pattern matching against error
    // messages with structured matching against an `AuthenticationError`
    // enum. Matching on substrings is brittle and risks getting
    // cargo-culted to other auth tests.
    fn assert_error(result: Result<(), String>, patterns: &[&str], context: &str) {
        let error = result.expect_err(&format!("Expected {context} to fail"));
        let matches = patterns.iter().any(|p| error.contains(p));
        assert!(matches, "Expected {context}, got: {error}");
    }
}

impl Drop for OAuthTestFixture {
    fn drop(&mut self) {
        // Remove every token type we could plausibly have seeded so a
        // panicking test does not pollute the OS keyring (mirrors
        // `user_password_mfa_token_cache.rs`).
        for &tt in &[
            TokenType::OAuthAccessToken,
            TokenType::OAuthRefreshToken,
            TokenType::DpopBundledAccessToken,
        ] {
            let _ = self.cache.remove_token(&self.cache_key(tt));
        }
    }
}

/// Build a unique username scoped to the running test, so concurrent
/// runs of the suite do not race on the OS keyring (mirrors the
/// uniqueness convention in `user_password_mfa_token_cache.rs`).
pub(crate) fn unique_user(prefix: &str) -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    format!("{prefix}_{nanos}")
}

fn count_login_requests(mock: &MockServerWithTls) -> usize {
    mock.received_requests()
        .iter()
        .filter(|r| r.url.path() == "/session/v1/login-request" && r.method.as_str() == "POST")
        .count()
}

pub(crate) fn count_token_endpoint_requests(mock: &MockServerWithTls) -> usize {
    mock.received_requests()
        .iter()
        .filter(|r| r.url.path() == "/oauth/token-request" && r.method.as_str() == "POST")
        .count()
}

fn token_endpoint_bodies(mock: &MockServerWithTls) -> Vec<String> {
    mock.received_requests()
        .iter()
        .filter(|r| r.url.path() == "/oauth/token-request" && r.method.as_str() == "POST")
        .map(|r| String::from_utf8_lossy(&r.body).to_string())
        .collect()
}

fn assert_username_mismatch_leaves_connection_down(
    fixture: &OAuthTestFixture,
    result: Result<(), String>,
) {
    let error = result.expect_err("username mismatch must fail connect");
    let mismatch = "Login error: The user you were trying to authenticate as differs from the user tied to the access token., code: 390309";
    assert!(
        error.contains(mismatch),
        "expected the full mismatch error, got: {error}"
    );
    assert_eq!(
        count_login_requests(&fixture.mock),
        1,
        "390309 must not be retried"
    );
    assert_eq!(
        count_token_endpoint_requests(&fixture.mock),
        0,
        "390309 must not refresh"
    );
    let query = fixture
        .client
        .execute_query_no_unwrap("SELECT 1")
        .expect_err("query must fail when login never completed");
    assert!(
        query.contains("not initialized"),
        "expected an uninitialized connection, got: {query}"
    );
}

#[test]
fn should_reject_a_mismatched_username_for_a_pre_acquired_token() {
    // Given Authentication is set to a pre-acquired token with a username that is not the user tied to the access token
    let user = unique_user("oauth_legacy_390309");
    let fixture = OAuthTestFixture::with_legacy_oauth(&user, "legacy-mismatched-user-token");
    fixture
        .mock
        .mount(oauth::snowflake_login_oauth_username_mismatch_390309());

    // When Trying to Connect
    let result = fixture.connect();

    // Then Connection fails with "The user you were trying to authenticate as differs from the user tied to the access token."
    assert_username_mismatch_leaves_connection_down(&fixture, result);
}

#[test]
fn should_reject_a_mismatched_username_for_authorization_code() {
    // Given Authentication is set to authorization code with a username that is not the user tied to the access token
    let user = unique_user("oauth_ac_390309");
    let fixture = OAuthTestFixture::with_authorization_code(&user);
    fixture.seed_access_token("ac-mismatched-user-access-token");
    fixture
        .mock
        .mount(oauth::snowflake_login_oauth_username_mismatch_390309());

    // When Trying to Connect
    let result = fixture.connect();

    // Then Connection fails with "The user you were trying to authenticate as differs from the user tied to the access token."
    assert_username_mismatch_leaves_connection_down(&fixture, result);
}

fn assert_identity_mismatch_purges_cached_credentials(code: &str) {
    let user = unique_user(&format!("oauth_ac_{code}"));
    let fixture = OAuthTestFixture::with_authorization_code(&user);
    // A mistaken browser retry would wait out the loopback budget.
    fixture
        .client
        .set_connection_option(param_names::AUTHENTICATION_TIMEOUT, "3");
    fixture.seed_access_token("poison-access");
    fixture.seed_refresh_token("poison-refresh");
    fixture.seed_dpop_bundle("poison-dpop");
    fixture
        .mock
        .mount(oauth::snowflake_login_oauth_identity_mismatch(code));

    let result = fixture.connect();

    let error = result.expect_err("identity mismatch must fail connect");
    assert!(
        error.contains(code),
        "expected GS code {code} to surface unchanged, got: {error}"
    );
    assert_eq!(
        count_login_requests(&fixture.mock),
        1,
        "{code} must not be retried"
    );
    assert_eq!(
        count_token_endpoint_requests(&fixture.mock),
        0,
        "{code} must not refresh or open a browser"
    );
    assert!(
        fixture.cached_access_token().is_none(),
        "poisoned access token must be removed"
    );
    assert!(
        fixture.cached_refresh_token().is_none(),
        "poisoned refresh token must be removed"
    );
    assert!(
        fixture.cached_dpop_bundle().is_none(),
        "poisoned DPoP bundle must be removed"
    );
}

#[test]
fn should_purge_poisoned_oauth_cache_on_390309_without_browser_retry() {
    assert_identity_mismatch_purges_cached_credentials("390309");
}

#[test]
fn should_purge_poisoned_oauth_cache_on_390321_without_browser_retry() {
    assert_identity_mismatch_purges_cached_credentials("390321");
}

#[test]
fn should_purge_refreshed_credentials_when_390318_is_followed_by_390309() {
    let user = unique_user("oauth_ac_390318_390309");
    let fixture = OAuthTestFixture::with_authorization_code(&user);
    fixture
        .client
        .set_connection_option(param_names::AUTHENTICATION_TIMEOUT, "3");
    let stale_at = "poison-expired-access";
    fixture.seed_access_token(stale_at);
    fixture.seed_refresh_token("poison-refresh");
    fixture.seed_dpop_bundle("poison-dpop");
    fixture
        .mock
        .mount(oauth::snowflake_login_oauth_failure_sequence(
            "390318", "390309",
        ));
    fixture
        .mock
        .mount(oauth::idp_token_endpoint_success_refresh());

    let result = fixture.connect();

    let error = result.expect_err("username mismatch after refresh must fail");
    assert!(
        error.contains("390309"),
        "the original GS mismatch must surface, got: {error}"
    );
    assert!(
        !error.contains("390318"),
        "the expired-token error must not replace the mismatch, got: {error}"
    );
    assert_eq!(
        count_login_requests(&fixture.mock),
        2,
        "390318 refreshes once and 390309 does not open a browser"
    );
    assert_eq!(
        count_token_endpoint_requests(&fixture.mock),
        1,
        "exactly one refresh exchange"
    );
    let login_tokens: Vec<String> = fixture
        .mock
        .received_requests()
        .iter()
        .filter(|r| r.url.path() == "/session/v1/login-request")
        .filter_map(|r| {
            serde_json::from_slice::<serde_json::Value>(&r.body)
                .ok()?
                .pointer("/data/TOKEN")?
                .as_str()
                .map(str::to_string)
        })
        .collect();
    assert_eq!(login_tokens.first().map(String::as_str), Some(stale_at));
    assert_eq!(
        login_tokens.get(1).map(String::as_str),
        Some("ac-access-token-refreshed"),
        "the refreshed access token is presented before the mismatch cleanup"
    );
    assert!(fixture.cached_access_token().is_none());
    assert!(fixture.cached_refresh_token().is_none());
    assert!(fixture.cached_dpop_bundle().is_none());
}

// =============================================================================
// Legacy `AUTHENTICATOR=OAUTH` + raw `token=`
// =============================================================================
#[test]
fn should_login_with_legacy_oauth_using_pre_acquired_token() {
    // Given Wiremock is running and a fixture is configured with the
    // legacy OAUTH authenticator and a pre-acquired access token
    let user = unique_user("oauth_legacy_ok");
    let token = "legacy-pre-acquired-access-token";
    let fixture = OAuthTestFixture::with_legacy_oauth(&user, token);
    fixture
        .mock
        .mount(oauth::snowflake_login_success_oauth(token));

    // When Trying to Connect
    let result = fixture.connect();

    // Then Login is successful
    OAuthTestFixture::assert_success(result, "legacy OAUTH login to succeed");
    // And the IdP token endpoint must NOT have been hit (legacy flow
    // forwards the caller-supplied token unchanged).
    assert_eq!(
        count_token_endpoint_requests(&fixture.mock),
        0,
        "legacy OAUTH must not call the IdP token endpoint"
    );
}

#[test]
fn should_fail_legacy_oauth_when_snowflake_returns_390303() {
    // Given Wiremock is running with a Snowflake login that returns 390303
    let user = unique_user("oauth_legacy_390303");
    let fixture = OAuthTestFixture::with_legacy_oauth(&user, "legacy-bad-token");
    fixture
        .mock
        .mount(oauth::snowflake_login_oauth_access_token_invalid_390303());

    // When Trying to Connect
    let result = fixture.connect();

    // Then Connection fails with a login error (legacy flow has no
    // cache to evict, so the error is surfaced unchanged — legacy
    // flow has no refresh-on-failure semantics).
    OAuthTestFixture::assert_error(
        result,
        &["390303", "OAuth", "login", "auth"],
        "legacy OAUTH 390303 failure",
    );
}

// =============================================================================
// Authorization Code — injected browser opener
// =============================================================================

#[tokio::test]
async fn should_login_with_authorization_code_through_injected_opener() {
    // Given Wiremock serves the IdP token endpoint and the Snowflake login endpoint
    let server = MockServer::start().await;
    oauth::idp_token_endpoint_success_authorization_code()
        .mount(&server)
        .await;
    oauth::snowflake_login_success_oauth("ac-access-token-success")
        .mount(&server)
        .await;

    let token_url = format!("{}/oauth/token-request", server.uri());

    // And A browser opener callback is injected on the connection
    let seen = Arc::new(Mutex::new(None::<String>));
    let opener = opener_recording(Arc::clone(&seen), |url| {
        let parsed = Url::parse(url).expect("authorize url");
        let redirect = parsed
            .query_pairs()
            .find(|(k, _)| k == "redirect_uri")
            .map(|(_, v)| v.into_owned())
            .expect("redirect_uri");
        let state = parsed
            .query_pairs()
            .find(|(k, _)| k == "state")
            .map(|(_, v)| v.into_owned())
            .unwrap_or_default();
        std::thread::spawn(move || {
            let mut loopback = Url::parse(&redirect).expect("redirect url");
            loopback.set_query(Some(&format!("code=test-code&state={state}")));
            get_loopback(&loopback).expect("oauth loopback");
        });
    });

    // When Trying to Connect with OAUTH_AUTHORIZATION_CODE
    connect_with_opener(
        &server,
        &[
            (param_names::AUTHENTICATOR, "OAUTH_AUTHORIZATION_CODE"),
            (param_names::OAUTH_CLIENT_ID, "test-oauth-client-id"),
            (param_names::OAUTH_CLIENT_SECRET, "test-oauth-client-secret"),
            (
                param_names::OAUTH_AUTHORIZATION_URL,
                "https://idp.snowflake.com/oauth/authorize",
            ),
            (param_names::OAUTH_TOKEN_REQUEST_URL, token_url.as_str()),
            (param_names::OAUTH_SCOPE, "session:role:test_role"),
        ],
        opener,
    )
    .await
    .expect("oauth authorization code login through injected opener");

    // Then The injected opener receives the authorize URL and login is successful
    let seen_url = seen.lock().expect("seen").clone().expect("opener called");
    assert!(
        seen_url.starts_with("https://idp.snowflake.com/oauth/authorize?"),
        "opener must receive the authorize URL, got {seen_url}"
    );
}

#[tokio::test]
async fn should_fail_connect_when_authorize_redirect_returns_invalid_scope() {
    let server = MockServer::start().await;
    let seen = Arc::new(Mutex::new(None::<String>));
    let opener = opener_recording(Arc::clone(&seen), |url| {
        let parsed = Url::parse(url).expect("authorize url");
        let redirect = parsed
            .query_pairs()
            .find(|(k, _)| k == "redirect_uri")
            .map(|(_, v)| v.into_owned())
            .expect("redirect_uri");
        std::thread::spawn(move || {
            let mut loopback = Url::parse(&redirect).expect("redirect url");
            loopback.set_query(Some(
                "error=invalid_scope&error_description=One%20or%20more%20scopes%20are%20not%20configured%20for%20the%20authorization%20server%20resource.",
            ));
            get_loopback(&loopback).expect("oauth loopback");
        });
    });

    let err = connect_with_opener(
        &server,
        &[
            (param_names::AUTHENTICATOR, "OAUTH_AUTHORIZATION_CODE"),
            (param_names::OAUTH_CLIENT_ID, "test-oauth-client-id"),
            (param_names::OAUTH_CLIENT_SECRET, "test-oauth-client-secret"),
            (
                param_names::OAUTH_AUTHORIZATION_URL,
                "https://idp.snowflake.com/oauth/authorize",
            ),
            (param_names::OAUTH_SCOPE, "session:role:test_role"),
        ],
        opener,
    )
    .await
    .expect_err("invalid_scope redirect must fail connect");

    assert_eq!(
        err,
        "Failed to login: OAuth flow failed: Identity Provider responded with error: invalid_scope: One or more scopes are not configured for the authorization server resource."
    );
}

#[tokio::test]
async fn should_fail_connect_when_redirect_port_is_occupied() {
    let held = std::net::TcpListener::bind("127.0.0.1:0").expect("hold a port");
    let port = held.local_addr().expect("held port").port();
    let redirect_uri = format!("http://127.0.0.1:{port}/cb");
    let server = MockServer::start().await;
    let seen = Arc::new(Mutex::new(None::<String>));
    let opener = opener_recording(Arc::clone(&seen), |_| {});

    let err = connect_with_opener(
        &server,
        &[
            (param_names::AUTHENTICATOR, "OAUTH_AUTHORIZATION_CODE"),
            (param_names::OAUTH_CLIENT_ID, "test-oauth-client-id"),
            (param_names::OAUTH_CLIENT_SECRET, "test-oauth-client-secret"),
            (
                param_names::OAUTH_AUTHORIZATION_URL,
                "https://idp.snowflake.com/oauth/authorize",
            ),
            (param_names::OAUTH_REDIRECT_URI, redirect_uri.as_str()),
            (param_names::OAUTH_SCOPE, "session:role:test_role"),
        ],
        opener,
    )
    .await
    .expect_err("occupied redirect port must fail connect");

    assert_eq!(
        err,
        "Failed to login: OAuth flow failed: Failed to bind loopback listener for OAuth redirect"
    );
    assert!(
        seen.lock().expect("seen").is_none(),
        "browser opener must not run when the redirect port is taken"
    );
    drop(held);
}

// =============================================================================
// Authorization Code — cache short-circuit (preferred happy path)
// =============================================================================

#[test]
fn should_login_with_authorization_code_using_cached_access_token() {
    // Given Wiremock is running and an OAuth access token is already
    // cached for the user (so the AC flow short-circuits before binding
    // the loopback — AC state machine short-circuits on cache hit)
    let user = unique_user("oauth_ac_cached_at");
    let cached_at = "ac-cached-access-token-canary";
    let fixture = OAuthTestFixture::with_authorization_code(&user);
    fixture.seed_access_token(cached_at);
    fixture
        .mock
        .mount(oauth::snowflake_login_success_oauth(cached_at));

    // When Trying to Connect
    let result = fixture.connect();

    // Then Login is successful and no IdP token request was issued
    OAuthTestFixture::assert_success(result, "AC cached-AT login to succeed");
    assert_eq!(
        count_token_endpoint_requests(&fixture.mock),
        0,
        "cached-AT short-circuit must NOT call the IdP token endpoint"
    );
}

#[test]
fn should_login_with_authorization_code_using_cached_refresh_token() {
    // Given Wiremock is running with the IdP refresh-token endpoint
    // mounted, only a refresh token is cached for the user, and the
    // Snowflake login accepts the refreshed access token
    let user = unique_user("oauth_ac_cached_rt");
    let fixture = OAuthTestFixture::with_authorization_code(&user);
    fixture.seed_refresh_token("ac-cached-refresh-token");
    fixture
        .mock
        .mount(oauth::idp_token_endpoint_success_refresh());
    fixture.mock.mount(oauth::snowflake_login_success_oauth(
        "ac-access-token-refreshed",
    ));

    // When Trying to Connect
    let result = fixture.connect();

    // Then Login is successful, the IdP refresh endpoint was hit
    // exactly once, and the rotated tokens replaced the cached values
    // (refresh-token rotation persists rotated tokens).
    OAuthTestFixture::assert_success(result, "AC cached-RT login to succeed");
    assert_eq!(
        count_token_endpoint_requests(&fixture.mock),
        1,
        "expected exactly one IdP refresh request"
    );
    let bodies = token_endpoint_bodies(&fixture.mock);
    assert!(
        bodies
            .iter()
            .any(|body| body.contains("refresh_token=ac-cached-refresh-token")),
        "refresh grant must send the cached refresh token, got {bodies:?}"
    );
    let stored_at = fixture.cached_access_token();
    assert_eq!(
        stored_at.as_deref(),
        Some("ac-access-token-refreshed"),
        "fresh access token must be persisted to the cache"
    );
    let stored_rt = fixture.cached_refresh_token();
    assert_eq!(
        stored_rt.as_deref(),
        Some("ac-refresh-token-rotated"),
        "rotated refresh token must replace the cached one"
    );
}

#[test]
fn should_keep_cached_refresh_token_when_refresh_response_omits_it() {
    let user = unique_user("oauth_ac_keep_rt");
    let fixture = OAuthTestFixture::with_authorization_code(&user);
    let cached_refresh_token = "ac-cached-refresh-token";
    // Given only a refresh token is cached
    fixture.seed_refresh_token(cached_refresh_token);
    // And the IdP refresh response has no refresh_token
    fixture
        .mock
        .mount(oauth::idp_token_endpoint_refresh_omits_refresh_token());
    fixture.mock.mount(oauth::snowflake_login_success_oauth(
        "ac-access-token-refreshed",
    ));

    // When Trying to Connect
    let result = fixture.connect();

    // Then Login succeeds
    OAuthTestFixture::assert_success(result, "refresh without a new refresh token to succeed");
    // And the cached refresh token is unchanged
    assert_eq!(
        fixture.cached_refresh_token().as_deref(),
        Some(cached_refresh_token),
        "omitted refresh_token must leave the cached refresh token in place"
    );
    assert_eq!(
        fixture.cached_access_token().as_deref(),
        Some("ac-access-token-refreshed"),
        "fresh access token must be persisted to the cache"
    );
}

// =============================================================================
// Authorization Code — refresh-on-failure (390303 / 390318)
// =============================================================================

#[test]
fn should_evict_cached_at_and_retry_via_refresh_token_on_390303() {
    // Given Wiremock returns 390303 once, then accepts the retry, the
    // IdP refresh endpoint is mounted, and both AT + RT are pre-seeded
    let user = unique_user("oauth_ac_390303");
    let stale_at = "ac-stale-access-token";
    let fixture = OAuthTestFixture::with_authorization_code(&user);
    fixture.seed_access_token(stale_at);
    fixture.seed_refresh_token("ac-cached-refresh-token");
    fixture
        .mock
        .mount(oauth::snowflake_login_oauth_then_success("390303"));
    fixture
        .mock
        .mount(oauth::idp_token_endpoint_success_refresh());

    // When Trying to Connect
    let result = fixture.connect();

    // Then Login eventually succeeds (after eviction + refresh +
    // retry — 390303/390318 refresh-on-failure), and the originally seeded AT is
    // no longer present in the cache.
    OAuthTestFixture::assert_success(result, "AC 390303 retry to succeed");
    let stored_at = fixture.cached_access_token();
    assert_ne!(
        stored_at.as_deref(),
        Some(stale_at),
        "stale access token must be evicted after 390303"
    );
    assert_eq!(
        stored_at.as_deref(),
        Some("ac-access-token-refreshed"),
        "fresh access token must be persisted after the retry"
    );
    let stored_rt = fixture.cached_refresh_token();
    assert_eq!(
        stored_rt.as_deref(),
        Some("ac-refresh-token-rotated"),
        "rotated refresh token must replace the cached one"
    );

    let login_tokens: Vec<String> = fixture
        .mock
        .received_requests()
        .iter()
        .filter(|r| r.url.path() == "/session/v1/login-request")
        .filter_map(|r| {
            serde_json::from_slice::<serde_json::Value>(&r.body)
                .ok()?
                .pointer("/data/TOKEN")?
                .as_str()
                .map(str::to_string)
        })
        .collect();
    assert_eq!(login_tokens.first().map(String::as_str), Some(stale_at));
    assert_eq!(
        login_tokens.get(1).map(String::as_str),
        Some("ac-access-token-refreshed")
    );
}

#[test]
fn should_evict_cached_at_and_retry_via_refresh_token_on_390318() {
    // Given Wiremock returns 390318 once, then accepts the retry, the
    // IdP refresh endpoint is mounted, and both AT + RT are pre-seeded
    let user = unique_user("oauth_ac_390318");
    let stale_at = "ac-expired-access-token";
    let fixture = OAuthTestFixture::with_authorization_code(&user);
    fixture.seed_access_token(stale_at);
    fixture.seed_refresh_token("ac-cached-refresh-token");
    fixture
        .mock
        .mount(oauth::snowflake_login_oauth_then_success("390318"));
    fixture
        .mock
        .mount(oauth::idp_token_endpoint_success_refresh());

    // When Trying to Connect
    let result = fixture.connect();

    // Then Login eventually succeeds and the seeded AT was evicted
    OAuthTestFixture::assert_success(result, "AC 390318 retry to succeed");
    let stored_at = fixture.cached_access_token();
    assert_ne!(
        stored_at.as_deref(),
        Some(stale_at),
        "expired access token must be evicted after 390318"
    );
    assert_eq!(
        stored_at.as_deref(),
        Some("ac-access-token-refreshed"),
        "fresh access token must be persisted after the retry"
    );
    let stored_rt = fixture.cached_refresh_token();
    assert_eq!(
        stored_rt.as_deref(),
        Some("ac-refresh-token-rotated"),
        "rotated refresh token must replace the cached one"
    );

    let login_tokens: Vec<String> = fixture
        .mock
        .received_requests()
        .iter()
        .filter(|r| r.url.path() == "/session/v1/login-request")
        .filter_map(|r| {
            serde_json::from_slice::<serde_json::Value>(&r.body)
                .ok()?
                .pointer("/data/TOKEN")?
                .as_str()
                .map(str::to_string)
        })
        .collect();
    assert_eq!(login_tokens.first().map(String::as_str), Some(stale_at));
    assert_eq!(
        login_tokens.get(1).map(String::as_str),
        Some("ac-access-token-refreshed")
    );
}

#[tokio::test]
async fn should_evict_cached_access_token_and_open_browser_on_390318_without_refresh_token() {
    let server = MockServer::start().await;
    oauth::idp_token_endpoint_success_authorization_code()
        .mount(&server)
        .await;
    oauth::snowflake_login_oauth_then_success("390318")
        .mount(&server)
        .await;

    let user = unique_user("oauth_ac_390318_browser");
    let token_url = format!("{}/oauth/token-request", server.uri());
    let cache = KeyringTokenCache::new().expect("token cache should be available");
    let access_key = CacheKey {
        token_type: TokenType::OAuthAccessToken,
        idp: normalize_url(&token_url),
        snowflake: normalize_url(&server.uri()),
        username: normalize_identifier(&user),
        role: normalize_identifier(""),
    };
    cache
        .add_token(&access_key, "expired_token")
        .expect("seed OAuth access token");
    let refresh_key = CacheKey {
        token_type: TokenType::OAuthRefreshToken,
        ..access_key.clone()
    };
    defer! {
        let _ = cache.remove_token(&access_key);
        let _ = cache.remove_token(&refresh_key);
    }

    let seen = Arc::new(Mutex::new(None::<String>));
    let opener = opener_recording(Arc::clone(&seen), |url| {
        let parsed = Url::parse(url).expect("authorize url");
        let redirect = parsed
            .query_pairs()
            .find(|(k, _)| k == "redirect_uri")
            .map(|(_, v)| v.into_owned())
            .expect("redirect_uri");
        let state = parsed
            .query_pairs()
            .find(|(k, _)| k == "state")
            .map(|(_, v)| v.into_owned())
            .unwrap_or_default();
        std::thread::spawn(move || {
            let mut loopback = Url::parse(&redirect).expect("redirect url");
            loopback.set_query(Some(&format!("code=test-code&state={state}")));
            get_loopback(&loopback).expect("oauth loopback");
        });
    });

    connect_with_opener(
        &server,
        &[
            (param_names::AUTHENTICATOR, "OAUTH_AUTHORIZATION_CODE"),
            (param_names::OAUTH_CLIENT_ID, "test-oauth-client-id"),
            (param_names::OAUTH_CLIENT_SECRET, "test-oauth-client-secret"),
            (
                param_names::OAUTH_AUTHORIZATION_URL,
                "https://idp.snowflake.com/oauth/authorize",
            ),
            (param_names::OAUTH_TOKEN_REQUEST_URL, token_url.as_str()),
            (param_names::USER, user.as_str()),
            (param_names::OAUTH_SCOPE, "session:role:test_role"),
            (param_names::CLIENT_STORE_TEMPORARY_CREDENTIAL, "true"),
        ],
        opener,
    )
    .await
    .expect("expired access token without a refresh token should retry through the browser");

    let seen_url = seen.lock().expect("seen").clone().expect("opener called");
    assert!(
        seen_url.starts_with("https://idp.snowflake.com/oauth/authorize?"),
        "opener must receive the authorize URL, got {seen_url}"
    );
    assert_eq!(
        cache
            .get_token(&access_key)
            .expect("get OAuth access token")
            .as_deref(),
        Some("ac-access-token-success")
    );
}

struct BrowserOauthLogin {
    server: MockServer,
    opener_calls: Arc<AtomicUsize>,
    cache: KeyringTokenCache,
    access_key: CacheKey,
    result: Result<(), String>,
    reauthentication_required: bool,
}

impl BrowserOauthLogin {
    fn token(&self, token_type: TokenType) -> Option<String> {
        let key = CacheKey {
            token_type,
            ..self.access_key.clone()
        };
        self.cache.get_token(&key).expect("read OAuth cache")
    }
}

impl Drop for BrowserOauthLogin {
    fn drop(&mut self) {
        for token_type in [
            TokenType::OAuthAccessToken,
            TokenType::OAuthRefreshToken,
            TokenType::DpopBundledAccessToken,
        ] {
            let key = CacheKey {
                token_type,
                ..self.access_key.clone()
            };
            let _ = self.cache.remove_token(&key);
        }
    }
}

async fn browser_authorization_code_login(
    user: &str,
    login: wiremock::Mock,
    extra: &[(ParamKey, &str)],
) -> BrowserOauthLogin {
    let server = MockServer::start().await;
    oauth::idp_token_endpoint_success_authorization_code()
        .mount(&server)
        .await;
    login.mount(&server).await;

    let token_url = format!("{}/oauth/token-request", server.uri());
    let cache = KeyringTokenCache::new().expect("token cache should be available");
    let access_key = CacheKey {
        token_type: TokenType::OAuthAccessToken,
        idp: normalize_url(&token_url),
        snowflake: normalize_url(&server.uri()),
        username: normalize_identifier(user),
        role: normalize_identifier(""),
    };
    for token_type in [
        TokenType::OAuthAccessToken,
        TokenType::OAuthRefreshToken,
        TokenType::DpopBundledAccessToken,
    ] {
        let key = CacheKey {
            token_type,
            ..access_key.clone()
        };
        let _ = cache.remove_token(&key);
    }

    let opener_calls = Arc::new(AtomicUsize::new(0));
    let calls = opener_calls.clone();
    let opener = opener_recording(Arc::new(Mutex::new(None)), move |url| {
        calls.fetch_add(1, Ordering::SeqCst);
        let parsed = Url::parse(url).expect("authorize url");
        let redirect = parsed
            .query_pairs()
            .find(|(k, _)| k == "redirect_uri")
            .map(|(_, v)| v.into_owned())
            .expect("redirect_uri");
        let state = parsed
            .query_pairs()
            .find(|(k, _)| k == "state")
            .map(|(_, v)| v.into_owned())
            .unwrap_or_default();
        std::thread::spawn(move || {
            let mut loopback = Url::parse(&redirect).expect("redirect url");
            loopback.set_query(Some(&format!("code=test-code&state={state}")));
            get_loopback(&loopback).expect("oauth loopback");
        });
    });

    let mut options = vec![
        (param_names::AUTHENTICATOR, "OAUTH_AUTHORIZATION_CODE"),
        (param_names::OAUTH_CLIENT_ID, "test-oauth-client-id"),
        (param_names::OAUTH_CLIENT_SECRET, "test-oauth-client-secret"),
        (
            param_names::OAUTH_AUTHORIZATION_URL,
            "https://idp.snowflake.com/oauth/authorize",
        ),
        (param_names::OAUTH_TOKEN_REQUEST_URL, token_url.as_str()),
        (param_names::USER, user),
        (param_names::OAUTH_SCOPE, "session:role:test_role"),
        (param_names::CLIENT_STORE_TEMPORARY_CREDENTIAL, "true"),
    ];
    options.extend_from_slice(extra);
    let api_result = connect_with_opener_api(&server, &options, opener).await;
    let reauthentication_required = api_result
        .as_ref()
        .err()
        .is_some_and(ApiError::reauthentication_required);
    BrowserOauthLogin {
        server,
        opener_calls,
        cache,
        access_key,
        result: api_result.map_err(|err| err.to_string()),
        reauthentication_required,
    }
}

#[tokio::test]
async fn fresh_wrong_user_login_writes_nothing_and_does_not_retry_the_browser() {
    let user = unique_user("oauth_ac_fresh_390309");
    let attempt = browser_authorization_code_login(
        &user,
        oauth::snowflake_login_oauth_username_mismatch_390309(),
        &[],
    )
    .await;

    let error = attempt
        .result
        .as_ref()
        .expect_err("wrong-user login must fail");
    assert!(
        error.contains("390309"),
        "expected the GS mismatch, got: {error}"
    );
    assert_eq!(attempt.opener_calls.load(Ordering::SeqCst), 1);
    assert_eq!(count_login_requests_http(&attempt.server).await, 1);
    assert_eq!(count_token_requests_http(&attempt.server).await, 1);
    assert!(attempt.token(TokenType::OAuthAccessToken).is_none());
    assert!(attempt.token(TokenType::OAuthRefreshToken).is_none());
    assert!(attempt.token(TokenType::DpopBundledAccessToken).is_none());
}

async fn assert_fresh_browser_failure_leaves_cache_empty(
    code: &str,
    user_prefix: &str,
    extra: &[(ParamKey, &str)],
) {
    let user = unique_user(user_prefix);
    let attempt = browser_authorization_code_login(
        &user,
        oauth::snowflake_login_oauth_identity_mismatch(code),
        extra,
    )
    .await;

    let error = attempt
        .result
        .as_ref()
        .expect_err("fresh browser login must fail");
    assert!(
        error.contains(code),
        "expected GS code {code}, got: {error}"
    );
    assert_eq!(attempt.opener_calls.load(Ordering::SeqCst), 1);
    assert_eq!(count_login_requests_http(&attempt.server).await, 1);
    assert_eq!(count_token_requests_http(&attempt.server).await, 1);
    assert!(attempt.token(TokenType::OAuthAccessToken).is_none());
    assert!(attempt.token(TokenType::OAuthRefreshToken).is_none());
    assert!(attempt.token(TokenType::DpopBundledAccessToken).is_none());
    assert!(
        !attempt.reauthentication_required,
        "a fresh browser rejection must not ask the wrapper to reauthenticate"
    );
}

#[tokio::test]
async fn fresh_invalid_or_expired_token_does_not_open_a_second_browser() {
    assert_fresh_browser_failure_leaves_cache_empty("390303", "oauth_ac_fresh_390303", &[]).await;
    assert_fresh_browser_failure_leaves_cache_empty("390318", "oauth_ac_fresh_390318", &[]).await;
}

#[tokio::test]
async fn fresh_invalid_or_expired_token_with_caching_disabled_does_not_retry() {
    let disabled = [(param_names::CLIENT_STORE_TEMPORARY_CREDENTIAL, "false")];
    assert_fresh_browser_failure_leaves_cache_empty(
        "390303",
        "oauth_ac_fresh_390303_nocache",
        &disabled,
    )
    .await;
    assert_fresh_browser_failure_leaves_cache_empty(
        "390318",
        "oauth_ac_fresh_390318_nocache",
        &disabled,
    )
    .await;
}

#[tokio::test]
async fn fresh_non_identity_gs_failure_writes_nothing_and_opens_one_browser() {
    // 390100 is a logical GS rejection and is not an identity-mismatch code,
    // so a token written before login would still be in the cache afterwards.
    assert_fresh_browser_failure_leaves_cache_empty("390100", "oauth_ac_fresh_390100", &[]).await;
}

#[tokio::test]
async fn waiter_reuses_token_committed_after_delayed_gs_login() {
    let server = MockServer::start().await;
    oauth::idp_token_endpoint_success_authorization_code()
        .mount(&server)
        .await;
    oauth::snowflake_login_oauth_success_delay_first(Duration::from_millis(800))
        .mount(&server)
        .await;

    let user = unique_user("oauth_ac_delayed_gs");
    let token_url = format!("{}/oauth/token-request", server.uri());
    let cache = KeyringTokenCache::new().expect("token cache should be available");
    let access_key = CacheKey {
        token_type: TokenType::OAuthAccessToken,
        idp: normalize_url(&token_url),
        snowflake: normalize_url(&server.uri()),
        username: normalize_identifier(&user),
        role: normalize_identifier(""),
    };
    for token_type in [
        TokenType::OAuthAccessToken,
        TokenType::OAuthRefreshToken,
        TokenType::DpopBundledAccessToken,
    ] {
        let key = CacheKey {
            token_type,
            ..access_key.clone()
        };
        let _ = cache.remove_token(&key);
    }
    defer! {
        for token_type in [
            TokenType::OAuthAccessToken,
            TokenType::OAuthRefreshToken,
            TokenType::DpopBundledAccessToken,
        ] {
            let key = CacheKey {
                token_type,
                ..access_key.clone()
            };
            let _ = cache.remove_token(&key);
        }
    }

    let opener_calls = Arc::new(AtomicUsize::new(0));
    let ds = DatabaseDriverV1::new();
    let db = ds.database_new();
    let uri = Url::parse(&server.uri()).expect("mock uri");
    let mut connections = Vec::new();
    for _ in 0..2 {
        let mut options: HashMap<String, Setting> = [
            (param_names::ACCOUNT, "testaccount"),
            (param_names::HOST, uri.host_str().expect("mock host")),
            (param_names::PROTOCOL, "http"),
            (param_names::SERVER_URL, server.uri().as_str()),
            (param_names::AUTHENTICATION_TIMEOUT, "15"),
            (param_names::AUTHENTICATOR, "OAUTH_AUTHORIZATION_CODE"),
            (param_names::OAUTH_CLIENT_ID, "test-oauth-client-id"),
            (param_names::OAUTH_CLIENT_SECRET, "test-oauth-client-secret"),
            (
                param_names::OAUTH_AUTHORIZATION_URL,
                "https://idp.snowflake.com/oauth/authorize",
            ),
            (param_names::OAUTH_TOKEN_REQUEST_URL, token_url.as_str()),
            (param_names::USER, user.as_str()),
            (param_names::OAUTH_SCOPE, "session:role:test_role"),
            (param_names::CLIENT_STORE_TEMPORARY_CREDENTIAL, "true"),
        ]
        .into_iter()
        .map(|(k, v)| (k.into(), Setting::String(v.to_string())))
        .collect();
        options.insert(
            param_names::PORT.into(),
            Setting::Int(i64::from(uri.port().expect("mock port"))),
        );
        let conn = ds.connection_new();
        ds.connection_set_options(conn, options, false, None)
            .await
            .expect("set options");
        let calls = Arc::clone(&opener_calls);
        let opener = opener_recording(Arc::new(Mutex::new(None)), move |url| {
            calls.fetch_add(1, Ordering::SeqCst);
            let parsed = Url::parse(url).expect("authorize url");
            let redirect = parsed
                .query_pairs()
                .find(|(k, _)| k == "redirect_uri")
                .map(|(_, v)| v.into_owned())
                .expect("redirect_uri");
            let state = parsed
                .query_pairs()
                .find(|(k, _)| k == "state")
                .map(|(_, v)| v.into_owned())
                .unwrap_or_default();
            std::thread::spawn(move || {
                let mut loopback = Url::parse(&redirect).expect("redirect url");
                loopback.set_query(Some(&format!("code=test-code&state={state}")));
                get_loopback(&loopback).expect("oauth loopback");
            });
        });
        ds.connection_set_browser_opener(conn, opener)
            .await
            .expect("set opener");
        connections.push(conn);
    }

    let (first, second) = tokio::join!(
        ds.connection_init(None, connections[0], db),
        ds.connection_init(None, connections[1], db),
    );
    first.expect("first authorization-code login should succeed");
    second.expect("waiting authorization-code login should succeed");

    assert_eq!(opener_calls.load(Ordering::SeqCst), 1);
    assert_eq!(count_token_requests_http(&server).await, 1);
    assert_eq!(count_login_requests_http(&server).await, 2);
    let login_bodies: Vec<String> = server
        .received_requests()
        .await
        .expect("recorded requests")
        .into_iter()
        .filter(|r| r.url.path() == "/session/v1/login-request")
        .map(|r| String::from_utf8_lossy(&r.body).into_owned())
        .collect();
    assert!(
        login_bodies
            .iter()
            .all(|body| body.contains("ac-access-token-success")),
        "both logins must present the token committed after the first GS success, got {login_bodies:?}"
    );
    assert_eq!(
        cache
            .get_token(&access_key)
            .expect("read access token")
            .as_deref(),
        Some("ac-access-token-success")
    );
    let refresh_key = CacheKey {
        token_type: TokenType::OAuthRefreshToken,
        ..access_key.clone()
    };
    assert_eq!(
        cache
            .get_token(&refresh_key)
            .expect("read refresh token")
            .as_deref(),
        Some("ac-refresh-token-success")
    );
    let _ = ds.connection_release(connections[0]);
    let _ = ds.connection_release(connections[1]);
}

#[tokio::test]
async fn successful_fresh_login_commits_access_and_refresh_tokens() {
    let user = unique_user("oauth_ac_fresh_ok");
    let attempt = browser_authorization_code_login(
        &user,
        oauth::snowflake_login_success_oauth("ac-access-token-success"),
        &[],
    )
    .await;

    attempt
        .result
        .as_ref()
        .expect("fresh authorization-code login should succeed");
    assert_eq!(attempt.opener_calls.load(Ordering::SeqCst), 1);
    assert_eq!(
        attempt.token(TokenType::OAuthAccessToken).as_deref(),
        Some("ac-access-token-success")
    );
    assert_eq!(
        attempt.token(TokenType::OAuthRefreshToken).as_deref(),
        Some("ac-refresh-token-success")
    );
    assert!(attempt.token(TokenType::DpopBundledAccessToken).is_none());
}

#[tokio::test]
async fn successful_fresh_dpop_login_commits_bundle_and_refresh_token() {
    let user = unique_user("oauth_ac_fresh_dpop");
    let attempt = browser_authorization_code_login(
        &user,
        oauth::snowflake_login_success_oauth("ac-access-token-success"),
        &[(param_names::OAUTH_ENABLE_DPOP, "true")],
    )
    .await;

    attempt
        .result
        .as_ref()
        .expect("fresh DPoP authorization-code login should succeed");
    assert_eq!(attempt.opener_calls.load(Ordering::SeqCst), 1);
    assert!(
        attempt.token(TokenType::OAuthAccessToken).is_none(),
        "DPoP access tokens are stored in the bundled entry"
    );
    let bundle = attempt
        .token(TokenType::DpopBundledAccessToken)
        .expect("DPoP bundle committed after GS success");
    assert!(
        bundle
            .contains(&base64::engine::general_purpose::STANDARD.encode("ac-access-token-success")),
        "bundle must carry the accepted access token, got {bundle}"
    );
    assert_eq!(
        attempt.token(TokenType::OAuthRefreshToken).as_deref(),
        Some("ac-refresh-token-success")
    );
}

fn dpop_proof_jwk(request: &wiremock::Request) -> serde_json::Value {
    let proof = request
        .headers
        .get("DPoP")
        .unwrap_or_else(|| panic!("DPoP header on {}", request.url.path()))
        .to_str()
        .expect("DPoP header is ASCII");
    let header = proof.split('.').next().expect("proof header segment");
    let header = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(header)
        .expect("base64url proof header");
    serde_json::from_slice::<serde_json::Value>(&header).expect("proof header JSON")["jwk"].clone()
}

#[tokio::test]
async fn bound_session_keeps_the_oauth_proof_key_of_an_authorization_code_login() {
    let server = MockServer::start().await;
    oauth::idp_token_endpoint_success_authorization_code()
        .mount(&server)
        .await;
    oauth::snowflake_login_success_oauth_dpop_bound("ac-access-token-success")
        .mount(&server)
        .await;
    mocks::query::mount_single_statement_response(&server, 1).await;

    let user = unique_user("oauth_ac_bound_session");
    let token_url = format!("{}/oauth/token-request", server.uri());
    let uri = Url::parse(&server.uri()).expect("mock uri");
    let mut options: HashMap<String, Setting> = [
        (param_names::ACCOUNT, "testaccount"),
        (param_names::HOST, uri.host_str().expect("mock host")),
        (param_names::PROTOCOL, "http"),
        (param_names::SERVER_URL, server.uri().as_str()),
        (param_names::AUTHENTICATION_TIMEOUT, "15"),
        (param_names::AUTHENTICATOR, "OAUTH_AUTHORIZATION_CODE"),
        (param_names::OAUTH_CLIENT_ID, "test-oauth-client-id"),
        (param_names::OAUTH_CLIENT_SECRET, "test-oauth-client-secret"),
        (
            param_names::OAUTH_AUTHORIZATION_URL,
            "https://idp.snowflake.com/oauth/authorize",
        ),
        (param_names::OAUTH_TOKEN_REQUEST_URL, token_url.as_str()),
        (param_names::USER, user.as_str()),
        (param_names::OAUTH_SCOPE, "session:role:test_role"),
        (param_names::CLIENT_STORE_TEMPORARY_CREDENTIAL, "false"),
        (param_names::OAUTH_ENABLE_DPOP, "true"),
        (param_names::ENABLE_DPOP_BOUND_SESSION, "true"),
    ]
    .into_iter()
    .map(|(k, v)| (k.into(), Setting::String(v.to_string())))
    .collect();
    options.insert(
        param_names::PORT.into(),
        Setting::Int(i64::from(uri.port().expect("mock port"))),
    );

    let opener = opener_recording(Arc::new(Mutex::new(None)), |url| {
        let parsed = Url::parse(url).expect("authorize url");
        let query = |name: &str| {
            parsed
                .query_pairs()
                .find(|(k, _)| k == name)
                .map(|(_, v)| v.into_owned())
        };
        let redirect = query("redirect_uri").expect("redirect_uri");
        let state = query("state").unwrap_or_default();
        std::thread::spawn(move || {
            let mut loopback = Url::parse(&redirect).expect("redirect url");
            loopback.set_query(Some(&format!("code=test-code&state={state}")));
            get_loopback(&loopback).expect("oauth loopback");
        });
    });

    let ds = DatabaseDriverV1::new();
    let db = ds.database_new();
    ds.database_init(db).expect("database init");
    let conn = ds.connection_new();
    ds.connection_set_options(conn, options, false, None)
        .await
        .expect("set options");
    ds.connection_set_browser_opener(conn, opener)
        .await
        .expect("set opener");
    ds.connection_init(None, conn, db)
        .await
        .expect("bound authorization-code login should succeed");
    let stmt = ds.statement_new(conn).expect("statement");
    ds.statement_set_sql_query(stmt, "SELECT 1".to_string())
        .await
        .expect("set query");
    ds.statement_execute_query(None, stmt, None, None, None, None)
        .await
        .expect("query on the bound session");
    let _ = ds.statement_release(stmt);
    let _ = ds.connection_release(conn);

    let requests = server.received_requests().await.expect("recorded requests");
    let jwk_of = |path: &str| {
        let request = requests
            .iter()
            .find(|r| r.url.path().starts_with(path))
            .unwrap_or_else(|| panic!("no request to {path}"));
        dpop_proof_jwk(request)
    };
    let oauth_key = jwk_of("/oauth/token-request");
    assert_eq!(jwk_of("/session/v1/login-request"), oauth_key);
    assert_eq!(jwk_of("/queries/v1/query-request"), oauth_key);
}

async fn count_login_requests_http(server: &MockServer) -> usize {
    server
        .received_requests()
        .await
        .expect("recorded requests")
        .iter()
        .filter(|r| r.url.path() == "/session/v1/login-request" && r.method.as_str() == "POST")
        .count()
}

async fn count_token_requests_http(server: &MockServer) -> usize {
    server
        .received_requests()
        .await
        .expect("recorded requests")
        .iter()
        .filter(|r| r.url.path() == "/oauth/token-request" && r.method.as_str() == "POST")
        .count()
}

// =============================================================================
// Authorization Code — single-use refresh tokens
// =============================================================================

#[test]
fn should_omit_single_use_refresh_flag_from_refresh_grant_body() {
    // Given the AC fixture has `oauth_enable_single_use_refresh_tokens=true`
    // configured, only a refresh token is cached, and the IdP refresh +
    // Snowflake login mocks are mounted
    let user = unique_user("oauth_ac_single_use_rt");
    let fixture = OAuthTestFixture::with_authorization_code(&user);
    fixture.set_oauth_options(&[(param_names::OAUTH_ENABLE_SINGLE_USE_REFRESH_TOKENS, "true")]);
    fixture.seed_refresh_token("ac-cached-refresh-token");
    fixture
        .mock
        .mount(oauth::idp_token_endpoint_success_refresh());
    fixture.mock.mount(oauth::snowflake_login_success_oauth(
        "ac-access-token-refreshed",
    ));

    // When Trying to Connect
    let result = fixture.connect();

    // Then Login succeeds and the refresh-grant body did NOT carry the
    // single-use flag (the flag is only meaningful on the AC token
    // exchange — `authorization_code.rs` adds it to that grant only,
    // single-use flag is only meaningful on the AC token exchange).
    OAuthTestFixture::assert_success(result, "single-use refresh grant to succeed");
    let bodies = token_endpoint_bodies(&fixture.mock);
    assert_eq!(bodies.len(), 1, "expected exactly one IdP token request");
    assert!(
        bodies[0].contains("grant_type=refresh_token"),
        "refresh grant must carry grant_type=refresh_token, got: {body}",
        body = bodies[0]
    );
    assert!(
        !bodies[0].contains("enable_single_use_refresh_tokens"),
        "refresh grant must NOT include the single-use flag, got: {body}",
        body = bodies[0]
    );
}

// =============================================================================
// Authorization Code — IdP error responses
// =============================================================================

#[test]
#[cfg_attr(
    target_os = "windows",
    ignore = "Flaky on Windows x86, improved diagnostics added - keyring_cache.remove_token needs further investigation within SNOW-3552507"
)]
// TODO: SNOW-3552507
fn should_evict_refresh_token_when_idp_returns_invalid_grant() {
    // Given a refresh token is cached, the IdP refuses with
    // `invalid_grant`, and the AC `authentication_timeout` is short
    // enough to surface BrowserTimeout fast when the flow falls
    // through to the interactive leg.
    let user = unique_user("oauth_ac_invalid_grant");
    let fixture = OAuthTestFixture::with_authorization_code(&user);
    fixture.set_oauth_options(&[(param_names::AUTHENTICATION_TIMEOUT, "1")]);
    fixture.seed_refresh_token("ac-cached-refresh-token");
    fixture
        .mock
        .mount(oauth::idp_token_endpoint_refresh_failed());

    // When Trying to Connect
    let result = fixture.connect();

    // Then Connection fails (interactive leg times out without a
    // browser) and the refresh token is evicted from the cache. Per
    // `authorization_code.rs`, an IdP refresh-exchange failure evicts
    // the cached refresh token before falling through to the
    // interactive leg (evicts RT, then falls back to full flow).
    OAuthTestFixture::assert_error(
        result,
        &[
            "BrowserTimeout",
            "OAuthFlow",
            "OAuth",
            "timed out",
            "timeout",
        ],
        "AC interactive leg to time out after refresh failure",
    );
    let stored_rt = fixture.cached_refresh_token();
    assert!(
        stored_rt.is_none(),
        "refresh token must be evicted after invalid_grant; cache still holds {stored_rt:?}"
    );
}

// =============================================================================
// Client Credentials — happy path + error paths
// =============================================================================

#[test]
fn should_login_with_client_credentials_using_external_idp() {
    // Given the CC fixture is wired with mock IdP token endpoint and
    // Snowflake login mocks
    let user = unique_user("oauth_cc_ok");
    let fixture = OAuthTestFixture::with_client_credentials(&user);
    fixture
        .mock
        .mount(oauth::idp_token_endpoint_success_client_credentials());
    fixture.mock.mount(oauth::snowflake_login_success_oauth(
        "cc-access-token-success",
    ));

    // When Trying to Connect
    let result = fixture.connect();

    // Then Login is successful and CC tokens are NOT cached
    // (CC is stateless by design — tokens are never cached).
    OAuthTestFixture::assert_success(result, "CC happy path to succeed");
    let login_request = fixture
        .mock
        .received_requests()
        .into_iter()
        .find(|request| request.url.path() == "/session/v1/login-request")
        .expect("Snowflake login request");
    let login_body: serde_json::Value =
        serde_json::from_slice(&login_request.body).expect("valid Snowflake login request JSON");
    assert_eq!(login_body["data"]["OAUTH_TYPE"], "OAUTH_CLIENT_CREDENTIALS");
    assert!(
        fixture.cached_access_token().is_none(),
        "CC must not cache access tokens"
    );
    assert!(
        fixture.cached_refresh_token().is_none(),
        "CC must not cache refresh tokens"
    );
}

#[test]
fn should_not_short_circuit_client_credentials_from_cached_access_token() {
    // Given a Client Credentials fixture and an access token already present
    // in the OS cache for the same IdP URL and user
    let user = unique_user("oauth_cc_ignore_cache");
    let fixture = OAuthTestFixture::with_client_credentials(&user);
    fixture.seed_access_token("preseeded-access-token");
    fixture
        .mock
        .mount(oauth::idp_token_endpoint_success_client_credentials());
    fixture.mock.mount(oauth::snowflake_login_success_oauth(
        "cc-access-token-success",
    ));

    // When Trying to Connect
    let result = fixture.connect();

    // Then Login succeeds, the IdP token endpoint was hit anyway, and the
    // pre-seeded cache entry was left untouched (CC is stateless by design).
    OAuthTestFixture::assert_success(result, "CC connect to succeed");
    assert_eq!(
        count_token_endpoint_requests(&fixture.mock),
        1,
        "CC must fetch a fresh token from the IdP even when an OAuth access token is already cached"
    );
    assert_eq!(
        fixture.cached_access_token().as_deref(),
        Some("preseeded-access-token"),
        "CC must not overwrite the OS token cache"
    );
}

#[test]
fn should_fail_client_credentials_when_idp_returns_500() {
    // Given the CC fixture is wired with an IdP that returns server_error
    let user = unique_user("oauth_cc_500");
    let fixture = OAuthTestFixture::with_client_credentials(&user);
    fixture
        .client
        .set_connection_option_int(param_names::RETRY_MAX_ATTEMPTS, 1);
    fixture.mock.mount(oauth::idp_token_endpoint_server_error());

    // When Trying to Connect
    let result = fixture.connect();

    // Then Connection fails with an OAuth server_error and
    // the cache is untouched (CC never writes to it)
    OAuthTestFixture::assert_error(result, &["server_error"], "CC IdP server_error");
    assert!(
        fixture.cached_access_token().is_none(),
        "CC IdP failure must not have written anything to the cache"
    );
}

#[test]
fn should_fail_client_credentials_when_idp_returns_invalid_scope() {
    // Given the CC fixture is wired with an IdP that returns
    // `invalid_scope`
    let user = unique_user("oauth_cc_invalid_scope");
    let fixture = OAuthTestFixture::with_client_credentials(&user);
    fixture
        .mock
        .mount(oauth::idp_token_endpoint_invalid_scope());

    // When Trying to Connect
    let result = fixture.connect();

    // Then Connection fails with a redacted IdP-error message that
    // names the OAuth error code but never echoes the client secret
    // (redacted IdP error; client secret must never leak). The error class is `OAuthFlow → IdpError`.
    let err = result.expect_err("CC invalid_scope must fail");
    assert!(
        err.contains("invalid_scope"),
        "expected IdP error message, got: {err}"
    );
    assert!(
        !err.contains("test-oauth-client-secret"),
        "client secret must never appear in an OAuth error: {err}"
    );
}

#[test]
fn should_fail_client_credentials_when_idp_response_is_missing_access_token() {
    // Given the CC fixture is wired with an IdP that returns 200 but no
    // `access_token`
    let user = unique_user("oauth_cc_missing_at");
    let fixture = OAuthTestFixture::with_client_credentials(&user);
    fixture
        .mock
        .mount(oauth::idp_token_endpoint_missing_access_token());

    // When Trying to Connect
    let result = fixture.connect();

    // Then Connection fails with `MissingAccessToken` (
    // empty access tokens are treated as missing to avoid forwarding
    // a useless Bearer token to GS).
    OAuthTestFixture::assert_error(
        result,
        &["OAuth token response did not include an access_token"],
        "CC missing access_token error",
    );
}

// =============================================================================
// Cache key isolation — multi-account and multi-role no cross-eviction
// =============================================================================

#[test]
#[cfg_attr(
    target_os = "windows",
    ignore = "Flaky on Windows x86, improved diagnostics added - keyring_cache.remove_token needs further investigation within SNOW-3552507"
)]
// TODO: SNOW-3552507
fn should_not_cross_evict_access_token_for_different_snowflake_account_sharing_idp() {
    // Given two Snowflake accounts share one IdP (same IdP URL, different
    // Snowflake URLs) and both have access tokens cached, evicting account1's
    // token via a 390303 error must leave account2's token untouched.
    let user = unique_user("oauth_ac_multi_acct");
    let stale_at = "stale-at-acct1";
    let other_at = "at-for-other-account";

    let fixture = OAuthTestFixture::with_authorization_code(&user);
    // Seed AT + RT for the fixture's account (account1)
    fixture.seed_access_token(stale_at);
    fixture.seed_refresh_token("rt-acct1");

    // Manually seed an AT for "account2" — same IdP URL, different Snowflake host.
    // The build_cache_key hash will differ because `snowflake` differs, so both
    // entries live under distinct keys in the OS keystore.
    let other_account_key = CacheKey {
        token_type: TokenType::OAuthAccessToken,
        idp: fixture.idp_url.clone(),
        snowflake: "OTHER-ACCOUNT.SNOWFLAKECOMPUTING.COM".to_string(),
        username: normalize_identifier(&user),
        role: normalize_identifier("test_role"),
    };
    fixture
        .cache
        .add_token(&other_account_key, other_at)
        .expect("seed account2 access token");
    // OAuthTestFixture::Drop only evicts keys under the fixture's own
    // snowflake_url, so this cross-account entry must be cleaned up
    // unconditionally — a panic in the assertions below would otherwise strand
    // it in the OS keyring.
    defer! {
        let _ = fixture.cache.remove_token(&other_account_key);
    }

    // Mount 390303 → refresh for account1
    fixture
        .mock
        .mount(oauth::snowflake_login_oauth_then_success("390303"));
    fixture
        .mock
        .mount(oauth::idp_token_endpoint_success_refresh());

    // When Trying to Connect as account1 (triggers eviction + refresh)
    let result = fixture.connect();

    // Then Login for account1 eventually succeeds
    OAuthTestFixture::assert_success(result, "AC 390303 retry to succeed");

    // And account1's stale AT was evicted
    let acct1_at = fixture.cached_access_token();
    assert_ne!(
        acct1_at.as_deref(),
        Some(stale_at),
        "stale AT for account1 must be evicted after 390303"
    );

    // And account2's AT is completely unaffected
    let acct2_at = fixture
        .cache
        .get_token(&other_account_key)
        .expect("get_token must not fail");
    assert_eq!(
        acct2_at.as_deref(),
        Some(other_at),
        "AT for the other account must not be cross-evicted"
    );
}

#[test]
#[cfg_attr(
    target_os = "windows",
    ignore = "Flaky on Windows x86, improved diagnostics added - keyring_cache.remove_token needs further investigation within SNOW-3552507"
)]
// TODO: SNOW-3552507
fn should_not_cross_evict_access_token_for_different_role() {
    // Given one Snowflake account has two roles each with a cached access token,
    // evicting role A's token via a 390303 error must leave role B's token untouched.
    let user = unique_user("oauth_ac_multi_role");
    let stale_at = "stale-at-test-role";
    let other_role_at = "at-for-analyst-role";

    let fixture = OAuthTestFixture::with_authorization_code(&user);
    // Seed AT + RT for the fixture's default role (test_role)
    fixture.seed_access_token(stale_at);
    fixture.seed_refresh_token("rt-test-role");

    // Manually seed an AT for a different role on the same account.
    // The build_cache_key hash will differ because `role` differs.
    let other_role_key = CacheKey {
        token_type: TokenType::OAuthAccessToken,
        idp: fixture.idp_url.clone(),
        snowflake: fixture.snowflake_url.clone(),
        username: normalize_identifier(&user),
        role: normalize_identifier("ANALYST_ROLE"),
    };
    fixture
        .cache
        .add_token(&other_role_key, other_role_at)
        .expect("seed analyst_role access token");
    // OAuthTestFixture::Drop only evicts keys under the fixture's default role,
    // so this second-role entry must be cleaned up unconditionally — a panic in
    // the assertions below would otherwise strand it in the OS keyring.
    defer! {
        let _ = fixture.cache.remove_token(&other_role_key);
    }

    // Mount 390303 → refresh for test_role
    fixture
        .mock
        .mount(oauth::snowflake_login_oauth_then_success("390303"));
    fixture
        .mock
        .mount(oauth::idp_token_endpoint_success_refresh());

    // When Trying to Connect (role=test_role triggers eviction + refresh)
    let result = fixture.connect();

    // Then Login for test_role eventually succeeds
    OAuthTestFixture::assert_success(result, "AC 390303 retry to succeed");

    // And test_role's stale AT was evicted
    let test_role_at = fixture.cached_access_token();
    assert_ne!(
        test_role_at.as_deref(),
        Some(stale_at),
        "stale AT for test_role must be evicted after 390303"
    );

    // And ANALYST_ROLE's AT is completely unaffected
    let analyst_at = fixture
        .cache
        .get_token(&other_role_key)
        .expect("get_token must not fail");
    assert_eq!(
        analyst_at.as_deref(),
        Some(other_role_at),
        "AT for the other role must not be cross-evicted"
    );
}
