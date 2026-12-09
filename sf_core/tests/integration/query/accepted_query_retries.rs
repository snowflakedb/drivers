use super::get_objects::connect_with_options;
use crate::common::test_server::run_with_virtual_time;
use proto_utils::ProtoError;
use serde_json::json;
use sf_core::protobuf::apis::database_driver_v1::DatabaseDriverClient;
use sf_core::protobuf::generated::database_driver_v1::*;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::Notify;
use tokio::time::Instant;
use wiremock::matchers::{body_partial_json, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const SQL: &str = "SELECT 1";
const SUBMIT: &str = "/queries/v1/query-request";
const RESULT: &str = "/queries/mock-query/result";

async fn statement_request(
    server: &MockServer,
    options: &[(&str, &str)],
    timeout_seconds: Option<u32>,
    async_execution: bool,
) -> (DatabaseDriverClient, StatementExecuteQueryRequest) {
    let (client, conn, _) = connect_with_options(server, options).await;
    let stmt = client
        .statement_new(StatementNewRequest {
            conn_handle: Some(conn),
        })
        .await
        .unwrap()
        .stmt_handle;
    client
        .statement_set_sql_query(StatementSetSqlQueryRequest {
            stmt_handle: stmt,
            query: SQL.to_owned(),
        })
        .await
        .unwrap();
    if async_execution {
        client
            .statement_set_options(StatementSetOptionsRequest {
                stmt_handle: stmt,
                options: [(
                    "async_execution".to_owned(),
                    ConfigSetting {
                        value: Some(config_setting::Value::BoolValue(true)),
                    },
                )]
                .into_iter()
                .collect(),
            })
            .await
            .unwrap();
    }
    (
        client,
        StatementExecuteQueryRequest {
            stmt_handle: stmt,
            bindings: None,
            timeout_seconds,
        },
    )
}

fn result() -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_json(json!({
        "success": true,
        "data": {"queryId": "mock-query", "rowtype": [], "rowset": [], "total": 0}
    }))
}

fn accepted() -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_json(json!({
        "success": true, "code": "333334",
        "data": {"queryId": "mock-query", "getResultUrl": RESULT}
    }))
}

async fn mount_accepted(server: &MockServer) {
    Mock::given(method("POST"))
        .and(path(SUBMIT))
        .respond_with(accepted())
        .expect(1)
        .mount(server)
        .await;
}

#[test_case::test_case("POST", SUBMIT, false, None, 60; "sync_submit")]
#[test_case::test_case("POST", SUBMIT, true, None, 60; "async_submit")]
#[test_case::test_case("GET", RESULT, false, None, 60; "result_poll")]
#[test_case::test_case("GET", RESULT, false, Some("90"), 90; "explicit_retry_timeout")]
#[tokio::test]
async fn should_retry_query_attempts_that_receive_no_response_headers(
    verb: &str,
    endpoint: &str,
    async_execution: bool,
    retry_timeout: Option<&str>,
    expected_seconds: u64,
) {
    let server = MockServer::start().await;
    if endpoint == RESULT {
        mount_accepted(&server).await;
    }
    Mock::given(method(verb))
        .and(path(endpoint))
        .respond_with(result().set_delay(Duration::from_secs(3600)))
        .with_priority(1)
        .up_to_n_times(1)
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method(verb))
        .and(path(endpoint))
        .respond_with(result())
        .expect(1)
        .mount(&server)
        .await;
    let options: Vec<_> = retry_timeout
        .map(|value| ("retry_timeout", value))
        .into_iter()
        .collect();
    let (client, request) = statement_request(&server, &options, None, async_execution).await;

    let elapsed = run_with_virtual_time(
        async move {
            let start = Instant::now();
            client.statement_execute_query(request).await.unwrap();
            start.elapsed()
        },
        expected_seconds + 30,
    )
    .await;

    assert!(elapsed >= Duration::from_secs(expected_seconds));
    assert!(
        elapsed < Duration::from_secs(expected_seconds + 15),
        "{elapsed:?}"
    );
    server.verify().await;
}

#[tokio::test]
async fn should_recover_an_accepted_statement_from_ten_minutes_of_poll_failures() {
    let server = MockServer::start().await;
    mount_accepted(&server).await;
    Mock::given(method("GET"))
        .and(path(RESULT))
        .respond_with(ResponseTemplate::new(503).insert_header("Retry-After", "60"))
        .with_priority(1)
        .up_to_n_times(10)
        .expect(10)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path(RESULT))
        .respond_with(result())
        .expect(1)
        .mount(&server)
        .await;
    let (client, request) = statement_request(
        &server,
        &[
            ("query_timeout", "720"),
            ("retry_window", "2"),
            ("retry_max_attempts", "1"),
        ],
        None,
        false,
    )
    .await;

    let elapsed = run_with_virtual_time(
        async move {
            let start = Instant::now();
            client.statement_execute_query(request).await.unwrap();
            start.elapsed()
        },
        710,
    )
    .await;

    assert!(elapsed >= Duration::from_secs(600));
    server.verify().await;
}

#[tokio::test]
async fn should_stop_an_accepted_statement_on_a_nonretryable_poll_error() {
    let server = MockServer::start().await;
    mount_accepted(&server).await;
    Mock::given(method("GET"))
        .and(path(RESULT))
        .respond_with(ResponseTemplate::new(400).set_body_string("Bad request"))
        .expect(1)
        .mount(&server)
        .await;
    let (client, request) =
        statement_request(&server, &[("query_timeout", "30")], None, false).await;
    let error = run_with_virtual_time(
        async move { client.statement_execute_query(request).await.unwrap_err() },
        10,
    )
    .await;
    let ProtoError::Application(error) = error else {
        panic!("expected a response error, got {error:?}");
    };
    assert_ne!(error.kind, ErrorKind::Timeout as i32);
    server.verify().await;
}

