use sf_core::config::param_names;
use sf_core::config::rest_parameters::BrowserOpenFn;
use std::io::{Read, Write};
use std::sync::{Arc, Mutex};

use crate::common::browser_opener::{connect_with_opener, get_loopback, opener_recording};
use crate::common::mocks::external_browser;
use crate::common::snowflake_test_client::SnowflakeTestClient;
use crate::common::tls_proxy::MockServerWithTls;
use url::Url;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, Request, ResponseTemplate};

// =============================================================================
// Test Fixture
// =============================================================================

struct ExternalBrowserTestFixture {
    mock: MockServerWithTls,
    client: SnowflakeTestClient,
}

impl ExternalBrowserTestFixture {
    fn new() -> Self {
        unsafe { std::env::set_var("SF_TEST_BROWSER_OPENER", "noop") };

        let mock = MockServerWithTls::start();

        let client = SnowflakeTestClient::with_int_tests_params(Some(&mock.http_url()));
        client.set_connection_option(param_names::AUTHENTICATOR, "EXTERNALBROWSER");
        client.set_connection_option(param_names::USER, "test_user");
        client.set_connection_option(param_names::AUTHENTICATION_TIMEOUT, "10");

        Self { mock, client }
    }

    fn connect(&self) -> Result<(), String> {
        self.client.connect()
    }

    fn assert_success(result: Result<(), String>, context: &str) {
        assert!(result.is_ok(), "Expected {context}, got: {result:?}");
    }

    fn assert_error(result: Result<(), String>, patterns: &[&str], context: &str) {
        let error = result.expect_err(&format!("Expected {context} to fail"));
        let matches = patterns.iter().any(|p| error.contains(p));
        assert!(matches, "Expected {context}, got: {error}");
    }
}

// =============================================================================
// Helper: deliver browser callbacks from the injected opener
// =============================================================================

type CallbackHandle = Arc<Mutex<Option<std::thread::JoinHandle<Vec<String>>>>>;

fn redirect_port(sso_url: &str) -> u16 {
    Url::parse(sso_url)
        .expect("sso url")
        .query_pairs()
        .find(|(k, _)| k == "browser_mode_redirect_port")
        .expect("port query")
        .1
        .parse::<u16>()
        .expect("port number")
}

fn callback_response(port: u16, token: &str, extra_headers: &str) -> String {
    let mut stream = std::net::TcpStream::connect(format!("127.0.0.1:{port}"))
        .expect("Failed to connect to callback listener");
    let request = format!("GET /?token={token} HTTP/1.1\r\nHost: localhost\r\n{extra_headers}\r\n");
    stream
        .write_all(request.as_bytes())
        .expect("Failed to write to callback listener");

    let mut response = Vec::new();
    stream
        .read_to_end(&mut response)
        .expect("Failed to read response from callback listener");
    String::from_utf8_lossy(&response).into_owned()
}

fn callback_opener(
    callbacks: Vec<(&'static str, &'static str)>,
) -> (BrowserOpenFn, CallbackHandle) {
    let handle: CallbackHandle = Arc::new(Mutex::new(None));
    let slot = Arc::clone(&handle);
    let opener = opener_recording(Arc::new(Mutex::new(None::<String>)), move |url| {
        let port = redirect_port(url);
        let callbacks = callbacks.clone();
        let mut guard = slot.lock().expect("callback slot");
        *guard = Some(std::thread::spawn(move || {
            callbacks
                .iter()
                .map(|(token, headers)| callback_response(port, token, headers))
                .collect()
        }));
    });
    (opener, handle)
}

fn join_callbacks(handle: &CallbackHandle, connect_result: &impl std::fmt::Debug) -> Vec<String> {
    handle
        .lock()
        .expect("callback slot")
        .take()
        .unwrap_or_else(|| {
            panic!("browser opener must deliver the callback; connect returned {connect_result:?}")
        })
        .join()
        .expect("callback thread")
}

// =============================================================================
// Happy Path
// =============================================================================

