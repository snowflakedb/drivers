use crate::common::mocks::mfa;
use crate::common::snowflake_test_client::SnowflakeTestClient;
use crate::common::tls_proxy::MockServerWithTls;
use sf_core::config::{ParamKey, param_names};
use sf_core::token_cache::{
    CacheKey, KeyringTokenCache, TokenCache, TokenType, normalize_identifier, normalize_url,
};

// =============================================================================
// Test Fixture - Reduces boilerplate for MFA token cache integration tests
// =============================================================================

struct MfaTestFixture {
    mock: MockServerWithTls,
    client: SnowflakeTestClient,
}

impl MfaTestFixture {
    fn with_user(user: &str) -> Self {
        let mock = MockServerWithTls::start();

        let client = SnowflakeTestClient::with_int_tests_params(Some(&mock.http_url()));
        client.set_connection_option(param_names::AUTHENTICATOR, "USERNAME_PASSWORD_MFA");
        client.set_connection_option(param_names::USER, user);
        client.set_connection_option(param_names::PASSWORD, "test_password"); // pragma: allowlist secret

        Self { mock, client }
    }

    fn set_option(&self, key: ParamKey, value: &str) -> &Self {
        self.client.set_connection_option(key, value);
        self
    }

    fn connect(&self) -> Result<(), String> {
        self.client.connect()
    }

    fn expecting_success_result(&self, result: Result<(), String>, context: &str) {
        assert!(result.is_ok(), "Expected {context}, got: {result:?}");
    }

    fn expecting_error_result(&self, patterns: &[&str], result: Result<(), String>, context: &str) {
        let error = result.expect_err(&format!("Expected {context} to fail"));
        let matches = patterns.iter().any(|p| error.contains(p));
        assert!(matches, "Expected {context}, got: {error}");
    }
}

// =============================================================================
// Wiremock-based MFA tests - cached MFA token flow
// =============================================================================

#[test]
fn should_authenticate_with_cached_mfa_token_via_wiremock() {
    // Given Wiremock is running and Wiremock has MFA login success mapping with cached token and MFA token is pre-seeded in the token cache
    let user = "mfa_cache_user";
    let fixture = MfaTestFixture::with_user(user);
    fixture.set_option(param_names::CLIENT_STORE_TEMPORARY_CREDENTIAL, "true");
    fixture.mock.mount(mfa::login_success_with_cached_token());

    let cache = KeyringTokenCache::new().expect("token cache should be available");
    let server_url = fixture.mock.http_url();
    let key = CacheKey {
        token_type: TokenType::MfaToken,
        idp: String::new(),
        snowflake: normalize_url(&server_url),
        username: normalize_identifier(user),
        role: String::new(),
    };
    cache
        .add_token(&key, "cached_mfa_token")
        .expect("failed to seed token cache");

    // When Trying to Connect
    let result = fixture.connect();

    // Then Login is successful
    fixture.expecting_success_result(result, "MFA cached token login to succeed");

    let _ = cache.remove_token(&key);
}

#[test]
fn should_peel_appended_totp_before_using_cached_mfa_token() {
    // Given an MFA token is already cached and the caller appended TOTP to
    // the password with passcodeInPassword=true
    let user = "mfa_cache_passcode_in_password_user";
    let fixture = MfaTestFixture::with_user(user);
    fixture.set_option(param_names::CLIENT_STORE_TEMPORARY_CREDENTIAL, "true");
    fixture.set_option(param_names::PASSWORD, "test_password123456"); // pragma: allowlist secret
    fixture.set_option(param_names::PASSCODE_IN_PASSWORD, "true");
    fixture
        .mock
        .mount(mfa::login_success_with_cached_token_and_password());

    let cache = KeyringTokenCache::new().expect("token cache should be available");
    let server_url = fixture.mock.http_url();
    let key = CacheKey {
        token_type: TokenType::MfaToken,
        idp: String::new(),
        snowflake: normalize_url(&server_url),
        username: normalize_identifier(user),
        role: String::new(),
    };
    cache
        .add_token(&key, "cached_mfa_token")
        .expect("failed to seed token cache");

    struct CacheCleanup<'a> {
        cache: &'a KeyringTokenCache,
        key: &'a CacheKey,
    }
    impl Drop for CacheCleanup<'_> {
        fn drop(&mut self) {
            let _ = self.cache.remove_token(self.key);
        }
    }
    let _cleanup = CacheCleanup {
        cache: &cache,
        key: &key,
    };

    // When Trying to Connect
    let result = fixture.connect();

    // Then Login succeeds with the real password (not password+totp) plus the cached token
    fixture.expecting_success_result(
        result,
        "cached MFA login with passcodeInPassword to peel TOTP first",
    );
}

