//! End-to-end OAuth tests against a real Snowflake account / IdP.
//!
//! These tests are feature-gated behind `auth_oauth_e2e` (the entire
//! module is `#[cfg(feature = "auth_oauth_e2e")] mod oauth;` in
//! `tests/e2e/authentication/mod.rs`) and `#[ignore]`d so they do not
//! run in CI by default — most need real OAuth client credentials and
//! at least one needs a live browser leg. They mirror the `vpn_*`
//! gating pattern from `native_okta.rs` and the feature-gating pattern
//! from `user_password_mfa.rs`, so a developer can opt in selectively.
//!
//! ## How to run
//!
//! ```bash
//! # 1. Make sure your parameters.json has the OAuth fields (see below).
//! export PARAMETER_PATH=/path/to/parameters.json
//!
//! # 2. Run all OAuth E2E tests (the `oauth_` prefix targets just this
//! #    module):
//! cargo test --package sf_core --features auth_oauth_e2e --release \
//!     --test e2e_tests -- --ignored oauth_
//!
//! # 3. Or pick a single test:
//! cargo test --package sf_core --features auth_oauth_e2e --release \
//!     --test e2e_tests -- --ignored \
//!     oauth_should_authenticate_with_pre_acquired_access_token
//! ```
//!
//! ## Required `parameters.json` fields (`testconnection` block)
//!
//! All `SNOWFLAKE_TEST_OAUTH_*` keys are optional; tests that need a
//! particular field either `expect()` it (hard fail when the parameter
//! is genuinely required) or `eprintln!` and early-return when the
//! parameter is only sometimes available (e.g. the CC-flow token URL,
//! which requires an external IdP). The cross-driver parameter names
//! follow JDBC `SFSessionProperty.OAUTH_*` conventions:
//!
//! | parameters.json key                           | drives                                       |
//! |-----------------------------------------------|----------------------------------------------|
//! | `SNOWFLAKE_TEST_OAUTH_CLIENT_ID`              | AC + CC: OAuth client id (required for both) |
//! | `SNOWFLAKE_TEST_OAUTH_CLIENT_SECRET`          | AC + CC: OAuth client secret                 |
//! | `SNOWFLAKE_TEST_OAUTH_AUTHORIZATION_URL`      | AC: IdP authorization endpoint (optional;    |
//! |                                               | defaults to `https://{host}/oauth/authorize`)|
//! | `SNOWFLAKE_TEST_OAUTH_TOKEN_REQUEST_URL`      | AC (optional) + CC (required): IdP token URL |
//! | `SNOWFLAKE_TEST_OAUTH_REDIRECT_URI`           | AC: loopback redirect URI (optional)         |
//! | `SNOWFLAKE_TEST_OAUTH_SCOPE`                  | AC + CC: requested OAuth scope (optional)    |
//! | `SNOWFLAKE_TEST_OAUTH_ACCESS_TOKEN`           | legacy `AUTHENTICATOR=OAUTH` flow            |
//! | `SNOWFLAKE_TEST_OKTA_OAUTH_EXTERNAL_CLIENT_ID` / `CLIENT_SECRET` / `SNOWFLAKE_TEST_OKTA_OAUTH_TOKEN_URL` | Okta authorization-code client. Ignored until SNOW-4397810. |
//! | `SNOWFLAKE_AUTH_TEST_EXTERNAL_OAUTH_OKTA_REDIRECT_URI` / `AUTH_URL` | Okta redirect URI and authorize URL. Ignored until SNOW-4397810. |
//! | `SNOWFLAKE_AUTH_TEST_INTERNAL_OAUTH_SNOWFLAKE_WILDCARDS_CLIENT_ID` / `CLIENT_SECRET` | Wildcard Snowflake client, no redirect URI. Ignored until SNOW-4397810. |

use crate::common::snowflake_test_client::SnowflakeTestClient;
use sf_core::config::param_names;
use sf_core::token_cache::{
    CacheKey, KeyringTokenCache, TokenCache, TokenType, normalize_identifier, normalize_url,
};

// =============================================================================
// Legacy `AUTHENTICATOR=OAUTH` (pre-acquired access token)
// =============================================================================

