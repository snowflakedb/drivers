use super::get_objects::{connect_to, connect_with_options, connect_with_presets, show_rows};
use crate::common::test_server::run_with_virtual_time;
use proto_utils::ProtoError;
use serde_json::json;
use sf_core::protobuf::apis::database_driver_v1::{DatabaseDriverClient, WrapperPresets};
use sf_core::protobuf::generated::database_driver_v1::*;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{Notify, oneshot};
use tokio::task::JoinSet;
use tokio::time::Instant;
use tokio_util::task::AbortOnDropHandle;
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
    let request = new_statement(&client, conn, timeout_seconds, async_execution).await;
    (client, request)
}

async fn preset_statement_request(
    wrapper_presets: WrapperPresets,
    server: &MockServer,
    options: &[(&str, &str)],
    timeout_seconds: Option<u32>,
) -> (DatabaseDriverClient, StatementExecuteQueryRequest) {
    let (client, conn, _) = connect_with_presets(server, options, wrapper_presets).await;
    let request = new_statement(&client, conn, timeout_seconds, false).await;
    (client, request)
}

async fn new_statement(
    client: &DatabaseDriverClient,
    conn: ConnectionHandle,
    timeout_seconds: Option<u32>,
    async_execution: bool,
) -> StatementExecuteQueryRequest {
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
    StatementExecuteQueryRequest {
        stmt_handle: stmt,
        bindings: None,
        timeout_seconds,
    }
}

fn result_body() -> serde_json::Value {
    json!({
        "success": true,
        "data": {"queryId": "mock-query", "rowtype": [], "rowset": [], "total": 0}
    })
}

fn result() -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_json(result_body())
}

fn silent() -> ResponseTemplate {
    result().set_delay(Duration::from_secs(3600))
}

async fn submit_request_ids(server: &MockServer) -> Vec<String> {
    server
        .received_requests()
        .await
        .unwrap()
        .iter()
        .filter(|request| request.url.path() == SUBMIT)
        .map(|request| {
            request
                .url
                .query_pairs()
                .find(|(key, _)| key == "requestId")
                .map(|(_, value)| value.into_owned())
                .expect("every submit must carry a requestId")
        })
        .collect()
}

fn accepted_body() -> serde_json::Value {
    json!({
        "success": true, "code": "333334",
        "data": {"queryId": "mock-query", "getResultUrl": RESULT}
    })
}

fn accepted() -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_json(accepted_body())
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
#[test_case::test_case("GET", RESULT, false, Some(("query_read_timeout", "90")), 90; "explicit_read_timeout")]
#[test_case::test_case("GET", RESULT, false, Some(("retry_timeout", "90")), 60; "read_timeout_with_attempt_timeout")]
#[test_case::test_case("GET", RESULT, false, Some(("retry_timeout", "30")), 30; "shorter_attempt_timeout")]
#[tokio::test]
async fn should_retry_query_attempts_that_receive_no_response_headers(
    verb: &str,
    endpoint: &str,
    async_execution: bool,
    override_option: Option<(&str, &str)>,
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
    let options: Vec<_> = override_option.into_iter().collect();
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

fn abort_acknowledged() -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_json(json!({"success": true}))
}

async fn mount_poll_outage(
    server: &MockServer,
    abort_response: ResponseTemplate,
) -> (Arc<Notify>, Arc<Notify>) {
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
            abort_response.clone()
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
    let (_, aborted) = mount_poll_outage(&server, abort_acknowledged()).await;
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

#[test_case::test_case(
    abort_acknowledged(), "0", CancellationAbortOutcome::Aborted, 8..38; "acknowledged"
)]
#[test_case::test_case(
    ResponseTemplate::new(200).set_body_json(json!({"success": false})), "0",
    CancellationAbortOutcome::NotRunning, 8..38;
    "query_not_running"
)]
#[test_case::test_case(
    ResponseTemplate::new(400), "0", CancellationAbortOutcome::NotConfirmed, 8..38;
    "abort_rejected"
)]
#[test_case::test_case(
    silent(), "10", CancellationAbortOutcome::NotConfirmed, 18..38; "abort_unanswered"
)]
#[tokio::test]
async fn should_report_the_abort_outcome_when_the_client_deadline_expires(
    abort_response: ResponseTemplate,
    cleanup_wait: &str,
    expected: CancellationAbortOutcome,
    reported_secs: std::ops::Range<u64>,
) {
    let server = MockServer::start().await;
    mount_poll_outage(&server, abort_response).await;
    let (client, request) = statement_request(
        &server,
        &[
            ("query_timeout", "8"),
            ("retry_window", "1"),
            ("retry_max_attempts", "1"),
            ("cleanup_wait", cleanup_wait),
        ],
        None,
        false,
    )
    .await;

    let (error, elapsed) = run_with_virtual_time(
        async move {
            let start = Instant::now();
            let error = client.statement_execute_query(request).await.unwrap_err();
            (error, start.elapsed())
        },
        60,
    )
    .await;

    let ProtoError::Application(error) = error else {
        panic!("expected query timeout, got {error:?}");
    };
    assert_eq!(error.kind, ErrorKind::Timeout as i32);
    assert_eq!(error.sql_state.as_deref(), Some("HYT00"));
    assert_eq!(error.message, "Query timed out after 8s");
    assert_eq!(error.cancellation_abort_outcome, Some(expected as i32));
    assert!(
        reported_secs.contains(&elapsed.as_secs()),
        "the timeout must be reported within {reported_secs:?} seconds: {elapsed:?}"
    );
    server.verify().await;
}