#[test]
fn should_rotate_cached_mfa_token_across_successive_logins() {
    // Given Wiremock is running with three successive MFA login mappings: a
    // fresh (no-cache) DUO push login that seeds the first token, a login
    // using that first token which the server rotates to a second, different
    // token, and a login using that second token which succeeds without
    // rotating further
    let user = "mfa_rotation_user";
    let fixture = MfaTestFixture::with_user(user);
    fixture.set_option(param_names::CLIENT_STORE_TEMPORARY_CREDENTIAL, "true");
    fixture.mock.mount(mfa::login_success_with_mfa_token());
    fixture
        .mock
        .mount(mfa::login_success_with_cached_token_returns_rotated_token(
            "mock_mfa_token_from_server",
            "mock_mfa_token_rotated",
        ));
    fixture
        .mock
        .mount(mfa::login_success_with_cached_token_value(
            "mock_mfa_token_rotated",
        ));

    let cache = KeyringTokenCache::new().expect("token cache should be available");
    let server_url = fixture.mock.http_url();
    let key = CacheKey {
        token_type: TokenType::MfaToken,
        idp: String::new(),
        snowflake: normalize_url(&server_url),
        username: normalize_identifier(user),
        role: String::new(),
    };
    // Ensures remove_token runs even if an assertion panics mid-test, preventing
    // a stale OS-keyring/file entry from affecting subsequent runs on the same machine.
    struct CacheCleanup<'a> {
        cache: &'a KeyringTokenCache,
        key: &'a CacheKey,
    }
    impl Drop for CacheCleanup<'_> {
        fn drop(&mut self) {
            let _ = self.cache.remove_token(self.key);
        }
    }
    let _cleanup = CacheCleanup {
        cache: &cache,
        key: &key,
    };

    // When Connecting for the first time with no cached token
    let result = fixture.connect();
    // Then Login succeeds and the server-issued token is cached
    fixture.expecting_success_result(result, "first MFA login (no cache) to succeed");
    assert_eq!(
        cache.get_token(&key).expect("get_token should not fail"),
        Some("mock_mfa_token_from_server".to_string()),
        "expected the first server-issued MFA token to be cached"
    );

    // When Connecting again as a separate client sharing the same cache key
    let second_client =
        crate::common::snowflake_test_client::SnowflakeTestClient::with_int_tests_params(Some(
            &server_url,
        ));
    second_client.set_connection_option(param_names::AUTHENTICATOR, "USERNAME_PASSWORD_MFA");
    second_client.set_connection_option(param_names::USER, user);
    second_client.set_connection_option(param_names::PASSWORD, "test_password"); // pragma: allowlist secret
    second_client.set_connection_option(param_names::CLIENT_STORE_TEMPORARY_CREDENTIAL, "true");
    let result = second_client.connect();
    // Then Login succeeds by sending the cached token, and the server's
    // rotated token replaces it in the cache - not the stale original
    fixture.expecting_success_result(result, "second MFA login (rotation) to succeed");
    assert_eq!(
        cache.get_token(&key).expect("get_token should not fail"),
        Some("mock_mfa_token_rotated".to_string()),
        "expected the cache to hold the rotated token, not the stale original"
    );

    // When Connecting a third time as another separate client
    let third_client =
        crate::common::snowflake_test_client::SnowflakeTestClient::with_int_tests_params(Some(
            &server_url,
        ));
    third_client.set_connection_option(param_names::AUTHENTICATOR, "USERNAME_PASSWORD_MFA");
    third_client.set_connection_option(param_names::USER, user);
    third_client.set_connection_option(param_names::PASSWORD, "test_password"); // pragma: allowlist secret
    third_client.set_connection_option(param_names::CLIENT_STORE_TEMPORARY_CREDENTIAL, "true");
    let result = third_client.connect();
    // Then Login succeeds - this only matches the mock if the driver sent
    // the ROTATED token from the second login, not the original first token
    fixture.expecting_success_result(
        result,
        "third MFA login using the rotated (not stale) token to succeed",
    );
}