#[test]
#[ignore = "OAuth E2E: requires SNOWFLAKE_TEST_OAUTH_ACCESS_TOKEN (run with --features auth_oauth_e2e)"]
fn oauth_should_authenticate_with_pre_acquired_access_token() {
    // Given Authentication is set to legacy OAUTH and a pre-acquired
    //       OAuth access token is supplied via `token=`
    let client = SnowflakeTestClient::with_default_params();
    let access_token = client
        .parameters
        .oauth_access_token
        .clone()
        .expect("SNOWFLAKE_TEST_OAUTH_ACCESS_TOKEN must be set for legacy OAUTH E2E test");

    set_legacy_oauth(&client);
    set_oauth_token(&client, &access_token);

    // When Trying to Connect
    let result = client.connect();

    // Then Login is successful and a simple query can be executed
    client.verify_simple_query(result);
}

#[test]
#[ignore = "OAuth E2E: legacy OAUTH negative path (run with --features auth_oauth_e2e)"]
fn oauth_should_fail_legacy_authentication_with_invalid_token() {
    // Given Authentication is set to legacy OAUTH and an invalid
    //       OAuth access token is supplied
    let client = SnowflakeTestClient::with_default_params();
    set_legacy_oauth(&client);
    set_oauth_token(&client, "invalid_oauth_token_12345");

    // When Trying to Connect
    let result = client.connect();

    // Then Connection fails with an authentication / login error
    client.assert_login_error(result);
}

// =============================================================================
// OAuth Authorization Code (AC) flow
// =============================================================================

#[test]
#[ignore = "OAuth E2E: AC flow needs a real browser leg unless an OAuth access token is already cached in the keyring (run with --features auth_oauth_e2e)"]
fn oauth_should_authenticate_using_authorization_code_flow() {
    // Given Authentication is set to OAUTH_AUTHORIZATION_CODE with a valid client id / secret
    let client = SnowflakeTestClient::with_default_params();
    let client_id = client
        .parameters
        .oauth_client_id
        .clone()
        .expect("SNOWFLAKE_TEST_OAUTH_CLIENT_ID must be set for OAuth AC E2E test");
    let client_secret = client
        .parameters
        .oauth_client_secret
        .clone()
        .expect("SNOWFLAKE_TEST_OAUTH_CLIENT_SECRET must be set for OAuth AC E2E test");

    set_authorization_code(&client);
    client.set_connection_option(param_names::OAUTH_CLIENT_ID, &client_id);
    client.set_connection_option(param_names::OAUTH_CLIENT_SECRET, &client_secret);
    set_optional_oauth_endpoints(&client);
    client.set_connection_option_bool(param_names::CLIENT_STORE_TEMPORARY_CREDENTIAL, true);

    // When Trying to Connect (this will spawn the local-loopback HTTP
    // listener and `xdg-open`/`open`/`ShellExecute` the IdP login URL
    // unless a previously cached access token short-circuits the leg)
    let result = client.connect();

    // Then Login is successful and a simple query can be executed
    client.verify_simple_query(result);
}

#[test]
#[ignore = "TODO(SNOW-4397810): skip until parameters_preprod has the Okta redirect URI and authorize URL"]
fn should_authenticate_using_authorization_code_with_an_okta_idp() {
    // Given Authentication is set to OAUTH_AUTHORIZATION_CODE with the external Okta client id, secret, redirect URI, authorization URL, and token URL
    let client = SnowflakeTestClient::with_default_params();
    let client_id = client
        .parameters
        .okta_oauth_external_client_id
        .clone()
        .expect("SNOWFLAKE_TEST_OKTA_OAUTH_EXTERNAL_CLIENT_ID must be set");
    let client_secret = client
        .parameters
        .okta_oauth_external_client_secret
        .clone()
        .expect("SNOWFLAKE_TEST_OKTA_OAUTH_EXTERNAL_CLIENT_SECRET must be set");
    let redirect_uri = client
        .parameters
        .external_oauth_okta_redirect_uri
        .clone()
        .expect("SNOWFLAKE_AUTH_TEST_EXTERNAL_OAUTH_OKTA_REDIRECT_URI must be set");
    let authorization_url = client
        .parameters
        .external_oauth_okta_auth_url
        .clone()
        .expect("SNOWFLAKE_AUTH_TEST_EXTERNAL_OAUTH_OKTA_AUTH_URL must be set");
    let token_url = client
        .parameters
        .okta_oauth_token_url
        .clone()
        .expect("SNOWFLAKE_TEST_OKTA_OAUTH_TOKEN_URL must be set");
    let user = client
        .parameters
        .okta_user
        .clone()
        .expect("SNOWFLAKE_TEST_OKTA_USER must be set");

    set_authorization_code(&client);
    client.set_connection_option(param_names::USER, &user);
    client.set_connection_option(param_names::OAUTH_CLIENT_ID, &client_id);
    client.set_connection_option(param_names::OAUTH_CLIENT_SECRET, &client_secret);
    client.set_connection_option(param_names::OAUTH_REDIRECT_URI, &redirect_uri);
    client.set_connection_option(param_names::OAUTH_AUTHORIZATION_URL, &authorization_url);
    client.set_connection_option(param_names::OAUTH_TOKEN_REQUEST_URL, &token_url);
    client.set_connection_option_bool(param_names::CLIENT_STORE_TEMPORARY_CREDENTIAL, false);

    // When Trying to Connect through the Okta browser scenario
    let result = client.connect();

    // Then Login is successful and a simple query can be executed
    client.verify_simple_query(result);
}