#[tokio::test]
async fn should_abort_an_accepted_statement_when_cancelled_during_a_poll_outage() {
    let server = MockServer::start().await;
    let (polled, aborted) = mount_poll_outage(&server, abort_acknowledged()).await;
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

async fn aborted_request_ids(server: &MockServer) -> Vec<String> {
    server
        .received_requests()
        .await
        .unwrap()
        .iter()
        .filter(|request| request.url.path() == "/queries/v1/abort-request")
        .map(|request| {
            let body: serde_json::Value = request.body_json().unwrap();
            body["requestId"]
                .as_str()
                .expect("every abort must name the requestId it aborts")
                .to_owned()
        })
        .collect()
}

#[test_case::test_case(QueryPath::UntimedStatement, "query_timeout"; "statement")]
#[test_case::test_case(QueryPath::MetadataShow, "request_timeout"; "metadata_show")]
#[tokio::test]
async fn should_report_the_client_deadline_when_cancelled_while_its_abort_is_pending(
    query_path: QueryPath,
    deadline_option: &str,
) {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path(SUBMIT))
        .respond_with(silent())
        .mount(&server)
        .await;
    let aborted = Arc::new(Notify::new());
    let abort_seen = aborted.clone();
    Mock::given(method("POST"))
        .and(path("/queries/v1/abort-request"))
        .respond_with(move |_: &wiremock::Request| {
            abort_seen.notify_one();
            silent()
        })
        .expect(1)
        .mount(&server)
        .await;
    let (client, conn, _) =
        connect_with_options(&server, &[(deadline_option, "8"), ("cleanup_wait", "10")]).await;
    let operation = client.register_operation();

    let (result, elapsed) = run_with_virtual_time(
        async move {
            let start = Instant::now();
            let execute = async {
                match query_path {
                    QueryPath::MetadataShow => client
                        .connection_get_objects_cancellable(
                            operation,
                            ConnectionGetObjectsRequest {
                                conn_handle: Some(conn),
                                depth: 1,
                                ..Default::default()
                            },
                        )
                        .await
                        .map(drop),
                    QueryPath::UntimedStatement | QueryPath::FetchByQueryId => {
                        let request = new_statement(&client, conn, None, false).await;
                        client
                            .statement_execute_query_cancellable(operation, request)
                            .await
                            .map(drop)
                    }
                }
            };
            let cancel = async {
                aborted.notified().await;
                tokio::time::sleep(Duration::from_secs(3)).await;
                client.cancel_operation(operation);
            };
            let (result, ()) = tokio::join!(execute, cancel);
            (result, start.elapsed())
        },
        60,
    )
    .await;

    let Err(ProtoError::Application(error)) = result else {
        panic!("expected query timeout, got {result:?}");
    };
    assert_eq!(error.kind, ErrorKind::Timeout as i32);
    assert_eq!(error.sql_state.as_deref(), Some("HYT00"));
    assert_eq!(error.message, "Query timed out after 8s");
    assert_eq!(
        error.cancellation_abort_outcome,
        Some(CancellationAbortOutcome::NotConfirmed as i32)
    );
    assert!(
        (18..22).contains(&elapsed.as_secs()),
        "a cancel must not extend the abort wait past the deadline plus cleanup_wait: {elapsed:?}"
    );
    let submitted = submit_request_ids(&server).await;
    assert_eq!(aborted_request_ids(&server).await, submitted[..1]);
    server.verify().await;
}