// =============================================================================
// Wiremock-based MFA tests - EXT_AUTHN error codes evict cached MFA token
// =============================================================================

fn assert_ext_authn_error_evicts_cached_mfa_token(
    mount_mock: fn() -> wiremock::Mock,
    code: &str,
    user: &str,
) {
    let fixture = MfaTestFixture::with_user(user);
    fixture.set_option(param_names::CLIENT_STORE_TEMPORARY_CREDENTIAL, "true");
    fixture.mock.mount(mount_mock());
    fixture.mock.mount(mfa::login_failure_duo_push());

    let cache = KeyringTokenCache::new().expect("token cache should be available");
    let server_url = fixture.mock.http_url();
    let key = CacheKey {
        token_type: TokenType::MfaToken,
        idp: String::new(),
        snowflake: normalize_url(&server_url),
        username: normalize_identifier(user),
        role: String::new(),
    };
    cache
        .add_token(&key, "cached_mfa_token")
        .expect("failed to seed token cache");

    let result = fixture.connect();

    fixture.expecting_error_result(
        &["login", "auth", "LoginError", "AuthError", "390100"],
        result,
        &format!("login error after retry for EXT_AUTHN code {code}"),
    );

    let cached = cache.get_token(&key).expect("get_token should not fail");
    assert!(
        cached.is_none(),
        "Expected cached MFA token to be removed after EXT_AUTHN error {code}, but it still exists"
    );
}

#[test]
fn should_evict_cached_mfa_token_on_ext_authn_denied() {
    // Given Wiremock is running with EXT_AUTHN denied mapping and MFA token is pre-seeded in the token cache
    let mount_mock = mfa::login_failure_ext_authn_denied;
    // When Trying to Connect
    let code = "390120";
    // Then Connection fails with login error and Cached MFA token is evicted from the cache
    assert_ext_authn_error_evicts_cached_mfa_token(mount_mock, code, "mfa_evict_denied");
}

#[test]
fn should_evict_cached_mfa_token_on_ext_authn_locked() {
    // Given Wiremock is running with EXT_AUTHN locked mapping and MFA token is pre-seeded in the token cache
    let mount_mock = mfa::login_failure_ext_authn_locked;
    // When Trying to Connect
    let code = "390123";
    // Then Connection fails with login error and Cached MFA token is evicted from the cache
    assert_ext_authn_error_evicts_cached_mfa_token(mount_mock, code, "mfa_evict_locked");
}

#[test]
fn should_evict_cached_mfa_token_on_ext_authn_timeout() {
    // Given Wiremock is running with EXT_AUTHN timeout mapping and MFA token is pre-seeded in the token cache
    let mount_mock = mfa::login_failure_ext_authn_timeout;
    // When Trying to Connect
    let code = "390126";
    // Then Connection fails with login error and Cached MFA token is evicted from the cache
    assert_ext_authn_error_evicts_cached_mfa_token(mount_mock, code, "mfa_evict_timeout");
}

