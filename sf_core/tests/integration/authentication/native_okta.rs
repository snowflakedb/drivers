use crate::common::mocks::okta;
use crate::common::snowflake_test_client::SnowflakeTestClient;
use crate::common::tls_proxy::MockServerWithTls;
use sf_core::config::{ParamKey, param_names};
use std::io::Write;
use wiremock::matchers::{method, path};
use wiremock::{Mock, ResponseTemplate};

// =============================================================================
// Test Fixture - Reduces boilerplate for Native Okta integration tests
// =============================================================================

struct OktaTestFixture {
    mock: MockServerWithTls,
    client: SnowflakeTestClient,
    _root_pem: tempfile::NamedTempFile,
}

impl OktaTestFixture {
    fn new() -> Self {
        let mock = MockServerWithTls::start();
        let mut root_pem = tempfile::NamedTempFile::new().expect("create Okta root PEM");
        root_pem
            .write_all(mock.cert_pem().as_bytes())
            .expect("write Okta root PEM");

        let client = SnowflakeTestClient::with_int_tests_params(Some(&mock.http_url()));
        client.set_connection_option(param_names::AUTHENTICATOR, &mock.https_url());
        client.set_connection_option(param_names::USER, "test_user");
        client.set_connection_option(param_names::PASSWORD, "test_password");
        client.set_connection_option(
            param_names::CUSTOM_ROOT_STORE_PATH,
            root_pem.path().to_str().expect("Okta root PEM path"),
        );

        Self {
            mock,
            client,
            _root_pem: root_pem,
        }
    }

    /// Mount the full successful Okta authentication flow.
    fn with_successful_okta_flow(self) -> Self {
        self.mock
            .mount(okta::authenticator_request(&self.mock.https_url()));
        self.mock.mount(okta::okta_token_success());
        self.mock
            .mount(okta::okta_sso_success(&self.mock.http_url()));
        self.mock.mount(okta::login_success());
        self
    }

    /// Mount only the Snowflake authenticator-request.
    fn with_authenticator_request(self) -> Self {
        self.mock
            .mount(okta::authenticator_request(&self.mock.https_url()));
        self
    }

    fn set_option(&self, key: ParamKey, value: &str) -> &Self {
        self.client.set_connection_option(key, value);
        self
    }

    fn connect(&self) -> Result<(), String> {
        self.client.connect()
    }

    fn assert_success(result: Result<(), String>, context: &str) {
        assert!(result.is_ok(), "Expected {context}, got: {result:?}");
    }

    fn assert_login_body_has_saml(&self) {
        let html = okta::saml_html(&format!("{}/fed/login", self.mock.http_url()));
        let requests = self.mock.received_requests();
        let login_req = requests
            .iter()
            .find(|request| request.url.path().contains("login-request"))
            .expect("No login-request was captured");
        let body: serde_json::Value =
            serde_json::from_slice(&login_req.body).expect("login-request body is JSON");
        assert_eq!(
            body["data"]["RAW_SAML_RESPONSE"].as_str(),
            Some(html.as_str()),
            "RAW_SAML_RESPONSE must be the HTML the Okta SSO stub returned"
        );
    }

    fn assert_error(result: Result<(), String>, patterns: &[&str], context: &str) {
        let error = result.expect_err(&format!("Expected {context} to fail"));
        let matches = patterns.iter().any(|p| error.contains(p));
        assert!(matches, "Expected {context}, got: {error}");
    }
}

// =============================================================================
// Basic Authentication Flow
// =============================================================================

#[test]
fn should_login_with_native_okta_using_saml_flow() {
    // Given Wiremock is running with Snowflake and Okta mappings
    let fixture = OktaTestFixture::new().with_successful_okta_flow();

    // When Trying to Connect
    let result = fixture.connect();

    // Then Login is successful and the login body carries the HTML the stub returned
    OktaTestFixture::assert_success(result, "Okta login to succeed");
    fixture.assert_login_body_has_saml();
}