#[test]
#[ignore = "TODO(SNOW-4397810): skip until parameters_preprod has the wildcard Snowflake client id and secret"]
fn should_authenticate_using_authorization_code_with_the_wildcard_snowflake_client_and_no_redirect_uri()
 {
    // Given Authentication is set to OAUTH_AUTHORIZATION_CODE with the wildcard Snowflake client id and secret and no oauth redirect URI
    let client = SnowflakeTestClient::with_default_params();
    let client_id = client
        .parameters
        .internal_oauth_snowflake_wildcards_client_id
        .clone()
        .expect("SNOWFLAKE_AUTH_TEST_INTERNAL_OAUTH_SNOWFLAKE_WILDCARDS_CLIENT_ID must be set");
    let client_secret = client
        .parameters
        .internal_oauth_snowflake_wildcards_client_secret
        .clone()
        .expect("SNOWFLAKE_AUTH_TEST_INTERNAL_OAUTH_SNOWFLAKE_WILDCARDS_CLIENT_SECRET must be set");

    set_authorization_code(&client);
    client.set_connection_option(param_names::OAUTH_CLIENT_ID, &client_id);
    client.set_connection_option(param_names::OAUTH_CLIENT_SECRET, &client_secret);
    client.set_connection_option_bool(param_names::CLIENT_STORE_TEMPORARY_CREDENTIAL, false);

    // When Trying to Connect through the Snowflake browser scenario
    let result = client.connect();

    // Then Login is successful and a simple query can be executed
    client.verify_simple_query(result);
}