async fn mount_poll_outage(server: &MockServer) -> (Arc<Notify>, Arc<Notify>) {
    mount_accepted(server).await;
    let polled = Arc::new(Notify::new());
    let poll_seen = polled.clone();
    Mock::given(method("GET"))
        .and(path(RESULT))
        .respond_with(move |_: &wiremock::Request| {
            poll_seen.notify_one();
            ResponseTemplate::new(503).insert_header("Retry-After", "120")
        })
        .expect(1)
        .mount(server)
        .await;
    let aborted = Arc::new(Notify::new());
    let abort_seen = aborted.clone();
    Mock::given(method("POST"))
        .and(path("/queries/v1/abort-request"))
        .and(body_partial_json(json!({"sqlText": SQL})))
        .respond_with(move |_: &wiremock::Request| {
            abort_seen.notify_one();
            ResponseTemplate::new(200).set_body_json(json!({"success": true}))
        })
        .expect(1)
        .mount(server)
        .await;
    (polled, aborted)
}

#[test_case::test_case("8", None, "Query timed out after 8s"; "query_timeout")]
#[test_case::test_case(
    "100", Some(1), "Query timed out after 61s (1s statement timeout plus client grace)";
    "statement_timeout_is_shorter"
)]
#[test_case::test_case("8", Some(1), "Query timed out after 8s"; "query_timeout_is_shorter")]
#[tokio::test]
async fn should_abort_an_accepted_statement_at_its_client_deadline(
    query_timeout: &str,
    timeout_seconds: Option<u32>,
    expected_message: &str,
) {
    let server = MockServer::start().await;
    let (_, aborted) = mount_poll_outage(&server).await;
    let (client, request) = statement_request(
        &server,
        &[
            ("query_timeout", query_timeout),
            ("retry_window", "1"),
            ("retry_max_attempts", "1"),
        ],
        timeout_seconds,
        false,
    )
    .await;

    let expected_message = expected_message.to_owned();
    run_with_virtual_time(
        async move {
            let error = client.statement_execute_query(request).await.unwrap_err();
            let ProtoError::Application(error) = error else {
                panic!("expected query timeout, got {error:?}");
            };
            assert_eq!(error.kind, ErrorKind::Timeout as i32);
            assert_eq!(error.message, expected_message);
            aborted.notified().await;
        },
        80,
    )
    .await;
    server.verify().await;
}

#[tokio::test]
async fn should_abort_an_accepted_statement_when_cancelled_during_a_poll_outage() {
    let server = MockServer::start().await;
    let (polled, aborted) = mount_poll_outage(&server).await;
    let (client, request) = statement_request(
        &server,
        &[("retry_window", "1"), ("retry_max_attempts", "1")],
        None,
        false,
    )
    .await;
    let operation = client.register_operation();

    run_with_virtual_time(
        async move {
            let execute = client.statement_execute_query_cancellable(operation, request);
            let cancel = async {
                polled.notified().await;
                tokio::time::sleep(Duration::from_secs(3)).await;
                client.cancel_operation(operation);
            };
            let (result, ()) = tokio::join!(execute, cancel);
            let Err(ProtoError::Application(error)) = result else {
                panic!("expected cancellation, got {result:?}");
            };
            assert_eq!(error.kind, ErrorKind::Cancelled as i32);
            aborted.notified().await;
        },
        20,
    )
    .await;
    server.verify().await;
}

#[derive(Clone, Copy)]
enum QueryPath {
    UntimedStatement,
    FetchByQueryId,
    MetadataShow,
}

#[test_case::test_case(QueryPath::UntimedStatement; "untimed_and_uncancellable_statement")]
#[test_case::test_case(QueryPath::FetchByQueryId; "fetch_by_query_id")]
#[test_case::test_case(QueryPath::MetadataShow; "metadata_show")]
#[tokio::test]
async fn should_keep_the_per_poll_window_without_a_statement_deadline(query_path: QueryPath) {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path(RESULT))
        .respond_with(ResponseTemplate::new(503).insert_header("Retry-After", "10"))
        .expect(1)
        .mount(&server)
        .await;
    let options = [("retry_window", "2"), ("retry_max_attempts", "2")];
    let error = match query_path {
        QueryPath::FetchByQueryId => {
            let (client, conn, _) = connect_with_options(&server, &options).await;
            client
                .connection_get_query_result(ConnectionGetQueryResultRequest {
                    conn_handle: Some(conn),
                    query_id: "mock-query".to_owned(),
                })
                .await
                .unwrap_err()
        }
        QueryPath::UntimedStatement => {
            mount_accepted(&server).await;
            let (client, request) = statement_request(&server, &options, None, false).await;
            client.statement_execute_query(request).await.unwrap_err()
        }
        QueryPath::MetadataShow => {
            mount_accepted(&server).await;
            let (client, conn, _) = connect_with_options(&server, &options).await;
            client
                .connection_get_objects(ConnectionGetObjectsRequest {
                    conn_handle: Some(conn),
                    depth: 1,
                    ..Default::default()
                })
                .await
                .unwrap_err()
        }
    };
    let ProtoError::Application(error) = error else {
        panic!("expected retry budget error, got {error:?}");
    };
    assert!(
        error
            .error_trace
            .iter()
            .any(|entry| entry.message.contains("retry-after 10s")),
        "{error:?}"
    );
    server.verify().await;
}