#[test_case::test_case(QueryPath::UntimedStatement, "query_timeout"; "statement")]
#[test_case::test_case(QueryPath::MetadataShow, "request_timeout"; "metadata_show")]
#[tokio::test]
async fn should_send_one_abort_when_a_cancel_lands_before_the_expired_deadline_is_polled(
    query_path: QueryPath,
    deadline_option: &str,
) {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path(SUBMIT))
        .respond_with(silent())
        .mount(&server)
        .await;
    let aborted = Arc::new(Notify::new());
    let abort_seen = aborted.clone();
    Mock::given(method("POST"))
        .and(path("/queries/v1/abort-request"))
        .respond_with(move |_: &wiremock::Request| {
            abort_seen.notify_one();
            abort_acknowledged()
        })
        .expect(1)
        .mount(&server)
        .await;
    let (client, conn, _) =
        connect_with_options(&server, &[(deadline_option, "8"), ("cleanup_wait", "10")]).await;
    let statement = match query_path {
        QueryPath::MetadataShow => None,
        QueryPath::UntimedStatement | QueryPath::FetchByQueryId => {
            Some(new_statement(&client, conn, None, false).await)
        }
    };
    let operation = client.register_operation();

    let result = run_with_virtual_time(
        async move {
            let deadline = Instant::now() + Duration::from_secs(8);
            let execute = async {
                match statement {
                    None => client
                        .connection_get_objects_cancellable(
                            operation,
                            ConnectionGetObjectsRequest {
                                conn_handle: Some(conn),
                                depth: 1,
                                ..Default::default()
                            },
                        )
                        .await
                        .map(drop),
                    Some(request) => client
                        .statement_execute_query_cancellable(operation, request)
                        .await
                        .map(drop),
                }
            };
            let mut execute = std::pin::pin!(execute);
            tokio::select! {
                biased;
                () = tokio::time::sleep_until(deadline) => {}
                result = &mut execute => panic!("the query ended before its deadline: {result:?}"),
            }
            client.cancel_operation(operation);
            aborted.notified().await;
            execute.await
        },
        60,
    )
    .await;

    let Err(ProtoError::Application(error)) = result else {
        panic!("expected query timeout, got {result:?}");
    };
    assert_eq!(error.kind, ErrorKind::Timeout as i32);
    assert_eq!(error.sql_state.as_deref(), Some("HYT00"));
    assert_eq!(error.message, "Query timed out after 8s");
    assert_eq!(
        error.cancellation_abort_outcome,
        Some(CancellationAbortOutcome::Aborted as i32)
    );
    let submitted = submit_request_ids(&server).await;
    assert_eq!(aborted_request_ids(&server).await, submitted[..1]);
    server.verify().await;
}

async fn submit_request_id_of(server: &MockServer, sql: &str) -> String {
    server
        .received_requests()
        .await
        .unwrap()
        .iter()
        .filter(|request| request.url.path() == SUBMIT)
        .find(|request| request.body_json::<serde_json::Value>().unwrap()["sqlText"] == sql)
        .and_then(|request| {
            request
                .url
                .query_pairs()
                .find(|(key, _)| key == "requestId")
                .map(|(_, value)| value.into_owned())
        })
        .unwrap_or_else(|| panic!("no submit carried a requestId for {sql}"))
}

