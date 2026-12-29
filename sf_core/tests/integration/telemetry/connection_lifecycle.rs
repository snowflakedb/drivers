use std::sync::Arc;
use std::time::{Duration, Instant};

use super::common::decompress_gzip_json;
use crate::common::snowflake_test_client::SnowflakeTestClient;
use crate::common::tls_proxy::MockServerWithTls;
use serde_json::json;
use sf_core::config::param_names;
use sf_core::fs_adapter::RealFs;
use sf_core::logging::LogManager;
use sf_core::protobuf::apis::database_driver_v1::{DriverProviders, WrapperPresets};
use sf_core::protobuf::generated::database_driver_v1::config_setting;
use sf_core::telemetry::platform_detection::platform_detection_env_vars;
use sf_params_spec::ParamKey;
use wiremock::matchers::{method, path, path_regex, query_param};
use wiremock::{Mock, ResponseTemplate};

/// The shortest `telemetry_flush_interval_ms` accepted.
const FLUSH_INTERVAL: Duration = Duration::from_millis(1_000);

const PROBE_MESSAGE: &str = r#"{"type":"probe"}"#;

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
    telemetry_send_requests(mock).len()
}

fn telemetry_send_requests(mock: &MockServerWithTls) -> Vec<wiremock::Request> {
    mock.received_requests()
        .into_iter()
        .filter(|req| req.url.path() == "/telemetry/send")
        .collect()
}

fn assert_one_batch_of_probes_was_sent(mock: &MockServerWithTls, probes: usize) {
    let sends = telemetry_send_requests(mock);
    assert_eq!(sends.len(), 1, "one batch flushed");
    let body = decompress_gzip_json(&sends[0].body);
    assert_eq!(
        body["logs"],
        json!(vec![
            json!({"message": {"type": "probe"}, "timestamp": "1700000000000"});
            probes
        ]),
        "the flushed batch carries exactly the buffered probes"
    );
}

/// Returns how long after `start` the first send was observed, or `None` if none arrived
/// before `timeout`.
fn wait_for_a_telemetry_send(
    mock: &MockServerWithTls,
    start: Instant,
    timeout: Duration,
) -> Option<Duration> {
    let deadline = start + timeout;
    loop {
        if telemetry_sends(mock) > 0 {
            return Some(start.elapsed());
        }
        if Instant::now() >= deadline {
            return None;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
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
fn should_flush_an_open_connection_at_its_configured_interval() {
    without_platform_detection(|| {
        let mock = mock_server();
        let client = dotnet_client(&mock);
        client.set_connection_option(
            ParamKey::new("telemetry_flush_interval_ms"),
            &FLUSH_INTERVAL.as_millis().to_string(),
        );
        let start = Instant::now();
        client.connect().expect("adopting tokens should succeed");
        client.telemetry_send_log(PROBE_MESSAGE, 1_700_000_000_000);

        let first_send = wait_for_a_telemetry_send(&mock, start, FLUSH_INTERVAL * 5)
            .expect("the periodic flush sends the probe within a few intervals");

        assert!(
            first_send >= FLUSH_INTERVAL,
            "the first periodic flush waits one interval, sent after {first_send:?}"
        );
        assert_one_batch_of_probes_was_sent(&mock, 1);
        assert!(!client.connection_is_closed_blocking().unwrap());
    });
}

const SIZE_TEST_PROBES: usize = 3;

/// The interval is the longest accepted, so only the buffer size can trigger a flush while
/// the test runs.
fn connect_with_max_interval_and_send_probes(client: &SnowflakeTestClient, probes: usize) {
    client.set_connection_option(ParamKey::new("telemetry_flush_interval_ms"), "86400000");
    client.connect().expect("adopting tokens should succeed");
    send_probes(client, probes);
}

fn send_probes(client: &SnowflakeTestClient, probes: usize) {
    for _ in 0..probes {
        client.telemetry_send_log(PROBE_MESSAGE, 1_700_000_000_000);
    }
}

#[test]
fn should_flush_an_open_connection_at_its_configured_size() {
    without_platform_detection(|| {
        let mock = mock_server();
        let client = dotnet_client(&mock);
        client.set_connection_option(
            ParamKey::new("telemetry_flush_size"),
            &SIZE_TEST_PROBES.to_string(),
        );

        connect_with_max_interval_and_send_probes(&client, SIZE_TEST_PROBES - 1);
        std::thread::sleep(Duration::from_millis(500));
        assert_eq!(
            telemetry_sends(&mock),
            0,
            "one probe below the configured size does not flush"
        );
        send_probes(&client, 1);
        wait_for_a_telemetry_send(&mock, Instant::now(), Duration::from_secs(10))
            .expect("reaching the configured size flushes the buffer");

        assert_one_batch_of_probes_was_sent(&mock, SIZE_TEST_PROBES);
        assert!(!client.connection_is_closed_blocking().unwrap());
    });
}

#[test]
fn should_not_flush_an_open_connection_below_the_default_size() {
    without_platform_detection(|| {
        let mock = mock_server();
        let client = dotnet_client(&mock);

        connect_with_max_interval_and_send_probes(&client, SIZE_TEST_PROBES);
        std::thread::sleep(FLUSH_INTERVAL * 3);

        assert_eq!(telemetry_sends(&mock), 0);
        assert!(!client.connection_is_closed_blocking().unwrap());
    });
}

#[test]
fn should_not_flush_an_open_connection_periodically_without_the_dotnet_preset() {
    without_platform_detection(|| {
        let mock = mock_server();
        let client = adopting_client(&mock, WrapperPresets::python());
        client.set_connection_option(
            ParamKey::new("telemetry_flush_interval_ms"),
            &FLUSH_INTERVAL.as_millis().to_string(),
        );
        client.connect().expect("adopting tokens should succeed");
        client.telemetry_send_log(PROBE_MESSAGE, 1_700_000_000_000);

        std::thread::sleep(FLUSH_INTERVAL * 3);

        assert_eq!(
            telemetry_sends(&mock),
            0,
            "only the dotnet preset flushes while the connection is open; the buffered entry waits for close"
        );
        assert!(!client.connection_is_closed_blocking().unwrap());
    });
}

#[test]
fn should_stop_flushing_a_connection_released_without_close() {
    without_platform_detection(|| {
        let mock = mock_server();
        let client = dotnet_client(&mock);
        client.set_connection_option(
            ParamKey::new("telemetry_flush_interval_ms"),
            &FLUSH_INTERVAL.as_millis().to_string(),
        );
        client.connect().expect("adopting tokens should succeed");
        client.telemetry_send_log(PROBE_MESSAGE, 1_700_000_000_000);

        client.connection_release_blocking().expect("release");
        std::thread::sleep(FLUSH_INTERVAL * 3);

        assert_eq!(
            telemetry_sends(&mock),
            0,
            "a released connection is not flushed, and its periodic flush sends nothing afterwards"
        );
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