#[test_case::test_case("1", "30"; "retry_window_is_shorter")]
#[test_case::test_case("30", "1"; "authentication_timeout_is_shorter")]
fn should_bound_native_okta_discovery_by_the_shorter_budget(
    retry_window: &str,
    authentication_timeout: &str,
) {
    let fixture = OktaTestFixture::new();
    fixture
        .set_option(param_names::RETRY_WINDOW, retry_window)
        .set_option(param_names::AUTHENTICATION_TIMEOUT, authentication_timeout)
        .set_option(param_names::RETRY_MAX_ATTEMPTS, "2")
        .set_option(param_names::RETRY_BACKOFF_BASE_MS, "1000")
        .set_option(param_names::RETRY_BACKOFF_JITTER, "none");
    fixture.mock.mount(
        Mock::given(method("POST"))
            .and(path("/session/authenticator-request"))
            .respond_with(ResponseTemplate::new(503)),
    );

    fixture.connect().expect_err("discovery should fail");
    let discoveries = fixture
        .mock
        .received_requests()
        .iter()
        .filter(|request| request.url.path() == "/session/authenticator-request")
        .count();
    assert_eq!(
        discoveries, 1,
        "the 2-second backoff cannot fit in the window"
    );
}

// =============================================================================
// Error Handling - Invalid Credentials
// =============================================================================

#[test]
fn should_fail_with_bad_credentials_when_okta_returns_401() {
    // Given Wiremock is running with Snowflake authenticator-request mapping
    let fixture = OktaTestFixture::new().with_authenticator_request();

    // And Wiremock has Okta token endpoint returning 401 Unauthorized
    fixture.mock.mount(okta::okta_token_401());
    fixture.set_option(param_names::USER, "invalid_user");
    fixture.set_option(param_names::PASSWORD, "wrong_password");

    // When Trying to Connect
    let result = fixture.connect();

    // Then Connection fails with bad credentials error
    OktaTestFixture::assert_error(
        result,
        &["BadCredentials", "401", "credentials"],
        "bad credentials error",
    );
}

#[test]
fn should_fail_with_bad_credentials_when_okta_returns_403() {
    // Given Wiremock is running with Snowflake authenticator-request mapping
    let fixture = OktaTestFixture::new().with_authenticator_request();

    // And Wiremock has Okta token endpoint returning 403 Forbidden
    fixture.mock.mount(okta::okta_token_403());
    fixture.set_option(param_names::USER, "forbidden_user");
    fixture.set_option(param_names::PASSWORD, "forbidden_password");

    // When Trying to Connect
    let result = fixture.connect();

    // Then Connection fails with bad credentials error
    OktaTestFixture::assert_error(
        result,
        &["BadCredentials", "403", "credentials"],
        "bad credentials error",
    );
}

// =============================================================================
// Error Handling - MFA Required
// =============================================================================

#[test]
fn should_fail_when_okta_returns_mfa_required_status() {
    // Given Wiremock is running with Snowflake authenticator-request mapping
    let fixture = OktaTestFixture::new().with_authenticator_request();

    // And Wiremock has Okta token endpoint returning MFA_REQUIRED status
    fixture.mock.mount(okta::okta_token_mfa_required());
    fixture.set_option(param_names::USER, "mfa_user");
    fixture.set_option(param_names::PASSWORD, "mfa_password");

    // When Trying to Connect
    let result = fixture.connect();

    // Then Connection fails with MFA required error
    OktaTestFixture::assert_error(result, &["MfaRequired", "MFA", "mfa"], "MFA required error");
}

// =============================================================================
// IdP URL Validation
// =============================================================================