#[tokio::test]
async fn should_report_a_metadata_timeout_by_its_cutoff_when_a_late_cancel_aborts_a_sibling_show() {
    const TIMED_OUT_SHOW: &str = "SHOW SCHEMAS IN DATABASE \"TIMED_OUT\"";
    const POLLING_SHOW: &str = "SHOW SCHEMAS IN DATABASE \"POLLING\"";
    const POLLING_RESULT: &str = "/queries/polling-show/result";
    let server = MockServer::start().await;
    for (sql, response) in [
        (
            "SHOW DATABASES IN ACCOUNT",
            ResponseTemplate::new(200)
                .set_body_json(show_rows(&["name"], json!([["TIMED_OUT"], ["POLLING"]]))),
        ),
        (TIMED_OUT_SHOW, silent()),
        (
            POLLING_SHOW,
            ResponseTemplate::new(200).set_body_json(json!({
                "success": true, "code": "333334",
                "data": {"queryId": "polling-show", "getResultUrl": POLLING_RESULT}
            })),
        ),
    ] {
        Mock::given(method("POST"))
            .and(path(SUBMIT))
            .and(body_partial_json(json!({"sqlText": sql})))
            .respond_with(response)
            .mount(&server)
            .await;
    }
    Mock::given(method("GET"))
        .and(path(POLLING_RESULT))
        .respond_with(silent())
        .mount(&server)
        .await;
    let (aborts_tx, mut aborts) = tokio::sync::mpsc::unbounded_channel();
    Mock::given(method("POST"))
        .and(path("/queries/v1/abort-request"))
        .respond_with(move |request: &wiremock::Request| {
            let body: serde_json::Value = request.body_json().unwrap();
            aborts_tx
                .send(body["requestId"].as_str().unwrap().to_owned())
                .unwrap();
            silent()
        })
        .expect(2)
        .mount(&server)
        .await;
    let cleanup_wait = Duration::from_secs(10);
    let (client, conn, _) =
        connect_with_options(&server, &[("request_timeout", "8"), ("cleanup_wait", "10")]).await;
    let operation = client.register_operation();

    let (result, first_abort, finished, aborted) = run_with_virtual_time(
        async move {
            let execute = client.connection_get_objects_cancellable(
                operation,
                ConnectionGetObjectsRequest {
                    conn_handle: Some(conn),
                    depth: 2,
                    catalog: Some("%".to_owned()),
                    ..Default::default()
                },
            );
            let cancel = async {
                let first = aborts.recv().await.unwrap();
                let first_abort = Instant::now();
                tokio::time::sleep(Duration::from_secs(7)).await;
                client.cancel_operation(operation);
                (first, first_abort)
            };
            let (result, (first, first_abort)) = tokio::join!(execute, cancel);
            let finished = Instant::now();
            let second = aborts.recv().await.unwrap();
            (result, first_abort, finished, [first, second])
        },
        60,
    )
    .await;

    let Err(ProtoError::Application(error)) = result else {
        panic!("expected query timeout, got {result:?}");
    };
    assert_eq!(error.kind, ErrorKind::Timeout as i32);
    assert_eq!(error.sql_state.as_deref(), Some("HYT00"));
    assert_eq!(error.message, "Query timed out after 8s");
    assert_eq!(
        error.cancellation_abort_outcome,
        Some(CancellationAbortOutcome::NotConfirmed as i32)
    );
    let waited = finished.duration_since(first_abort);
    assert!(
        waited <= cleanup_wait,
        "a sibling's abort must not hold the timeout past its deadline plus cleanup_wait: {waited:?}"
    );
    assert_eq!(
        aborted,
        [
            submit_request_id_of(&server, TIMED_OUT_SHOW).await,
            submit_request_id_of(&server, POLLING_SHOW).await,
        ]
    );
    server.verify().await;
}

#[tokio::test]
async fn should_keep_a_buffered_metadata_timeouts_abort_outcome_when_a_late_cancel_arrives() {
    const POLLING_SHOW: &str = "SHOW SCHEMAS IN DATABASE \"POLLING\"";
    const TIMED_OUT_SHOW: &str = "SHOW SCHEMAS IN DATABASE \"TIMED_OUT\"";
    const POLLING_RESULT: &str = "/queries/polling-show/result";
    let server = MockServer::start().await;
    for (sql, response) in [
        (
            "SHOW DATABASES IN ACCOUNT",
            ResponseTemplate::new(200)
                .set_body_json(show_rows(&["name"], json!([["POLLING"], ["TIMED_OUT"]]))),
        ),
        (
            POLLING_SHOW,
            ResponseTemplate::new(200).set_body_json(json!({
                "success": true, "code": "333334",
                "data": {"queryId": "polling-show", "getResultUrl": POLLING_RESULT}
            })),
        ),
        (TIMED_OUT_SHOW, silent()),
    ] {
        Mock::given(method("POST"))
            .and(path(SUBMIT))
            .and(body_partial_json(json!({"sqlText": sql})))
            .respond_with(response)
            .mount(&server)
            .await;
    }
    Mock::given(method("GET"))
        .and(path(POLLING_RESULT))
        .respond_with(silent())
        .mount(&server)
        .await;
    let (aborts_tx, mut aborts) = tokio::sync::mpsc::unbounded_channel();
    let abort_count = AtomicUsize::new(0);
    Mock::given(method("POST"))
        .and(path("/queries/v1/abort-request"))
        .respond_with(move |request: &wiremock::Request| {
            let body: serde_json::Value = request.body_json().unwrap();
            aborts_tx
                .send(body["requestId"].as_str().unwrap().to_owned())
                .unwrap();
            match abort_count.fetch_add(1, Ordering::SeqCst) {
                0 => abort_acknowledged(),
                _ => silent(),
            }
        })
        .expect(2)
        .mount(&server)
        .await;
    let (client, conn, _) =
        connect_with_options(&server, &[("request_timeout", "8"), ("cleanup_wait", "10")]).await;
    let operation = client.register_operation();

    let (result, aborted) = run_with_virtual_time(
        async move {
            let execute = client.connection_get_objects_cancellable(
                operation,
                ConnectionGetObjectsRequest {
                    conn_handle: Some(conn),
                    depth: 2,
                    catalog: Some("%".to_owned()),
                    ..Default::default()
                },
            );
            let cancel = async {
                let first = aborts.recv().await.unwrap();
                tokio::time::sleep(Duration::from_secs(2)).await;
                client.cancel_operation(operation);
                first
            };
            let (result, first) = tokio::join!(execute, cancel);
            let second = aborts.recv().await.unwrap();
            (result, [first, second])
        },
        60,
    )
    .await;

    let Err(ProtoError::Application(error)) = result else {
        panic!("expected query timeout, got {result:?}");
    };
    assert_eq!(error.kind, ErrorKind::Timeout as i32);
    assert_eq!(error.sql_state.as_deref(), Some("HYT00"));
    assert_eq!(error.message, "Query timed out after 8s");
    assert_eq!(
        error.cancellation_abort_outcome,
        Some(CancellationAbortOutcome::Aborted as i32)
    );
    assert_eq!(
        aborted,
        [
            submit_request_id_of(&server, TIMED_OUT_SHOW).await,
            submit_request_id_of(&server, POLLING_SHOW).await,
        ]
    );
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

#[test_case::test_case(&[("retry_window", "0")], false; "disabled_retry_window")]
#[test_case::test_case(&[], false; "python_default")]
#[test_case::test_case(&[("retry_window", "0")], true; "execute_async")]
#[tokio::test]
async fn should_retry_a_silent_submit_past_the_default_attempt_limit_without_a_retry_window(
    window: &[(&str, &str)],
    execute_async: bool,
) {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path(SUBMIT))
        .respond_with(silent())
        .with_priority(1)
        .up_to_n_times(20)
        .expect(20)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path(SUBMIT))
        .respond_with(result())
        .expect(1)
        .mount(&server)
        .await;
    let options: Vec<_> = window
        .iter()
        .copied()
        .chain([("retry_timeout", "10")])
        .collect();
    let (client, request) = statement_request(&server, &options, None, false).await;

    run_with_virtual_time(
        async move {
            if execute_async {
                client
                    .statement_execute_async(StatementExecuteAsyncRequest {
                        stmt_handle: request.stmt_handle,
                        bindings: None,
                    })
                    .await
                    .map(drop)
            } else {
                client.statement_execute_query(request).await.map(drop)
            }
            .expect("the submit must succeed once Snowflake answers");
        },
        1200,
    )
    .await;

    server.verify().await;
    let request_ids = submit_request_ids(&server).await;
    assert_eq!(request_ids.len(), 21);
    assert!(
        request_ids.iter().all(|id| *id == request_ids[0]),
        "every retry must reuse the first requestId: {request_ids:?}"
    );
}