#[test]
#[ignore = "OAuth E2E: AC short-circuit via cached access token (run with --features auth_oauth_e2e)"]
fn oauth_should_short_circuit_authorization_code_flow_with_cached_access_token() {
    // Given Authentication is set to OAUTH_AUTHORIZATION_CODE and a
    //       valid OAuth access token is pre-seeded in the OS keyring
    //       under the (host, user, OAUTH_ACCESS_TOKEN) cache key. The
    //       host is derived from `oauth_token_request_url` — falling
    //       back to the Snowflake server URL — exactly like
    //       `host_from_token_url` in production code (prefers IdP token URL host, falls back to Snowflake host).
    let client = SnowflakeTestClient::with_default_params();
    let client_id = client
        .parameters
        .oauth_client_id
        .clone()
        .expect("SNOWFLAKE_TEST_OAUTH_CLIENT_ID must be set for OAuth AC short-circuit test");
    let client_secret =
        client.parameters.oauth_client_secret.clone().expect(
            "SNOWFLAKE_TEST_OAUTH_CLIENT_SECRET must be set for OAuth AC short-circuit test",
        );
    let access_token =
        client.parameters.oauth_access_token.clone().expect(
            "SNOWFLAKE_TEST_OAUTH_ACCESS_TOKEN must be set for OAuth AC short-circuit test",
        );
    let user = client
        .parameters
        .user
        .clone()
        .expect("SNOWFLAKE_TEST_USER must be set for OAuth AC short-circuit test");
    let token_url = client.parameters.oauth_token_request_url.clone();
    let server_url = client
        .parameters
        .get_server_url()
        .expect("expected a configured server URL");

    // Build the CacheKey the same way the production AC flow does: normalize
    // the IdP token-endpoint URL (falling back to the Snowflake server URL when
    // no token URL is configured) and the Snowflake server URL.
    let idp_url = token_url.as_deref().unwrap_or(server_url.as_str());
    let cache_key = CacheKey {
        token_type: TokenType::OAuthAccessToken,
        idp: normalize_url(idp_url),
        snowflake: normalize_url(&server_url),
        username: normalize_identifier(&user),
        role: normalize_identifier(client.parameters.role.as_deref().unwrap_or("")),
    };

    // Pre-seed the OAuth access token so the AC flow skips the
    // browser leg entirely (mirroring the wiremock-driven
    // short-circuit test in `tests/integration/authentication/oauth.rs`
    // and the keyring-based pattern from
    // `tests/integration/authentication/user_password_mfa_token_cache.rs`).
    let cache = KeyringTokenCache::new().expect("keyring token cache should be available");
    cache
        .add_token(&cache_key, &access_token)
        .expect("seed OAuth access token");

    set_authorization_code(&client);
    client.set_connection_option(param_names::OAUTH_CLIENT_ID, &client_id);
    client.set_connection_option(param_names::OAUTH_CLIENT_SECRET, &client_secret);
    set_optional_oauth_endpoints(&client);
    client.set_connection_option_bool(param_names::CLIENT_STORE_TEMPORARY_CREDENTIAL, true);

    // When Trying to Connect — should NOT spawn a browser; the
    // pre-seeded access token must satisfy the AC short-circuit.
    let result = client.connect();

    // Then Login is successful and a simple query can be executed
    client.verify_simple_query(result);

    // Cleanup: remove the cache entries we seeded so the keyring
    // doesn't accumulate test artefacts even if the test panicked
    // earlier (best-effort; we ignore errors).
    let _ = cache.remove_token(&cache_key);
    let _ = cache.remove_token(&CacheKey {
        token_type: TokenType::OAuthRefreshToken,
        ..cache_key
    });
}

// =============================================================================
// OAuth Client Credentials (CC) flow
// =============================================================================

#[test]
#[ignore = "OAuth E2E: AC token caching needs a real browser leg for the first connection (run with --features auth_oauth_e2e)"]
fn oauth_should_reuse_cached_access_token_without_browser_interaction() {
    // Given Authentication is set to OAUTH_AUTHORIZATION_CODE with
    //       client_store_temporary_credential=true and a token has been
    //       cached from a previous browser authentication
    let client = SnowflakeTestClient::with_default_params();
    let client_id =
        client.parameters.oauth_client_id.clone().expect(
            "SNOWFLAKE_TEST_OAUTH_CLIENT_ID must be set for OAuth AC token caching E2E test",
        );
    let client_secret = client.parameters.oauth_client_secret.clone().expect(
        "SNOWFLAKE_TEST_OAUTH_CLIENT_SECRET must be set for OAuth AC token caching E2E test",
    );

    set_authorization_code(&client);
    client.set_connection_option(param_names::OAUTH_CLIENT_ID, &client_id);
    client.set_connection_option(param_names::OAUTH_CLIENT_SECRET, &client_secret);
    set_optional_oauth_endpoints(&client);
    client.set_connection_option_bool(param_names::CLIENT_STORE_TEMPORARY_CREDENTIAL, true);

    // First connection: full browser leg that populates the token cache.
    let result = client.connect();
    client.verify_simple_query(result);

    // When Trying to Connect without browser interaction
    let result = client.connect();

    // Then Login is successful and a simple query can be executed
    client.verify_simple_query(result);
}

