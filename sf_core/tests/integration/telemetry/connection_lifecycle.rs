use std::sync::Arc;

use serde_json::json;
use sf_core::config::param_names;
use sf_core::fs_adapter::RealFs;
use sf_core::logging::LogManager;
use sf_core::protobuf::apis::database_driver_v1::{DriverProviders, WrapperPresets};
use sf_core::protobuf::generated::database_driver_v1::config_setting;
use sf_core::telemetry::platform_detection::platform_detection_env_vars;
use wiremock::matchers::{method, path, path_regex, query_param};
use wiremock::{Mock, ResponseTemplate};

use crate::common::snowflake_test_client::SnowflakeTestClient;
use crate::common::tls_proxy::MockServerWithTls;

fn mock_server() -> MockServerWithTls {
    let mock = MockServerWithTls::start();
    mock.mount(
        Mock::given(method("POST"))
            .and(path("/telemetry/send"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"success": true}))),
    );
    mock.mount(
        Mock::given(method("POST"))
            .and(path("/session"))
            .and(query_param("delete", "true"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"success": true}))),
    );
    mock
}

/// A client with the given wrapper presets that adopts tokens instead of logging in,
/// so the only requests it makes are telemetry and logout.
fn adopting_client(
    mock: &MockServerWithTls,
    wrapper_presets: WrapperPresets,
) -> SnowflakeTestClient {
    let providers = DriverProviders {
        log_manager: Some(LogManager::with_none_subscriber(Arc::new(RealFs))),
        wrapper_presets: WrapperPresets {
            validate_session_token: false,
            ..wrapper_presets
        },
        ..Default::default()
    };
    let client =
        SnowflakeTestClient::with_int_tests_params_using(Some(&mock.http_url()), providers);
    client.set_connection_option(param_names::SESSION_TOKEN, "adopted-session-token");
    client.set_connection_option(param_names::MASTER_TOKEN, "adopted-master-token");
    client
}

fn login_with_server_telemetry_enabled() -> Mock {
    Mock::given(method("POST"))
        .and(path_regex(r"/session/v1/login-request"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "success": true,
            "data": {
                "token": "mock_session_token",
                "masterToken": "mock_master_token",
                "sessionId": 12345,
                "validityInSeconds": 3600,
                "masterValidityInSeconds": 14400,
                "parameters": [
                    {"name": "CLIENT_TELEMETRY_ENABLED", "value": true}
                ]
            }
        })))
}

fn dotnet_logging_in_client(mock: &MockServerWithTls) -> SnowflakeTestClient {
    let providers = DriverProviders {
        log_manager: Some(LogManager::with_none_subscriber(Arc::new(RealFs))),
        wrapper_presets: WrapperPresets::dotnet(),
        ..Default::default()
    };
    let client =
        SnowflakeTestClient::with_int_tests_params_using(Some(&mock.http_url()), providers);
    client.set_connection_option(param_names::PASSWORD, "test_password"); // pragma: allowlist secret
    client
}

fn dotnet_client(mock: &MockServerWithTls) -> SnowflakeTestClient {
    adopting_client(mock, WrapperPresets::dotnet())
}

fn telemetry_sends(mock: &MockServerWithTls) -> usize {
    mock.received_requests()
        .iter()
        .filter(|req| req.url.path() == "/telemetry/send")
        .count()
}

// `temp_env` serializes only against other `temp_env` callers, so a test that reads
// `SNOWFLAKE_DISABLE_PLATFORM_DETECTION` without it can observe this override.
fn without_platform_detection(test: impl FnOnce()) {
    let detection_disabled =
        platform_detection_env_vars(&[("SNOWFLAKE_DISABLE_PLATFORM_DETECTION", "true")]);
    temp_env::with_vars(detection_disabled, test);
}

#[test]
fn should_send_telemetry_and_leave_the_server_setting_when_the_connection_does_not_opt_out() {
    without_platform_detection(|| {
        let mock = mock_server();
        let client = dotnet_client(&mock);

        client.connect().expect("connect");
        let reported = client.connection_parameter("CLIENT_TELEMETRY_ENABLED");
        client.telemetry_send_log(r#"{"type":"probe"}"#, 1_700_000_000_000);
        client
            .connection_close_blocking()
            .expect("close should succeed");

        assert_eq!(reported, None);
        assert!(telemetry_sends(&mock) > 0);
    });
}

#[test]
fn should_send_no_telemetry_and_not_report_a_server_setting_when_the_connection_opts_out() {
    without_platform_detection(|| {
        let mock = mock_server();
        let client = dotnet_client(&mock);
        client.set_connection_option(param_names::CLIENT_TELEMETRY_OPTIN, "false");

        client.connect().expect("connect");
        let reported = client.connection_parameter("CLIENT_TELEMETRY_ENABLED");
        client.telemetry_send_log(r#"{"type":"probe"}"#, 1_700_000_000_000);
        client
            .connection_close_blocking()
            .expect("close should succeed");

        assert_eq!(reported, None);
        assert_eq!(telemetry_sends(&mock), 0);
    });
}

#[test]
fn should_keep_the_reported_server_setting_and_send_no_telemetry_when_the_connection_opts_out() {
    without_platform_detection(|| {
        let mock = mock_server();
        mock.mount(login_with_server_telemetry_enabled());
        let client = dotnet_logging_in_client(&mock);
        client.set_connection_option(param_names::CLIENT_TELEMETRY_OPTIN, "false");

        client.connect().expect("connect");
        let reported = client.connection_parameter(param_names::CLIENT_TELEMETRY_ENABLED.as_str());
        client.telemetry_send_log(r#"{"type":"probe"}"#, 1_700_000_000_000);
        client
            .connection_close_blocking()
            .expect("close should succeed");

        assert_eq!(reported, Some(config_setting::Value::BoolValue(true)));
        assert_eq!(telemetry_sends(&mock), 0);
    });
}