#[tokio::test]
async fn should_stop_a_python_default_submit_at_an_explicit_attempt_limit() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path(SUBMIT))
        .respond_with(ResponseTemplate::new(503))
        .expect(5)
        .mount(&server)
        .await;
    let (client, request) = statement_request(
        &server,
        &[
            ("retry_max_attempts", "5"),
            ("retry_backoff_base_ms", "1000"),
            ("retry_backoff_cap_ms", "1000"),
            ("retry_backoff_jitter", "none"),
        ],
        None,
        false,
    )
    .await;

    let result = run_with_virtual_time(
        async move { client.statement_execute_query(request).await },
        60,
    )
    .await;

    let Err(ProtoError::Application(_)) = result else {
        panic!("expected the attempt limit to end the submission, got {result:?}");
    };
    server.verify().await;
}

#[test_case::test_case(WrapperPresets::jdbc(), &[], None, 300; "default_window")]
#[test_case::test_case(
    WrapperPresets::python(), &[("retry_window", "60"), ("query_timeout", "600")], None, 60;
    "explicit_window_with_a_longer_query_timeout"
)]
#[test_case::test_case(
    WrapperPresets::python(), &[("retry_window", "60")], Some(600), 60;
    "explicit_window_with_a_longer_statement_timeout"
)]
#[tokio::test]
async fn should_fail_a_silent_submit_when_the_retry_window_closes(
    wrapper_presets: WrapperPresets,
    window: &[(&str, &str)],
    timeout_seconds: Option<u32>,
    window_secs: u64,
) {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path(SUBMIT))
        .respond_with(silent())
        .mount(&server)
        .await;
    let options: Vec<_> = window
        .iter()
        .copied()
        .chain([("retry_timeout", "10")])
        .collect();
    let (client, request) =
        preset_statement_request(wrapper_presets, &server, &options, timeout_seconds).await;

    let (error, elapsed) = run_with_virtual_time(
        async move {
            let start = Instant::now();
            let error = client.statement_execute_query(request).await.unwrap_err();
            (error, start.elapsed())
        },
        window_secs + 100,
    )
    .await;

    let ProtoError::Application(error) = error else {
        panic!("expected retry deadline error, got {error:?}");
    };
    assert!(
        error.error_trace.iter().any(|entry| {
            entry.message.contains("deadline exceeded after")
                && entry.message.contains("last status transport error")
        }),
        "{error:?}"
    );
    assert!(
        elapsed >= Duration::from_secs(window_secs - 30)
            && elapsed < Duration::from_secs(window_secs + 20),
        "the final 10-second attempt must start near the end of the {window_secs}-second window: {elapsed:?}"
    );
    let submits = submit_request_ids(&server).await.len();
    assert!(
        (2..16).contains(&submits),
        "the retry window, not the attempt limit, must end the submission: {submits} submits"
    );
}