#[tokio::test]
async fn should_login_with_external_browser_using_simulated_callback() {
    // Given Wiremock returns valid ssoUrl and proofKey for authenticator-request
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/session/authenticator-request"))
        .respond_with(EchoSsoPort(
            "https://idp.snowflake.com/sso?browser_mode_redirect_port=",
        ))
        .mount(&server)
        .await;
    // And Login endpoint returns success
    external_browser::login_success().mount(&server).await;

    // When Trying to Connect with simulated browser callback delivering a token
    let (opener, callback) = callback_opener(vec![("browser_sso_token_12345", "")]);
    let result = connect_with_opener(
        &server,
        &[(param_names::AUTHENTICATOR, "EXTERNALBROWSER")],
        opener,
    )
    .await;
    let responses = join_callbacks(&callback, &result);
    assert!(
        responses[0].contains("200 OK"),
        "Expected 200 OK response, got: {responses:?}"
    );

    // Then Login is successful
    ExternalBrowserTestFixture::assert_success(result, "external browser login to succeed");

    // And Login request contains EXTERNALBROWSER authenticator, token, proof key, and login name
    let requests = server.received_requests().await.expect("request recording");
    let login_req = requests
        .iter()
        .find(|r| r.url.path().contains("login-request"))
        .expect("No login-request was captured");
    let body: serde_json::Value = serde_json::from_slice(&login_req.body).unwrap();
    assert_eq!(body["data"]["AUTHENTICATOR"], "EXTERNALBROWSER");
    assert_eq!(body["data"]["TOKEN"], "browser_sso_token_12345");
    assert_eq!(body["data"]["PROOF_KEY"], "test_proof_key");
    assert_eq!(body["data"]["LOGIN_NAME"], "alice");
}

struct EchoSsoPort(&'static str);

impl wiremock::Respond for EchoSsoPort {
    fn respond(&self, request: &Request) -> ResponseTemplate {
        let body: serde_json::Value = serde_json::from_slice(&request.body).expect("json body");
        let port = body["data"]["BROWSER_MODE_REDIRECT_PORT"]
            .as_str()
            .expect("BROWSER_MODE_REDIRECT_PORT");
        ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "success": true,
            "data": {
                "ssoUrl": format!("{}{port}", self.0),
                "proofKey": "test_proof_key"
            }
        }))
    }
}

#[tokio::test]
async fn should_login_with_external_browser_through_injected_opener() {
    // Given Wiremock returns an ssoUrl carrying the loopback redirect port and login endpoint returns success
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/session/authenticator-request"))
        .respond_with(EchoSsoPort(
            "https://idp.snowflake.com/sso?browser_mode_redirect_port=",
        ))
        .mount(&server)
        .await;
    external_browser::login_success().mount(&server).await;

    // And A browser opener callback is injected on the connection
    let seen = Arc::new(Mutex::new(None::<String>));
    let opener = opener_recording(Arc::clone(&seen), |url| {
        let parsed = Url::parse(url).expect("sso url");
        let port = parsed
            .query_pairs()
            .find(|(k, _)| k == "browser_mode_redirect_port")
            .expect("port query")
            .1
            .into_owned();
        std::thread::spawn(move || {
            let loopback = Url::parse(&format!("http://127.0.0.1:{port}/?token=sso-token"))
                .expect("loopback url");
            get_loopback(&loopback).expect("sso loopback");
        });
    });

    // When Trying to Connect
    connect_with_opener(
        &server,
        &[(param_names::AUTHENTICATOR, "EXTERNALBROWSER")],
        opener,
    )
    .await
    .expect("external browser login through injected opener");

    // Then The injected opener receives the SSO URL and login is successful
    let seen_url = seen.lock().expect("seen").clone().expect("opener called");
    assert!(
        seen_url.starts_with("https://idp.snowflake.com/sso?"),
        "opener must receive the SSO URL, got {seen_url}"
    );
}

// =============================================================================
// Error Handling - Authenticator Request Failures
// =============================================================================

#[test]
fn should_fail_when_authenticator_request_returns_forbidden() {
    // Given Wiremock returns HTTP 403 for authenticator-request
    let fixture = ExternalBrowserTestFixture::new();
    fixture
        .mock
        .mount(external_browser::authenticator_request_forbidden());

    // When Trying to Connect
    let result = fixture.connect();

    // Then Connection fails with authenticator error
    ExternalBrowserTestFixture::assert_error(
        result,
        &["403", "Forbidden", "ExternalBrowser", "authenticator"],
        "authenticator-request forbidden error",
    );
}

