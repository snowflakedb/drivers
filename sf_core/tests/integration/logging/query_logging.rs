//! Integration tests for query log gating (sf_core/SNOW-3480688).
//!
//! Verifies that `log_query_text` / `log_query_parameters` toggle whether the
//! query log line is INFO with the (truncated) SQL and JSON bindings, or DEBUG.
//! Logs are captured via [`tracing_test::internal::MockWriter`] using a
//! thread-local subscriber so this test does not race with `setup_logging`'s
//! global subscriber.

use sf_core::config::param_names;
use std::sync::{Arc, Mutex};

use serde_json::json;
use sf_core::apis::database_driver_v1::{DatabaseDriverV1, DriverProviders};
use sf_core::config::rest_parameters::test_fixtures::test_client_info;
use sf_core::config::rest_parameters::{DEFAULT_LOG_MAX_QUERY_LENGTH, QueryParameters};
use sf_core::config::settings::Setting;
use sf_core::fs_adapter::RealFs;
use sf_core::logging::LogManager;
use sf_core::rest::snowflake::{
    QueryExecutionMode, QueryInput, QueryOptions, snowflake_query_with_client,
};
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

/// Build a thread-local capturing subscriber so log assertions don't race
/// with any global subscriber installed by other tests in the same binary.
fn capturing_subscriber() -> (tracing::subscriber::DefaultGuard, &'static Mutex<Vec<u8>>) {
    let buf: &'static Mutex<Vec<u8>> = Box::leak(Box::new(Mutex::new(Vec::new())));
    let mock_writer = tracing_test::internal::MockWriter::new(buf);
    let dispatch = tracing_test::internal::get_subscriber(mock_writer, "trace");
    let guard = tracing::dispatcher::set_default(&dispatch);
    (guard, buf)
}

fn captured_logs(buf: &Mutex<Vec<u8>>) -> String {
    String::from_utf8(buf.lock().unwrap().clone()).unwrap_or_default()
}

fn log_level_of<'a>(logs: &'a str, message: &str) -> &'a str {
    logs.lines()
        .find(|line| line.contains(message))
        .and_then(|line| line.split_whitespace().nth(1))
        .unwrap_or_else(|| panic!("Expected a `{message}` log line, got:\n{logs}"))
}

fn query_params(
    server_url: &str,
    log_query_text: bool,
    log_query_parameters: bool,
    include_retry_reason: bool,
) -> QueryParameters {
    QueryParameters {
        server_url: server_url.to_string(),
        client_info: test_client_info(),
        log_max_query_length: DEFAULT_LOG_MAX_QUERY_LENGTH,
        log_query_text,
        log_query_parameters,
        include_retry_reason,
        external_session_id: None,
        service_name: None,
        dpop_key: None,
    }
}

async fn mount_query_success(server: &MockServer) {
    Mock::given(method("POST"))
        .and(path("/queries/v1/query-request"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "success": true,
            "data": {
                "queryId": "01abcdef-0000-0000-0000-000000000000",
                "rowtype": [],
                "rowset": [],
            }
        })))
        .mount(server)
        .await;
}

const SQL_LONG: &str =
    "SELECT a_very_distinctive_marker_token FROM information_schema.tables WHERE 1=2";

#[tokio::test]
async fn sync_query_emits_debug_log_without_sql_when_flag_off() {
    let (_guard, log_buf) = capturing_subscriber();

    let server = MockServer::start().await;
    mount_query_success(&server).await;

    let client = reqwest::Client::new();
    let result = snowflake_query_with_client(
        &client,
        query_params(&server.uri(), false, false, false),
        "test-token",
        QueryInput::new(SQL_LONG),
        QueryOptions::default(),
        None,
    )
    .await;

    assert!(result.is_ok(), "Query should succeed");

    let logs = captured_logs(log_buf);
    assert_eq!(
        log_level_of(&logs, "Executing sync query"),
        "DEBUG",
        "Sync entry log should be at DEBUG level, got:\n{logs}"
    );
    assert!(
        !logs.contains("a_very_distinctive_marker_token"),
        "SQL text must NOT appear when log_query_text=false, got:\n{logs}"
    );
    assert!(
        !logs.contains("bindings"),
        "Bindings field must NOT appear when log_query_text=false, got:\n{logs}"
    );
}