#[test_case::test_case("400", None, "Query timed out after 400s"; "query_timeout")]
#[test_case::test_case(
    "0", Some(340), "Query timed out after 400s (340s statement timeout plus client grace)";
    "statement_timeout"
)]
#[tokio::test]
async fn should_keep_retrying_a_silent_submit_until_the_client_deadline(
    query_timeout: &str,
    timeout_seconds: Option<u32>,
    expected_message: &str,
) {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path(SUBMIT))
        .respond_with(silent())
        .mount(&server)
        .await;
    let aborted = Arc::new(Notify::new());
    let abort_seen = aborted.clone();
    Mock::given(method("POST"))
        .and(path("/queries/v1/abort-request"))
        .and(body_partial_json(json!({"sqlText": SQL})))
        .respond_with(move |_: &wiremock::Request| {
            abort_seen.notify_one();
            abort_acknowledged()
        })
        .expect(1)
        .mount(&server)
        .await;
    let (client, request) = preset_statement_request(
        WrapperPresets::jdbc(),
        &server,
        &[("query_timeout", query_timeout), ("retry_timeout", "10")],
        timeout_seconds,
    )
    .await;

    let expected_message = expected_message.to_owned();
    let elapsed = run_with_virtual_time(
        async move {
            let start = Instant::now();
            let error = client.statement_execute_query(request).await.unwrap_err();
            let ProtoError::Application(error) = error else {
                panic!("expected query timeout, got {error:?}");
            };
            assert_eq!(error.kind, ErrorKind::Timeout as i32);
            assert_eq!(error.message, expected_message);
            assert_eq!(
                error.cancellation_abort_outcome,
                Some(CancellationAbortOutcome::Aborted as i32)
            );
            aborted.notified().await;
            start.elapsed()
        },
        500,
    )
    .await;

    assert!(
        elapsed >= Duration::from_secs(400) && elapsed < Duration::from_secs(405),
        "the client deadline, not the 300-second retry window, must end the submission: {elapsed:?}"
    );
    server.verify().await;
}

async fn run_query_path(
    query_path: QueryPath,
    client: DatabaseDriverClient,
    conn: ConnectionHandle,
) -> Result<(), ProtoError<DriverException>> {
    match query_path {
        QueryPath::FetchByQueryId => client
            .connection_get_query_result(ConnectionGetQueryResultRequest {
                conn_handle: Some(conn),
                query_id: "mock-query".to_owned(),
            })
            .await
            .map(drop),
        QueryPath::UntimedStatement => {
            let request = new_statement(&client, conn, None, false).await;
            client.statement_execute_query(request).await.map(drop)
        }
        QueryPath::MetadataShow => client
            .connection_get_objects(ConnectionGetObjectsRequest {
                conn_handle: Some(conn),
                depth: 1,
                ..Default::default()
            })
            .await
            .map(drop),
    }
}

#[test_case::test_case(QueryPath::FetchByQueryId; "fetch_by_query_id")]
#[test_case::test_case(QueryPath::MetadataShow; "metadata_show")]
#[tokio::test]
async fn should_stop_result_retries_at_the_default_attempt_limit_without_a_retry_window(
    query_path: QueryPath,
) {
    let server = MockServer::start().await;
    if let QueryPath::MetadataShow = query_path {
        mount_accepted(&server).await;
    }
    Mock::given(method("GET"))
        .and(path(RESULT))
        .respond_with(ResponseTemplate::new(503))
        .expect(16)
        .mount(&server)
        .await;
    let (client, conn, _) = connect_with_options(
        &server,
        &[
            ("retry_window", "0"),
            ("retry_backoff_base_ms", "1000"),
            ("retry_backoff_cap_ms", "1000"),
            ("retry_backoff_jitter", "none"),
        ],
    )
    .await;

    let result = run_with_virtual_time(run_query_path(query_path, client, conn), 60).await;

    let Err(ProtoError::Application(_)) = result else {
        panic!("expected the retry loop to give up, got {result:?}");
    };
    server.verify().await;
}