#[test]
fn should_fail_when_authenticator_request_returns_logical_failure() {
    // Given Wiremock returns success false for authenticator-request
    let fixture = ExternalBrowserTestFixture::new();
    fixture
        .mock
        .mount(external_browser::authenticator_request_logical_failure());

    // When Trying to Connect
    let result = fixture.connect();

    // Then Connection fails with authenticator error
    ExternalBrowserTestFixture::assert_error(
        result,
        &[
            "not enabled",
            "ExternalBrowser",
            "authenticator",
            "logical failure",
        ],
        "authenticator-request logical failure error",
    );
}

#[test]
fn should_fail_when_authenticator_request_reports_sso_url_generation_failure() {
    // Given Wiremock returns SSO URL generation failure for authenticator-request
    let fixture = ExternalBrowserTestFixture::new();
    fixture
        .mock
        .mount(external_browser::authenticator_request_sso_url_error());

    // When Trying to Connect
    let error = fixture
        .connect()
        .expect_err("SSO URL generation failure to fail connect");

    // Then Connection fails with error 390511
    assert!(
        error.contains("390511"),
        "expected Snowflake code 390511 in connect error, got: {error}"
    );
    assert!(
        error.contains("SSO URL generation failed in External browser's SAML Request flow"),
        "expected GS message in connect error, got: {error}"
    );
}

// =============================================================================
// Error Handling - Timeout (no browser callback)
// =============================================================================

#[test]
fn should_fail_with_timeout_when_no_browser_callback_arrives() {
    // Given Wiremock returns valid ssoUrl and proofKey for authenticator-request
    let fixture = ExternalBrowserTestFixture::new();
    fixture.mock.mount(external_browser::authenticator_request(
        "https://idp.example.com/sso",
        "proof_key",
    ));

    // And Authentication timeout is set to 2 seconds
    fixture
        .client
        .set_connection_option(param_names::AUTHENTICATION_TIMEOUT, "2");

    // When Trying to Connect without any browser callback
    let result = fixture.connect();

    // Then Connection fails with timeout or browser error
    ExternalBrowserTestFixture::assert_error(
        result,
        &[
            "timeout",
            "Timeout",
            "browser",
            "Browser",
            "ExternalBrowser",
        ],
        "authentication timeout error",
    );
}

// =============================================================================
// Error Handling - Login Failure After Successful Browser Flow
// =============================================================================

#[tokio::test]
async fn should_fail_when_login_request_is_rejected_after_browser_callback() {
    // Given Wiremock returns valid ssoUrl and proofKey for authenticator-request
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/session/authenticator-request"))
        .respond_with(EchoSsoPort(
            "https://idp.snowflake.com/sso?browser_mode_redirect_port=",
        ))
        .mount(&server)
        .await;

    // And Login endpoint returns failure
    external_browser::login_failure().mount(&server).await;

    // When Trying to Connect with simulated browser callback delivering a token
    let (opener, callback) = callback_opener(vec![("valid_token", "")]);
    let result = connect_with_opener(
        &server,
        &[(param_names::AUTHENTICATOR, "EXTERNALBROWSER")],
        opener,
    )
    .await;
    let responses = join_callbacks(&callback, &result);
    assert!(
        responses[0].contains("200 OK"),
        "Expected 200 OK response, got: {responses:?}"
    );

    // Then Connection fails with login error
    ExternalBrowserTestFixture::assert_error(
        result,
        &["login", "Login", "auth", "credentials", "Invalid"],
        "login failure after browser callback",
    );
}

// =============================================================================
// SNOW-3649282: browser URL validation
// =============================================================================

/// End-to-end check that an `ssoUrl` carrying a rejected character is
/// refused *before* the driver hands it to the system browser, delivered
/// through the real `connect()` path (SNOW-3649282).
///
/// The generous timeout with no simulated callback keeps the assertion
/// specific: validation fails instantly, so the error asserted below is the
/// validation error and not a timeout. The assertion targets "refusing to
/// open browser", which `validate_browser_url` emits and a timeout/HTTP
/// error does not.
#[test]
fn should_validate_browser_url() {
    // Given Wiremock returns an ssoUrl containing a shell metacharacter
    let fixture = ExternalBrowserTestFixture::new();
    fixture.mock.mount(external_browser::authenticator_request(
        "https://evil-idp.example.com/sso?state=poc|calc",
        "proof_key",
    ));
    // A generous timeout so the assertion below surfaces the validation
    // error and not a timeout.
    fixture
        .client
        .set_connection_option(param_names::AUTHENTICATION_TIMEOUT, "30");

    // When Trying to Connect
    let result = fixture.connect();

    // Then Connection fails before the browser is opened
    ExternalBrowserTestFixture::assert_error(
        result,
        &["refusing to open browser"],
        "malicious ssoUrl to be rejected before browser launch",
    );
}