#[test]
fn should_evict_cached_mfa_token_on_ext_authn_invalid() {
    // Given Wiremock is running with EXT_AUTHN invalid mapping and MFA token is pre-seeded in the token cache
    let mount_mock = mfa::login_failure_ext_authn_invalid;
    // When Trying to Connect
    let code = "390127";
    // Then Connection fails with login error and Cached MFA token is evicted from the cache
    assert_ext_authn_error_evicts_cached_mfa_token(mount_mock, code, "mfa_evict_invalid");
}

#[test]
fn should_evict_cached_mfa_token_on_ext_authn_exception() {
    // Given Wiremock is running with EXT_AUTHN exception mapping and MFA token is pre-seeded in the token cache
    let mount_mock = mfa::login_failure_ext_authn_exception;
    // When Trying to Connect
    let code = "390129";
    // Then Connection fails with login error and Cached MFA token is evicted from the cache
    assert_ext_authn_error_evicts_cached_mfa_token(mount_mock, code, "mfa_evict_exception");
}

// =============================================================================
// Wiremock-based MFA tests - EXT_AUTHN retry with DUO push fallback
// =============================================================================

#[test]
fn should_retry_with_duo_push_when_cached_mfa_token_fails_ext_authn() {
    // Given Wiremock is running with EXT_AUTHN denied mapping and DUO push success mapping and MFA token is pre-seeded in the token cache
    let user = "mfa_retry_success";
    let fixture = MfaTestFixture::with_user(user);
    fixture.set_option(param_names::CLIENT_STORE_TEMPORARY_CREDENTIAL, "true");

    fixture.mock.mount(mfa::login_failure_ext_authn_denied());
    fixture.mock.mount(mfa::login_success_with_mfa_token());

    let cache = KeyringTokenCache::new().expect("token cache should be available");
    let server_url = fixture.mock.http_url();
    let key = CacheKey {
        token_type: TokenType::MfaToken,
        idp: String::new(),
        snowflake: normalize_url(&server_url),
        username: normalize_identifier(user),
        role: String::new(),
    };
    cache
        .add_token(&key, "cached_mfa_token")
        .expect("failed to seed token cache");

    // When Trying to Connect
    let result = fixture.connect();

    // Then Login is successful
    fixture.expecting_success_result(result, "MFA login retry via DUO push to succeed");

    let cached = cache.get_token(&key).expect("get_token should not fail");
    assert!(
        cached.is_some(),
        "Expected new MFA token to be cached after successful retry"
    );

    let _ = cache.remove_token(&key);
}

#[test]
fn should_fail_with_retry_error_when_both_cached_token_and_duo_push_fail() {
    // Given Wiremock is running with EXT_AUTHN denied mapping and DUO push failure mapping and MFA token is pre-seeded in the token cache
    let user = "mfa_retry_fail";
    let fixture = MfaTestFixture::with_user(user);
    fixture.set_option(param_names::CLIENT_STORE_TEMPORARY_CREDENTIAL, "true");

    fixture.mock.mount(mfa::login_failure_ext_authn_denied());
    fixture.mock.mount(mfa::login_failure_duo_push());

    let cache = KeyringTokenCache::new().expect("token cache should be available");
    let server_url = fixture.mock.http_url();
    let key = CacheKey {
        token_type: TokenType::MfaToken,
        idp: String::new(),
        snowflake: normalize_url(&server_url),
        username: normalize_identifier(user),
        role: String::new(),
    };
    cache
        .add_token(&key, "cached_mfa_token")
        .expect("failed to seed token cache");

    // When Trying to Connect
    let result = fixture.connect();

    // Then Connection fails with login error
    fixture.expecting_error_result(
        &["login", "auth", "LoginError", "AuthError", "390100"],
        result,
        "login error from retry (not EXT_AUTHN code)",
    );

    let cached = cache.get_token(&key).expect("get_token should not fail");
    assert!(
        cached.is_none(),
        "Expected cached MFA token to be removed after EXT_AUTHN error and failed retry"
    );
}