#[test_case::test_case(
    QueryPath::FetchByQueryId, WrapperPresets::python(), &[("request_timeout", "60")], 60;
    "fetch_by_query_id_python_default"
)]
#[test_case::test_case(
    QueryPath::FetchByQueryId, WrapperPresets::jdbc(), &[("request_timeout", "60")], 60;
    "fetch_by_query_id_shorter_request_timeout_than_the_default_window"
)]
#[test_case::test_case(
    QueryPath::FetchByQueryId, WrapperPresets::python(), &[("retry_window", "30")], 30;
    "fetch_by_query_id_shorter_explicit_retry_window"
)]
#[test_case::test_case(
    QueryPath::MetadataShow, WrapperPresets::python(), &[("request_timeout", "60")], 60;
    "metadata_show_python_default"
)]
#[tokio::test]
async fn should_stop_result_retries_when_the_request_timeout_closes(
    query_path: QueryPath,
    wrapper_presets: WrapperPresets,
    settings: &[(&str, &str)],
    window_secs: u64,
) {
    let server = MockServer::start().await;
    if let QueryPath::MetadataShow = query_path {
        mount_accepted(&server).await;
    }
    Mock::given(method("GET"))
        .and(path(RESULT))
        .respond_with(ResponseTemplate::new(503))
        .mount(&server)
        .await;
    let options: Vec<_> = settings
        .iter()
        .copied()
        .chain([
            ("retry_backoff_base_ms", "10000"),
            ("retry_backoff_cap_ms", "10000"),
            ("retry_backoff_jitter", "none"),
        ])
        .collect();
    let (client, conn, _) = connect_with_presets(&server, &options, wrapper_presets).await;

    let (result, elapsed) = run_with_virtual_time(
        async move {
            let start = Instant::now();
            let result = run_query_path(query_path, client, conn).await;
            (result, start.elapsed())
        },
        300,
    )
    .await;

    let Err(ProtoError::Application(_)) = result else {
        panic!("expected the retry window to end the result request, got {result:?}");
    };
    assert!(
        elapsed >= Duration::from_secs(window_secs - 15)
            && elapsed < Duration::from_secs(window_secs + 5),
        "the {window_secs}-second window must end the result request: {elapsed:?}"
    );
    let polls = server
        .received_requests()
        .await
        .unwrap()
        .iter()
        .filter(|request| request.url.path() == RESULT)
        .count();
    assert!(
        polls < 16,
        "the window, not the attempt limit, must end the result request: {polls} polls"
    );
}

fn login_body() -> serde_json::Value {
    json!({
        "success": true,
        "data": {
            "token": "mock_session_token",
            "masterToken": "mock_master_token",
            "sessionId": 12345,
            "validityInSeconds": 3600,
            "masterValidityInSeconds": 14400,
            "parameters": [],
            "sessionInfo": {
                "databaseName": "test_database",
                "schemaName": "test_schema",
                "warehouseName": "test_warehouse",
                "roleName": "test_role"
            }
        }
    })
}

async fn read_request_head(stream: &mut TcpStream) -> String {
    let mut request = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
        let read = stream.read(&mut chunk).await.unwrap_or(0);
        if read == 0 {
            return String::from_utf8_lossy(&request).into_owned();
        }
        request.extend_from_slice(&chunk[..read]);
        let Some(head_end) = request.windows(4).position(|bytes| bytes == b"\r\n\r\n") else {
            continue;
        };
        let head = String::from_utf8_lossy(&request[..head_end]).into_owned();
        let body_length = head
            .lines()
            .find_map(|line| {
                let (name, value) = line.split_once(':')?;
                name.eq_ignore_ascii_case("content-length")
                    .then(|| value.trim().parse::<usize>().ok())?
            })
            .unwrap_or(0);
        if request.len() >= head_end + 4 + body_length {
            return head;
        }
    }
}