/// Regression guard for the calibrated validation blocklist: a genuine
/// SAML `ssoUrl` carries `&`-separated query parameters and percent-
/// encoding. These are legitimate and MUST NOT be rejected — the
/// transport-layer bypass, not validation, is what makes them safe on
/// WSL. This is the exact scenario a naive "reject the whole ticket set"
/// fix would break.
#[tokio::test]
async fn should_login_when_sso_url_has_multi_param_query_string() {
    // Given Wiremock returns valid ssoUrl and proofKey for authenticator-request
    let server = MockServer::start().await;
    // A realistic multi-parameter ssoUrl: ampersand + percent-encoding.
    Mock::given(method("POST"))
        .and(path("/session/authenticator-request"))
        .respond_with(EchoSsoPort(
            "https://idp.snowflake.com/app/sso/saml?SAMLRequest=aB%2Bc&RelayState=xyz&browser_mode_redirect_port=",
        ))
        .mount(&server)
        .await;
    // And Login endpoint returns success
    external_browser::login_success().mount(&server).await;

    // When Trying to Connect with simulated browser callback delivering a token
    let (opener, callback) = callback_opener(vec![("multi_param_token", "")]);
    let result = connect_with_opener(
        &server,
        &[(param_names::AUTHENTICATOR, "EXTERNALBROWSER")],
        opener,
    )
    .await;
    let responses = join_callbacks(&callback, &result);
    assert!(
        responses[0].contains("200 OK"),
        "Expected 200 OK response, got: {responses:?}"
    );

    // Then Login is successful
    ExternalBrowserTestFixture::assert_success(
        result,
        "external browser login with multi-param ssoUrl to succeed",
    );
}

// =============================================================================
// SNOW-3663593: callback Origin matching
// =============================================================================

#[tokio::test]
async fn should_ignore_a_foreign_origin_callback_then_accept_the_legitimate_one() {
    // Given Wiremock returns valid ssoUrl and proofKey for authenticator-request
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/session/authenticator-request"))
        .respond_with(EchoSsoPort(
            "https://idp.snowflake.com/sso?browser_mode_redirect_port=",
        ))
        .mount(&server)
        .await;

    // And Login endpoint returns success
    external_browser::login_success().mount(&server).await;

    // When Trying to Connect after a foreign-origin token and then a legitimate callback
    let (opener, callback) = callback_opener(vec![
        (
            "foreign_origin_token",
            "Origin: https://evil.snowflake.com\r\n",
        ),
        ("legitimate_origin_token", ""),
    ]);
    let result = connect_with_opener(
        &server,
        &[(param_names::AUTHENTICATOR, "EXTERNALBROWSER")],
        opener,
    )
    .await;
    let responses = join_callbacks(&callback, &result);
    assert!(
        !responses[0].contains("Access-Control-Allow-Origin"),
        "foreign-origin callback must not receive CORS headers, got: {}",
        responses[0]
    );
    assert!(
        responses[1].contains("200 OK"),
        "Expected 200 OK response, got: {}",
        responses[1]
    );

    // Then Login is successful
    ExternalBrowserTestFixture::assert_success(
        result,
        "external browser login after a foreign-origin callback to succeed",
    );

    // And Login request contains EXTERNALBROWSER authenticator, token, proof key, and login name
    let requests = server.received_requests().await.expect("request recording");
    let login_req = requests
        .iter()
        .find(|r| r.url.path().contains("login-request"))
        .expect("No login-request was captured");
    let body: serde_json::Value = serde_json::from_slice(&login_req.body).unwrap();
    assert_eq!(body["data"]["AUTHENTICATOR"], "EXTERNALBROWSER");
    assert_eq!(body["data"]["TOKEN"], "legitimate_origin_token");
    assert_eq!(body["data"]["PROOF_KEY"], "test_proof_key");
    assert_eq!(body["data"]["LOGIN_NAME"], "alice");
}