#[tokio::test]
async fn sync_query_emits_info_log_with_sql_when_text_flag_on() {
    let (_guard, log_buf) = capturing_subscriber();

    let server = MockServer::start().await;
    mount_query_success(&server).await;

    let client = reqwest::Client::new();
    // Build a SQL longer than DEFAULT_LOG_MAX_QUERY_LENGTH so we can confirm
    // truncation happens at the configured boundary.
    let result = snowflake_query_with_client(
        &client,
        query_params(&server.uri(), true, false, false),
        "test-token",
        QueryInput::new(SQL_LONG),
        QueryOptions::default(),
        None,
    )
    .await;

    assert!(result.is_ok(), "Query should succeed");

    let logs = captured_logs(log_buf);
    assert_eq!(
        log_level_of(&logs, "Executing sync query"),
        "INFO",
        "Sync entry log should be at INFO level, got:\n{logs}"
    );
    let truncated: String = SQL_LONG
        .chars()
        .take(DEFAULT_LOG_MAX_QUERY_LENGTH)
        .collect();
    assert!(
        logs.contains(&truncated),
        "Truncated SQL prefix should appear when log_query_text=true.\nExpected prefix: {truncated}\nGot logs:\n{logs}"
    );
    assert!(
        !logs.contains("bindings="),
        "Bindings field must NOT appear when log_query_parameters=false, got:\n{logs}"
    );
}

#[tokio::test]
async fn sync_query_emits_info_log_with_sql_and_bindings_when_both_flags_on() {
    let (_guard, log_buf) = capturing_subscriber();

    let server = MockServer::start().await;
    mount_query_success(&server).await;

    let bindings_json = r#"{"1":{"type":"TEXT","value":"sentinel_binding_value"}}"#;
    let bindings: Box<serde_json::value::RawValue> =
        serde_json::value::RawValue::from_string(bindings_json.to_string()).unwrap();
    let mut input = QueryInput::new("SELECT ?");
    input.bindings = Some(&bindings);

    let client = reqwest::Client::new();
    let result = snowflake_query_with_client(
        &client,
        query_params(&server.uri(), true, true, false),
        "test-token",
        input,
        QueryOptions::default(),
        None,
    )
    .await;

    assert!(result.is_ok(), "Query should succeed");

    let logs = captured_logs(log_buf);
    assert_eq!(
        log_level_of(&logs, "Executing sync query"),
        "INFO",
        "Sync entry log should be at INFO level, got:\n{logs}"
    );
    assert!(
        logs.contains("SELECT ?"),
        "SQL prefix should appear when log_query_text=true, got:\n{logs}"
    );
    assert!(
        logs.contains("sentinel_binding_value"),
        "Bindings JSON should appear when log_query_parameters=true, got:\n{logs}"
    );
}

/// Build a `DatabaseDriverV1` whose injected `LogManager` exposes the given
/// ini-derived defaults, mirroring the wiring `for_odbc` / `for_toml` produce
/// in production but without installing a global tracing subscriber.
fn driver_with_log_query_defaults(
    log_query_text: Option<bool>,
    log_query_parameters: Option<bool>,
) -> DatabaseDriverV1 {
    let log_manager = LogManager::with_none_subscriber(Arc::new(RealFs))
        .with_query_log_defaults(log_query_text, log_query_parameters);
    DatabaseDriverV1::with_providers(DriverProviders {
        log_manager: Some(log_manager),
        ..Default::default()
    })
}

#[tokio::test]
async fn ini_default_seeds_log_query_text_when_no_dsn_setting() {
    let driver = driver_with_log_query_defaults(Some(true), None);
    let handle = driver.connection_new();

    let value = driver
        .connection_get_parameter(handle, param_names::LOG_QUERY_TEXT.into())
        .await
        .unwrap();
    assert_eq!(
        value,
        Some(Setting::String("true".into())),
        "ini default should be visible on the seed when no DSN value is set"
    );

    driver.connection_release(handle).unwrap();
}