async fn serve_held_result(
    mut stream: TcpStream,
    result: serde_json::Value,
    hold: Duration,
    polls: Arc<AtomicUsize>,
) {
    let head = read_request_head(&mut stream).await;
    let (status, body) = if head.starts_with("POST /session/v1/login-request") {
        ("200 OK", login_body())
    } else if head.starts_with(&format!("POST {SUBMIT}")) {
        ("200 OK", accepted_body())
    } else if head.starts_with(&format!("GET {RESULT}")) {
        if polls.fetch_add(1, Ordering::SeqCst) == 0 {
            ("503 Service Unavailable", json!({}))
        } else {
            tokio::time::sleep(hold).await;
            ("200 OK", result)
        }
    } else {
        ("200 OK", json!({"success": true}))
    };
    let body = body.to_string();
    let response = format!(
        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = stream.write_all(response.as_bytes()).await;
    let _ = stream.shutdown().await;
}

async fn accept_held_results(
    listener: TcpListener,
    result: serde_json::Value,
    hold: Duration,
    polls: Arc<AtomicUsize>,
    mut shutdown: oneshot::Receiver<()>,
) -> std::io::Result<()> {
    let mut connections = JoinSet::new();
    loop {
        tokio::select! {
            accepted = listener.accept() => {
                let (stream, _) = accepted?;
                connections.spawn(serve_held_result(
                    stream,
                    result.clone(),
                    hold,
                    polls.clone(),
                ));
            }
            Some(served) = connections.join_next() => served.map_err(std::io::Error::other)?,
            _ = &mut shutdown => break,
        }
    }
    connections.abort_all();
    while let Some(served) = connections.join_next().await {
        match served {
            Err(error) if error.is_cancelled() => {}
            served => served.map_err(std::io::Error::other)?,
        }
    }
    Ok(())
}

struct HeldResultServer {
    url: String,
    polls: Arc<AtomicUsize>,
    shutdown: oneshot::Sender<()>,
    accept_loop: AbortOnDropHandle<std::io::Result<()>>,
}

impl HeldResultServer {
    async fn start(result: serde_json::Value, hold: Duration) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let polls = Arc::new(AtomicUsize::new(0));
        let (shutdown, stopped) = oneshot::channel();
        let accept_loop = AbortOnDropHandle::new(tokio::spawn(accept_held_results(
            listener,
            result,
            hold,
            polls.clone(),
            stopped,
        )));
        Self {
            url,
            polls,
            shutdown,
            accept_loop,
        }
    }

    async fn stop(self) -> usize {
        let _ = self.shutdown.send(());
        match self.accept_loop.await {
            Ok(Ok(())) => {}
            outcome => panic!("the held-result server failed: {outcome:?}"),
        }
        self.polls.load(Ordering::SeqCst)
    }
}

async fn run_held_result_poll(
    query_path: QueryPath,
    hold: Duration,
) -> (Result<(), ProtoError<DriverException>>, Duration, usize) {
    let result = match query_path {
        QueryPath::MetadataShow => show_rows(&["name"], json!([["HELD"]])),
        QueryPath::UntimedStatement | QueryPath::FetchByQueryId => result_body(),
    };
    let server = HeldResultServer::start(result, hold).await;
    let (client, conn, _) = connect_to(
        &server.url,
        &[
            ("retry_window", "2"),
            ("retry_timeout", "60"),
            ("retry_backoff_base_ms", "250"),
            ("retry_backoff_cap_ms", "250"),
            ("retry_backoff_jitter", "none"),
        ],
    )
    .await;

    let (result, elapsed) = run_with_virtual_time(
        async move {
            let start = Instant::now();
            let result = run_query_path(query_path, client, conn).await;
            (result, start.elapsed())
        },
        120,
    )
    .await;
    (result, elapsed, server.stop().await)
}

#[test_case::test_case(QueryPath::UntimedStatement; "untimed_and_uncancellable_statement")]
#[test_case::test_case(QueryPath::FetchByQueryId; "fetch_by_query_id")]
#[test_case::test_case(QueryPath::MetadataShow; "metadata_show")]
#[tokio::test]
async fn should_keep_the_full_attempt_timeout_for_a_late_result_poll(query_path: QueryPath) {
    let (result, elapsed, polls) = run_held_result_poll(query_path, Duration::from_secs(45)).await;

    result.expect("a result request admitted in the window must keep its 60-second timeout");
    assert!(
        elapsed >= Duration::from_secs(45) && elapsed < Duration::from_secs(50),
        "{elapsed:?}"
    );
    assert_eq!(polls, 2);
}

#[test_case::test_case(QueryPath::UntimedStatement; "untimed_and_uncancellable_statement")]
#[test_case::test_case(QueryPath::FetchByQueryId; "fetch_by_query_id")]
#[test_case::test_case(QueryPath::MetadataShow; "metadata_show")]
#[tokio::test]
async fn should_fail_a_late_result_poll_held_past_the_attempt_timeout(query_path: QueryPath) {
    let (result, elapsed, polls) = run_held_result_poll(query_path, Duration::from_secs(90)).await;

    let Err(ProtoError::Application(_)) = result else {
        panic!("expected the 60-second attempt timeout to fail the request, got {result:?}");
    };
    assert!(
        elapsed >= Duration::from_secs(60) && elapsed < Duration::from_secs(65),
        "{elapsed:?}"
    );
    assert_eq!(polls, 2);
}