#[test]
fn should_fail_when_tokenurl_does_not_match_configured_okta_url_origin() {
    // Given Wiremock is running
    let fixture = OktaTestFixture::new();

    // And Wiremock has Snowflake authenticator-request with mismatched tokenUrl
    fixture
        .mock
        .mount(okta::authenticator_request_mismatched_token_url(
            &fixture.mock.https_url(),
        ));

    // When Trying to Connect
    let result = fixture.connect();

    // Then Connection fails with IdP URL mismatch error
    OktaTestFixture::assert_error(
        result,
        &["IdpUrlMismatch", "mismatch", "does not match"],
        "IdP URL mismatch error",
    );
}

#[test]
fn should_fail_when_ssourl_does_not_match_configured_okta_url_origin() {
    // Given Wiremock is running
    let fixture = OktaTestFixture::new();

    // And Wiremock has Snowflake authenticator-request with mismatched ssoUrl
    fixture
        .mock
        .mount(okta::authenticator_request_mismatched_sso_url(
            &fixture.mock.https_url(),
        ));

    // When Trying to Connect
    let result = fixture.connect();

    // Then Connection fails with IdP URL mismatch error
    OktaTestFixture::assert_error(
        result,
        &["IdpUrlMismatch", "mismatch", "does not match"],
        "IdP URL mismatch error",
    );
}

// =============================================================================
// Authenticator Rejected by Snowflake
// =============================================================================

#[test]
fn should_surface_snowflake_rejection_when_authenticator_url_not_accepted_by_account_config() {
    // Given Wiremock is running with Snowflake rejecting the configured authenticator
    let fixture = OktaTestFixture::new();
    let rejection = "The specified authenticator is not accepted by your Snowflake account configuration. \
         Please contact your local system administrator to get the correct URL to use.";
    fixture
        .mock
        .mount(okta::authenticator_request_rejected(rejection));

    // When Trying to Connect
    let error = fixture
        .connect()
        .expect_err("Expected authenticator-request rejection to fail login");

    // Then Connection fails with Snowflake's authenticator-request rejection
    assert!(
        error.contains(rejection),
        "Expected Snowflake rejection in the error, got: {error}"
    );
    assert!(
        !error.contains("HTTP 400"),
        "logical failure must not be rewritten as HTTP 400, got: {error}"
    );
}

#[test]
fn should_surface_snowflake_rejection_when_authenticator_value_not_supported() {
    // Given Wiremock is running with Snowflake rejecting an unrecognized authenticator value
    let fixture = OktaTestFixture::new();
    let rejection =
        "The specified authenticator is not supported, authenticator=https://invalid.abc.com";
    fixture
        .mock
        .mount(okta::authenticator_request_rejected(rejection));

    // When Trying to Connect
    let error = fixture
        .connect()
        .expect_err("Expected authenticator-request rejection to fail login");

    // Then Connection fails with Snowflake's authenticator-request rejection
    assert!(
        error.contains(rejection),
        "Expected Snowflake rejection in the error, got: {error}"
    );
    assert!(
        !error.contains("HTTP 400"),
        "logical failure must not be rewritten as HTTP 400, got: {error}"
    );
}

// =============================================================================
// SAML Postback Validation
// =============================================================================

#[test]
fn should_fail_when_saml_postback_url_does_not_match_snowflake_server() {
    // Given Wiremock is running with Snowflake authenticator-request mapping
    let fixture = OktaTestFixture::new().with_authenticator_request();

    // And Wiremock has Okta token success mapping
    fixture.mock.mount(okta::okta_token_success());

    // And Wiremock has Okta SSO returning SAML with mismatched postback URL
    fixture.mock.mount(okta::okta_sso_mismatched_postback());

    // When Trying to Connect
    let result = fixture.connect();

    // Then Connection fails with SAML destination mismatch error
    OktaTestFixture::assert_error(
        result,
        &["SamlDestinationMismatch", "postback", "destination"],
        "SAML destination mismatch error",
    );
}