#[tokio::test]
async fn ini_default_seeds_log_query_parameters_when_no_dsn_setting() {
    let driver = driver_with_log_query_defaults(None, Some(true));
    let handle = driver.connection_new();

    let value = driver
        .connection_get_parameter(handle, param_names::LOG_QUERY_PARAMETERS.into())
        .await
        .unwrap();
    assert_eq!(value, Some(Setting::String("true".into())));
    let unset = driver
        .connection_get_parameter(handle, param_names::LOG_QUERY_TEXT.into())
        .await
        .unwrap();
    assert!(
        unset.is_none(),
        "untouched flag must not be seeded by an unrelated default"
    );

    driver.connection_release(handle).unwrap();
}

#[tokio::test]
async fn dsn_setting_overrides_ini_default_for_log_query_text() {
    let driver = driver_with_log_query_defaults(Some(true), Some(true));
    let handle = driver.connection_new();

    driver
        .connection_set_option(
            handle,
            param_names::LOG_QUERY_TEXT.into(),
            Setting::Bool(false),
        )
        .await
        .unwrap();

    let text = driver
        .connection_get_parameter(handle, param_names::LOG_QUERY_TEXT.into())
        .await
        .unwrap();
    assert_eq!(
        text,
        Some(Setting::String("false".into())),
        "explicit DSN setting must win over the ini-derived default"
    );

    let parameters = driver
        .connection_get_parameter(handle, param_names::LOG_QUERY_PARAMETERS.into())
        .await
        .unwrap();
    assert_eq!(
        parameters,
        Some(Setting::String("true".into())),
        "ini default should still apply for the flag the user did not touch"
    );

    driver.connection_release(handle).unwrap();
}

#[tokio::test]
async fn ini_defaults_absent_when_no_log_manager_is_injected() {
    let driver = DatabaseDriverV1::new();
    let handle = driver.connection_new();

    let text = driver
        .connection_get_parameter(handle, param_names::LOG_QUERY_TEXT.into())
        .await
        .unwrap();
    let parameters = driver
        .connection_get_parameter(handle, param_names::LOG_QUERY_PARAMETERS.into())
        .await
        .unwrap();

    assert!(text.is_none());
    assert!(parameters.is_none());

    driver.connection_release(handle).unwrap();
}

#[tokio::test]
async fn async_submit_emits_debug_log_without_sql_when_flag_off() {
    let (_guard, log_buf) = capturing_subscriber();

    let server = MockServer::start().await;
    mount_query_success(&server).await;

    let client = reqwest::Client::new();
    let result = snowflake_query_with_client(
        &client,
        query_params(&server.uri(), false, false, false),
        "test-token",
        QueryInput::new(SQL_LONG),
        QueryOptions {
            execution_mode: QueryExecutionMode::Async,
            ..Default::default()
        },
        None,
    )
    .await;

    assert!(result.is_ok(), "Async query should succeed");

    let logs = captured_logs(log_buf);
    assert_eq!(
        log_level_of(&logs, "Executing async query"),
        "DEBUG",
        "Async entry log should be at DEBUG level, got:\n{logs}"
    );
    assert!(
        !logs.contains("a_very_distinctive_marker_token"),
        "SQL text must NOT appear when log_query_text=false, got:\n{logs}"
    );
}

#[tokio::test]
async fn async_submit_emits_info_log_with_sql_when_text_flag_on() {
    let (_guard, log_buf) = capturing_subscriber();

    let server = MockServer::start().await;
    mount_query_success(&server).await;

    let client = reqwest::Client::new();
    let result = snowflake_query_with_client(
        &client,
        query_params(&server.uri(), true, false, false),
        "test-token",
        QueryInput::new(SQL_LONG),
        QueryOptions {
            execution_mode: QueryExecutionMode::Async,
            ..Default::default()
        },
        None,
    )
    .await;

    assert!(result.is_ok(), "Async query should succeed");

    let logs = captured_logs(log_buf);
    assert_eq!(
        log_level_of(&logs, "Executing async query"),
        "INFO",
        "Async entry log should be at INFO level, got:\n{logs}"
    );
    let truncated: String = SQL_LONG
        .chars()
        .take(DEFAULT_LOG_MAX_QUERY_LENGTH)
        .collect();
    assert!(
        logs.contains(&truncated),
        "Truncated SQL prefix should appear in async entry log, got:\n{logs}"
    );
}