#[test]
#[ignore = "OAuth E2E: CC flow requires an external IdP and a configured oauth_token_request_url (run with --features auth_oauth_e2e)"]
fn oauth_should_authenticate_using_client_credentials_flow() {
    // Given Authentication is set to OAUTH_CLIENT_CREDENTIALS with a
    //       valid client id / secret and an external IdP token URL.
    //       Snowflake's GS does not mint CC tokens, so
    //       `oauth_token_request_url` is required up-front.
    let client = SnowflakeTestClient::with_default_params();
    let client_id = client
        .parameters
        .oauth_client_id
        .clone()
        .expect("SNOWFLAKE_TEST_OAUTH_CLIENT_ID must be set for OAuth CC E2E test");
    let client_secret = client
        .parameters
        .oauth_client_secret
        .clone()
        .expect("SNOWFLAKE_TEST_OAUTH_CLIENT_SECRET must be set for OAuth CC E2E test");
    let Some(token_url) = client.parameters.oauth_token_request_url.clone() else {
        eprintln!(
            "Skipping oauth_should_authenticate_using_client_credentials_flow: \
             SNOWFLAKE_TEST_OAUTH_TOKEN_REQUEST_URL is not configured (CC requires an external IdP)"
        );
        return;
    };

    set_client_credentials(&client);
    client.set_connection_option(param_names::OAUTH_CLIENT_ID, &client_id);
    client.set_connection_option(param_names::OAUTH_CLIENT_SECRET, &client_secret);
    client.set_connection_option(param_names::OAUTH_TOKEN_REQUEST_URL, &token_url);
    if let Some(scope) = client.parameters.oauth_scope.clone() {
        client.set_connection_option(param_names::OAUTH_SCOPE, &scope);
    }

    // When Trying to Connect
    let result = client.connect();

    // Then Login is successful and a simple query can be executed
    client.verify_simple_query(result);
}

// =============================================================================
// AC flow — bad client secret (IdP-error surface)
// =============================================================================

#[test]
#[ignore = "OAuth E2E: AC negative path with a bad client secret (run with --features auth_oauth_e2e)"]
fn oauth_should_fail_authorization_code_flow_with_bad_client_secret() {
    // Given Authentication is set to OAUTH_AUTHORIZATION_CODE with a valid client id but a
    // deliberately invalid client secret
    let client = SnowflakeTestClient::with_default_params();
    let client_id = client
        .parameters
        .oauth_client_id
        .clone()
        .expect("SNOWFLAKE_TEST_OAUTH_CLIENT_ID must be set for OAuth AC negative E2E test");

    set_authorization_code(&client);
    client.set_connection_option(param_names::OAUTH_CLIENT_ID, &client_id);
    client.set_connection_option(
        param_names::OAUTH_CLIENT_SECRET,
        "invalid_client_secret_12345",
    ); // pragma: allowlist secret
    set_optional_oauth_endpoints(&client);
    client.set_connection_option_bool(param_names::CLIENT_STORE_TEMPORARY_CREDENTIAL, false);

    // When Trying to Connect
    let result = client.connect();

    // Then Connection fails with an authentication / login error
    client.assert_login_error(result);
}

// =============================================================================
// Helpers
// =============================================================================

fn set_legacy_oauth(client: &SnowflakeTestClient) {
    client.set_connection_option(param_names::AUTHENTICATOR, "OAUTH");
}

fn set_authorization_code(client: &SnowflakeTestClient) {
    client.set_connection_option(param_names::AUTHENTICATOR, "OAUTH_AUTHORIZATION_CODE");
}

fn set_client_credentials(client: &SnowflakeTestClient) {
    client.set_connection_option(param_names::AUTHENTICATOR, "OAUTH_CLIENT_CREDENTIALS");
}

fn set_oauth_token(client: &SnowflakeTestClient, token: &str) {
    client.set_connection_option(param_names::TOKEN, token);
}

/// Forward optional AC endpoints (`oauth_authorization_url`,
/// `oauth_token_request_url`, `oauth_redirect_uri`, `oauth_scope`) from
/// `parameters.json`. When the IdP is Snowflake itself the driver
/// derives the authorization / token URLs from the host, so leaving
/// these unset is valid.
fn set_optional_oauth_endpoints(client: &SnowflakeTestClient) {
    if let Some(url) = client.parameters.oauth_authorization_url.clone() {
        client.set_connection_option(param_names::OAUTH_AUTHORIZATION_URL, &url);
    }
    if let Some(url) = client.parameters.oauth_token_request_url.clone() {
        client.set_connection_option(param_names::OAUTH_TOKEN_REQUEST_URL, &url);
    }
    if let Some(uri) = client.parameters.oauth_redirect_uri.clone() {
        client.set_connection_option(param_names::OAUTH_REDIRECT_URI, &uri);
    }
    if let Some(scope) = client.parameters.oauth_scope.clone() {
        client.set_connection_option(param_names::OAUTH_SCOPE, &scope);
    }
}