#[test]
fn should_succeed_with_mismatched_postback_when_disable_saml_url_check_is_true() {
    // Given Wiremock is running with Snowflake authenticator-request mapping
    let fixture = OktaTestFixture::new().with_authenticator_request();

    // And Wiremock has Okta token success mapping
    fixture.mock.mount(okta::okta_token_success());

    // And Wiremock has Okta SSO returning SAML with mismatched postback URL
    fixture.mock.mount(okta::okta_sso_mismatched_postback());

    // And Wiremock has Snowflake login success for Okta
    fixture.mock.mount(okta::login_success());

    // And Snowflake client is configured for native Okta with disable_saml_url_check
    fixture.set_option(param_names::DISABLE_SAML_URL_CHECK, "true");

    // When Trying to Connect
    let result = fixture.connect();

    // Then Login is successful
    OktaTestFixture::assert_success(result, "Okta login to succeed with disable_saml_url_check");
}

#[test_case::test_case(None, 6; "default_limit")]
#[test_case::test_case(Some("2"), 2; "configured_limit")]
fn should_fail_when_saml_html_is_missing_form_action(
    retry_max_attempts: Option<&str>,
    expected_attempts: usize,
) {
    // Given Wiremock is running with Snowflake authenticator-request mapping
    let fixture = OktaTestFixture::new().with_authenticator_request();

    // And Wiremock has Okta token success mapping
    fixture.mock.mount(okta::okta_token_success());

    // And Wiremock has Okta SSO returning SAML HTML without form action
    fixture.mock.mount(okta::okta_sso_missing_form_action());
    fixture.set_option(param_names::AUTHENTICATION_TIMEOUT, "15");
    if let Some(attempts) = retry_max_attempts {
        fixture.set_option(param_names::RETRY_MAX_ATTEMPTS, attempts);
    }

    // When Trying to Connect
    let result = fixture.connect();

    // Then Connection fails with missing SAML postback error
    OktaTestFixture::assert_error(
        result,
        &["MissingSamlPostback", "postback", "form action"],
        "missing SAML postback error",
    );
    let token_requests = fixture
        .mock
        .received_requests()
        .iter()
        .filter(|request| request.url.path() == "/api/v1/authn")
        .count();
    assert_eq!(token_requests, expected_attempts);
}

// =============================================================================
// Token Handling
// =============================================================================

#[test]
fn should_use_cookietoken_when_sessiontoken_is_missing() {
    // Given Wiremock is running with Snowflake authenticator-request mapping
    let fixture = OktaTestFixture::new().with_authenticator_request();

    // And Wiremock has Okta token endpoint returning cookieToken instead of sessionToken
    fixture.mock.mount(okta::okta_token_cookie_token());

    // And Wiremock has Okta SSO success mapping
    fixture
        .mock
        .mount(okta::okta_sso_success(&fixture.mock.http_url()));

    // And Wiremock has Snowflake login success for Okta
    fixture.mock.mount(okta::login_success());

    // When Trying to Connect
    let result = fixture.connect();

    // Then Login is successful
    OktaTestFixture::assert_success(result, "Okta login with cookieToken to succeed");
}

// =============================================================================
// Retry Behavior - Token Refresh on Transient Errors
// =============================================================================

#[test]
fn should_retry_saml_fetch_with_fresh_token_on_transient_error() {
    // Given Wiremock is running with Snowflake authenticator-request mapping
    let fixture = OktaTestFixture::new().with_authenticator_request();

    // And Wiremock has Okta token success mapping
    fixture.mock.mount(okta::okta_token_success());

    // And Wiremock has Okta SSO returning 503 on first attempt
    fixture.mock.mount(okta::okta_sso_503_once());

    // And Wiremock has Okta SSO returning success on retry
    fixture
        .mock
        .mount(okta::okta_sso_success(&fixture.mock.http_url()));

    // And Wiremock has Snowflake login success for Okta
    fixture.mock.mount(okta::login_success());

    // When Trying to Connect
    let result = fixture.connect();

    // Then Login is successful
    OktaTestFixture::assert_success(
        result,
        "Okta login to succeed after retrying transient error",
    );
}
