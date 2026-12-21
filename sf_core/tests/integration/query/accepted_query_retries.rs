use super::get_objects::{connect_to, connect_with_options, connect_with_presets, show_rows};
use crate::common::test_server::run_with_virtual_time;
use proto_utils::ProtoError;
use serde_json::json;
use sf_core::config::ParamKey;
use sf_core::config::param_names;
use sf_core::protobuf::apis::database_driver_v1::{DatabaseDriverClient, WrapperPresets};
use sf_core::protobuf::generated::database_driver_v1::*;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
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
    options: &[(ParamKey, &str)],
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
    options: &[(ParamKey, &str)],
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
                    param_names::ASYNC_EXECUTION.into(),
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
#[test_case::test_case("GET", RESULT, false, Some((param_names::QUERY_READ_TIMEOUT, "90")), 90; "explicit_read_timeout")]
#[test_case::test_case("GET", RESULT, false, Some((param_names::RETRY_TIMEOUT, "90")), 60; "read_timeout_with_attempt_timeout")]
#[test_case::test_case("GET", RESULT, false, Some((param_names::RETRY_TIMEOUT, "30")), 30; "shorter_attempt_timeout")]
#[tokio::test]
async fn should_retry_query_attempts_that_receive_no_response_headers(
    verb: &str,
    endpoint: &str,
    async_execution: bool,
    override_option: Option<(ParamKey, &str)>,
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
            (param_names::QUERY_TIMEOUT, "720"),
            (param_names::RETRY_WINDOW, "2"),
            (param_names::RETRY_MAX_ATTEMPTS, "1"),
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
        statement_request(&server, &[(param_names::QUERY_TIMEOUT, "30")], None, false).await;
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
            (param_names::QUERY_TIMEOUT, query_timeout),
            (param_names::RETRY_WINDOW, "1"),
            (param_names::RETRY_MAX_ATTEMPTS, "1"),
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
            (param_names::QUERY_TIMEOUT, "8"),
            (param_names::RETRY_WINDOW, "1"),
            (param_names::RETRY_MAX_ATTEMPTS, "1"),
            (param_names::CLEANUP_WAIT, cleanup_wait),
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
        &[
            (param_names::RETRY_WINDOW, "1"),
            (param_names::RETRY_MAX_ATTEMPTS, "1"),
        ],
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

#[test_case::test_case(QueryPath::UntimedStatement, param_names::QUERY_TIMEOUT; "statement")]
#[test_case::test_case(QueryPath::MetadataShow, param_names::REQUEST_TIMEOUT; "metadata_show")]
#[tokio::test]
async fn should_report_the_client_deadline_when_cancelled_while_its_abort_is_pending(
    query_path: QueryPath,
    deadline_option: ParamKey,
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
    let (client, conn, _) = connect_with_options(
        &server,
        &[(deadline_option, "8"), (param_names::CLEANUP_WAIT, "10")],
    )
    .await;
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

#[test_case::test_case(QueryPath::UntimedStatement, param_names::QUERY_TIMEOUT; "statement")]
#[test_case::test_case(QueryPath::MetadataShow, param_names::REQUEST_TIMEOUT; "metadata_show")]
#[tokio::test]
async fn should_send_one_abort_when_a_cancel_lands_before_the_expired_deadline_is_polled(
    query_path: QueryPath,
    deadline_option: ParamKey,
) {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path(SUBMIT))
        .respond_with(silent())
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/queries/v1/abort-request"))
        .respond_with(abort_acknowledged())
        .expect(1)
        .mount(&server)
        .await;
    let (client, conn, _) = connect_with_options(
        &server,
        &[(deadline_option, "8"), (param_names::CLEANUP_WAIT, "10")],
    )
    .await;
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

#[derive(Clone, Copy)]
enum SchemaShow {
    Polling,
    Silent,
    Failing,
}

fn schema_show(database: &str) -> String {
    format!("SHOW SCHEMAS IN DATABASE \"{database}\"")
}

fn schemas_of_every_database(conn: ConnectionHandle) -> ConnectionGetObjectsRequest {
    ConnectionGetObjectsRequest {
        conn_handle: Some(conn),
        depth: 2,
        catalog: Some("%".to_owned()),
        ..Default::default()
    }
}

/// Mounts the `SHOW SCHEMAS` of each database, listed by `SHOW DATABASES` in
/// the given order. A `Polling` SHOW is accepted and its result polls never
/// answer; a `Silent` SHOW's submission never answers; a `Failing` SHOW fails
/// with a SQL compilation error once the submission of every other SHOW has
/// reached the server, and answers 503 before, which the driver retries, so
/// the failure always leaves the other SHOWs running on the server.
async fn mount_schema_shows(server: &MockServer, databases: &[(&str, SchemaShow)]) {
    let names: Vec<_> = databases.iter().map(|(name, _)| json!([name])).collect();
    Mock::given(method("POST"))
        .and(path(SUBMIT))
        .and(body_partial_json(
            json!({"sqlText": "SHOW DATABASES IN ACCOUNT"}),
        ))
        .respond_with(ResponseTemplate::new(200).set_body_json(show_rows(&["name"], json!(names))))
        .mount(server)
        .await;
    let submitted: Arc<Vec<AtomicBool>> =
        Arc::new(databases.iter().map(|_| AtomicBool::new(false)).collect());
    for (index, (database, show)) in databases.iter().enumerate() {
        let response = match show {
            SchemaShow::Polling => {
                let result_url = format!("/queries/{database}/result");
                Mock::given(method("GET"))
                    .and(path(result_url.as_str()))
                    .respond_with(silent())
                    .mount(server)
                    .await;
                ResponseTemplate::new(200).set_body_json(json!({
                    "success": true, "code": "333334",
                    "data": {"queryId": database, "getResultUrl": result_url}
                }))
            }
            SchemaShow::Silent => silent(),
            SchemaShow::Failing => ResponseTemplate::new(200).set_body_json(json!({
                "success": false, "code": "001003", "message": "SQL compilation error",
                "data": {"sqlState": "42000", "queryId": database}
            })),
        };
        let gated = matches!(show, SchemaShow::Failing);
        let submitted = Arc::clone(&submitted);
        Mock::given(method("POST"))
            .and(path(SUBMIT))
            .and(body_partial_json(json!({"sqlText": schema_show(database)})))
            .respond_with(move |_: &wiremock::Request| {
                submitted[index].store(true, Ordering::SeqCst);
                if gated && !submitted.iter().all(|show| show.load(Ordering::SeqCst)) {
                    return ResponseTemplate::new(503);
                }
                response.clone()
            })
            .mount(server)
            .await;
    }
}

/// Mounts the abort endpoint, expecting `expected` aborts. Aborts of the
/// `acknowledged` statements are acknowledged; the others never answer. Yields
/// the request id of each abort as it arrives.
async fn mount_aborts_by_sql(
    server: &MockServer,
    acknowledged: &[String],
    expected: u64,
) -> tokio::sync::mpsc::UnboundedReceiver<String> {
    let (aborts_tx, aborts) = tokio::sync::mpsc::unbounded_channel();
    let acknowledged = acknowledged.to_vec();
    Mock::given(method("POST"))
        .and(path("/queries/v1/abort-request"))
        .respond_with(move |request: &wiremock::Request| {
            let body: serde_json::Value = request.body_json().unwrap();
            aborts_tx
                .send(body["requestId"].as_str().unwrap().to_owned())
                .unwrap();
            if acknowledged
                .iter()
                .any(|sql| body["sqlText"] == sql.as_str())
            {
                abort_acknowledged()
            } else {
                silent()
            }
        })
        .expect(expected)
        .mount(server)
        .await;
    aborts
}

fn sorted(mut request_ids: Vec<String>) -> Vec<String> {
    request_ids.sort();
    request_ids
}

async fn submit_request_ids_of(server: &MockServer, databases: &[&str]) -> Vec<String> {
    let mut request_ids = Vec::new();
    for database in databases {
        request_ids.push(submit_request_id_of(server, &schema_show(database)).await);
    }
    sorted(request_ids)
}

#[tokio::test]
async fn should_report_the_first_metadata_timeout_by_its_cutoff_when_a_cancel_arrives_during_its_abort_wait()
 {
    let server = MockServer::start().await;
    mount_schema_shows(
        &server,
        &[
            ("TIMED_OUT", SchemaShow::Silent),
            ("POLLING", SchemaShow::Polling),
        ],
    )
    .await;
    let mut aborts = mount_aborts_by_sql(&server, &[], 2).await;
    let cleanup_wait = Duration::from_secs(10);
    let (client, conn, _) = connect_with_options(
        &server,
        &[
            (param_names::REQUEST_TIMEOUT, "8"),
            (param_names::CLEANUP_WAIT, "10"),
        ],
    )
    .await;
    let operation = client.register_operation();

    let (result, first_abort, finished, aborted) = run_with_virtual_time(
        async move {
            let execute = client
                .connection_get_objects_cancellable(operation, schemas_of_every_database(conn));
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
            (result, first_abort, finished, vec![first, second])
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
        "a cancel during the abort wait must not hold the timeout past its deadline plus cleanup_wait: {waited:?}"
    );
    assert_eq!(
        sorted(aborted),
        submit_request_ids_of(&server, &["TIMED_OUT", "POLLING"]).await
    );
    server.verify().await;
}

#[test_case::test_case(
    "TIMED_OUT", CancellationAbortOutcome::Aborted; "its_own_abort_acknowledged"
)]
#[test_case::test_case(
    "POLLING", CancellationAbortOutcome::NotConfirmed; "only_the_sibling_abort_acknowledged"
)]
#[tokio::test]
async fn should_report_a_metadata_timeout_listed_after_a_polling_show_with_its_own_abort_outcome_when_a_cancel_follows(
    acknowledged: &str,
    outcome: CancellationAbortOutcome,
) {
    let server = MockServer::start().await;
    mount_schema_shows(
        &server,
        &[
            ("POLLING", SchemaShow::Polling),
            ("TIMED_OUT", SchemaShow::Silent),
        ],
    )
    .await;
    let mut aborts = mount_aborts_by_sql(&server, &[schema_show(acknowledged)], 2).await;
    let (client, conn, _) = connect_with_options(
        &server,
        &[
            (param_names::REQUEST_TIMEOUT, "8"),
            (param_names::CLEANUP_WAIT, "10"),
        ],
    )
    .await;
    let operation = client.register_operation();

    let (result, waited, aborted) = run_with_virtual_time(
        async move {
            let execute = client
                .connection_get_objects_cancellable(operation, schemas_of_every_database(conn));
            let cancel = async {
                let first = aborts.recv().await.unwrap();
                let first_abort = Instant::now();
                tokio::time::sleep(Duration::from_secs(2)).await;
                client.cancel_operation(operation);
                (first, first_abort)
            };
            let (result, (first, first_abort)) = tokio::join!(execute, cancel);
            let waited = first_abort.elapsed();
            let second = aborts.recv().await.unwrap();
            (result, waited, vec![first, second])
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
    assert_eq!(error.cancellation_abort_outcome, Some(outcome as i32));
    assert!(
        waited <= Duration::from_secs(10),
        "the timeout must return by its deadline plus cleanup_wait: {waited:?}"
    );
    assert_eq!(
        sorted(aborted),
        submit_request_ids_of(&server, &["POLLING", "TIMED_OUT"]).await
    );
    server.verify().await;
}

async fn get_objects(
    client: &DatabaseDriverClient,
    cancellable: bool,
    request: ConnectionGetObjectsRequest,
) -> Result<(), ProtoError<DriverException>> {
    if cancellable {
        let operation = client.register_operation();
        client
            .connection_get_objects_cancellable(operation, request)
            .await
            .map(drop)
    } else {
        client.connection_get_objects(request).await.map(drop)
    }
}

#[test_case::test_matrix(["10", "0"], [false, true])]
#[tokio::test]
async fn should_return_a_failed_metadata_show_at_once_and_abort_the_sibling_it_leaves_running(
    cleanup_wait: &str,
    cancellable: bool,
) {
    let server = MockServer::start().await;
    mount_schema_shows(
        &server,
        &[
            ("FAILING", SchemaShow::Failing),
            ("RUNNING", SchemaShow::Polling),
        ],
    )
    .await;
    let mut aborts = mount_aborts_by_sql(&server, &[schema_show("RUNNING")], 1).await;
    let (client, conn, _) =
        connect_with_options(&server, &[(param_names::CLEANUP_WAIT, cleanup_wait)]).await;

    let (result, elapsed, aborted) = run_with_virtual_time(
        async move {
            let started = Instant::now();
            let result = get_objects(&client, cancellable, schemas_of_every_database(conn)).await;
            let elapsed = started.elapsed();
            let aborted = tokio::time::timeout(Duration::from_secs(5), aborts.recv())
                .await
                .expect("the sibling left running must be aborted at once");
            (result, elapsed, aborted)
        },
        30,
    )
    .await;

    let Err(ProtoError::Application(error)) = result else {
        panic!("expected the failed SHOW's error, got {result:?}");
    };
    assert_eq!(error.vendor_code, Some(1003));
    assert_eq!(error.sql_state.as_deref(), Some("42000"));
    assert_eq!(error.cancellation_abort_outcome, None);
    assert!(
        elapsed < Duration::from_secs(5),
        "the error must not wait for the sibling's abort: {elapsed:?}"
    );
    assert_eq!(
        aborted,
        Some(submit_request_id_of(&server, &schema_show("RUNNING")).await)
    );
    server.verify().await;
}

#[test_case::test_matrix(["10", "0"], [false, true])]
#[tokio::test]
async fn should_return_a_failed_metadata_show_at_once_when_a_slower_show_is_listed_before_it(
    cleanup_wait: &str,
    cancellable: bool,
) {
    let server = MockServer::start().await;
    mount_schema_shows(
        &server,
        &[
            ("SLOW", SchemaShow::Polling),
            ("FAILING", SchemaShow::Failing),
        ],
    )
    .await;
    let mut aborts = mount_aborts_by_sql(&server, &[], 1).await;
    let (client, conn, _) = connect_with_options(
        &server,
        &[
            (param_names::REQUEST_TIMEOUT, "20"),
            (param_names::CLEANUP_WAIT, cleanup_wait),
        ],
    )
    .await;

    let (result, elapsed, aborted) = run_with_virtual_time(
        async move {
            let started = Instant::now();
            let result = get_objects(&client, cancellable, schemas_of_every_database(conn)).await;
            let elapsed = started.elapsed();
            let aborted = tokio::time::timeout(Duration::from_secs(5), aborts.recv())
                .await
                .expect("the slower SHOW left running must be aborted at once");
            (result, elapsed, aborted)
        },
        60,
    )
    .await;

    let Err(ProtoError::Application(error)) = result else {
        panic!("expected the failed SHOW's error, got {result:?}");
    };
    assert_eq!(error.vendor_code, Some(1003), "unexpected error: {error:?}");
    assert_eq!(error.sql_state.as_deref(), Some("42000"));
    assert_eq!(error.cancellation_abort_outcome, None);
    assert!(
        elapsed < Duration::from_secs(5),
        "the error must not wait for the SHOW listed before it: {elapsed:?}"
    );
    assert_eq!(
        aborted,
        Some(submit_request_id_of(&server, &schema_show("SLOW")).await)
    );
    server.verify().await;
}

#[tokio::test]
async fn should_keep_a_serialized_session_until_a_timed_out_commit_settles_its_abort() {
    let server = MockServer::start().await;
    let commit_submitted = Arc::new(Notify::new());
    let submitted = commit_submitted.clone();
    Mock::given(method("POST"))
        .and(path(SUBMIT))
        .and(body_partial_json(json!({"sqlText": "COMMIT"})))
        .respond_with(move |_: &wiremock::Request| {
            submitted.notify_one();
            silent()
        })
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path(SUBMIT))
        .and(body_partial_json(json!({"sqlText": SQL})))
        .respond_with(result())
        .expect(1)
        .mount(&server)
        .await;
    let mut aborts = mount_aborts_by_sql(&server, &[], 1).await;
    let (client, conn, _) = connect_with_presets(
        &server,
        &[
            (param_names::REQUEST_TIMEOUT, "8"),
            (param_names::CLEANUP_WAIT, "10"),
        ],
        WrapperPresets {
            serialize_session_operations: true,
            ..WrapperPresets::default()
        },
    )
    .await;
    let request = new_statement(&client, conn, None, false).await;

    let ((committed, commit_settled), (selected, select_settled)) = run_with_virtual_time(
        async move {
            let started = Instant::now();
            let commit = async {
                let result = client
                    .connection_commit(ConnectionCommitRequest {
                        conn_handle: Some(conn),
                    })
                    .await;
                (result, started.elapsed())
            };
            let select = async {
                commit_submitted.notified().await;
                let result = client.statement_execute_query(request).await;
                (result, started.elapsed())
            };
            tokio::join!(commit, select)
        },
        60,
    )
    .await;

    let Err(ProtoError::Application(error)) = committed else {
        panic!("expected the COMMIT to time out, got {committed:?}");
    };
    assert_eq!(error.kind, ErrorKind::Timeout as i32, "{error:?}");
    assert_eq!(
        error.cancellation_abort_outcome,
        Some(CancellationAbortOutcome::NotConfirmed as i32)
    );
    assert!(
        commit_settled >= Duration::from_secs(18),
        "the COMMIT must wait for its abort: {commit_settled:?}"
    );
    selected.expect("the queued statement must run once the COMMIT settles");
    assert!(
        select_settled >= commit_settled,
        "the queued statement must not run before the COMMIT settles: \
         statement at {select_settled:?}, COMMIT at {commit_settled:?}"
    );
    assert!(aborts.try_recv().is_ok());
    server.verify().await;
}

#[derive(Clone, Copy, Debug)]
enum MetadataEnd {
    FailedShow,
    Timeout,
}

#[test_case::test_case(MetadataEnd::FailedShow; "failed_show")]
#[test_case::test_case(MetadataEnd::Timeout; "timeout")]
#[tokio::test]
async fn should_keep_a_serialized_session_until_the_abort_of_a_show_the_metadata_call_dropped_reaches_its_cutoff(
    end: MetadataEnd,
) {
    let server = MockServer::start().await;
    let (ending, expected_aborts, returns_by) = match end {
        MetadataEnd::FailedShow => (SchemaShow::Failing, 1, Duration::from_secs(5)),
        MetadataEnd::Timeout => (SchemaShow::Silent, 2, Duration::from_secs(13)),
    };
    mount_schema_shows(
        &server,
        &[("ENDING", ending), ("RUNNING", SchemaShow::Polling)],
    )
    .await;
    let mut aborts = mount_aborts_by_sql(&server, &[schema_show("ENDING")], expected_aborts).await;
    let statement_submitted = Arc::new(Notify::new());
    let submitted = statement_submitted.clone();
    Mock::given(method("POST"))
        .and(path(SUBMIT))
        .and(body_partial_json(json!({"sqlText": SQL})))
        .respond_with(move |_: &wiremock::Request| {
            submitted.notify_one();
            result()
        })
        .expect(1)
        .mount(&server)
        .await;
    let cleanup_wait = Duration::from_secs(10);
    let (client, conn, _) = connect_with_presets(
        &server,
        &[
            (param_names::REQUEST_TIMEOUT, "8"),
            (param_names::CLEANUP_WAIT, "10"),
        ],
        WrapperPresets {
            serialize_session_operations: true,
            ..WrapperPresets::default()
        },
    )
    .await;
    let request = new_statement(&client, conn, None, false).await;

    let (objects, returned, selected, statement_posted) = run_with_virtual_time(
        async move {
            let started = Instant::now();
            let operations = async {
                let objects = client
                    .connection_get_objects(schemas_of_every_database(conn))
                    .await;
                let returned = started.elapsed();
                let selected = client.statement_execute_query(request).await;
                (objects, returned, selected)
            };
            let posted = async {
                statement_submitted.notified().await;
                started.elapsed()
            };
            let ((objects, returned, selected), posted) = tokio::join!(operations, posted);
            (objects, returned, selected, posted)
        },
        60,
    )
    .await;

    let Err(ProtoError::Application(error)) = objects else {
        panic!("expected the metadata call to fail, got {objects:?}");
    };
    match end {
        MetadataEnd::FailedShow => assert_eq!(error.vendor_code, Some(1003), "{error:?}"),
        MetadataEnd::Timeout => {
            assert_eq!(error.kind, ErrorKind::Timeout as i32, "{error:?}");
            assert_eq!(
                error.cancellation_abort_outcome,
                Some(CancellationAbortOutcome::Aborted as i32)
            );
        }
    }
    assert!(
        returned < returns_by,
        "the metadata call must not wait for the abort of the SHOW it dropped: {returned:?}"
    );
    selected.expect("the queued statement must run once the dropped SHOW's abort is settled");
    let queued = statement_posted.saturating_sub(returned);
    assert!(
        queued >= cleanup_wait - Duration::from_secs(1),
        "the queued statement must not reach the server before the dropped SHOW's abort \
         reaches its cutoff: posted {queued:?} after the metadata call returned"
    );
    assert!(
        queued < cleanup_wait + Duration::from_secs(3),
        "the session must be released at the abort's cutoff: posted {queued:?} after the \
         metadata call returned"
    );
    let mut aborted = Vec::new();
    while let Ok(request_id) = aborts.try_recv() {
        aborted.push(request_id);
    }
    assert!(
        aborted.contains(&submit_request_id_of(&server, &schema_show("RUNNING")).await),
        "the SHOW left running must be aborted: {aborted:?}"
    );
    server.verify().await;
}

#[test_case::test_matrix(["10", "0"], [false, true])]
#[tokio::test]
async fn should_return_a_metadata_timeout_once_its_abort_answers_and_abort_every_show_it_started(
    cleanup_wait: &str,
    cancellable: bool,
) {
    let server = MockServer::start().await;
    mount_schema_shows(
        &server,
        &[
            ("TIMED_OUT", SchemaShow::Silent),
            ("RUNNING", SchemaShow::Polling),
        ],
    )
    .await;
    let mut aborts = mount_aborts_by_sql(
        &server,
        &[schema_show("TIMED_OUT"), schema_show("RUNNING")],
        2,
    )
    .await;
    let (client, conn, _) = connect_with_options(
        &server,
        &[
            (param_names::REQUEST_TIMEOUT, "8"),
            (param_names::CLEANUP_WAIT, cleanup_wait),
        ],
    )
    .await;

    let (result, elapsed, aborted) = run_with_virtual_time(
        async move {
            let started = Instant::now();
            let result = get_objects(&client, cancellable, schemas_of_every_database(conn)).await;
            let elapsed = started.elapsed();
            let first = aborts.recv().await.unwrap();
            let second = aborts.recv().await.unwrap();
            (result, elapsed, vec![first, second])
        },
        30,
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
    assert!(
        elapsed < Duration::from_secs(13),
        "the timeout must return once its abort answers: {elapsed:?}"
    );
    assert_eq!(
        sorted(aborted),
        submit_request_ids_of(&server, &["TIMED_OUT", "RUNNING"]).await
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
    let options = [
        (param_names::RETRY_WINDOW, "2"),
        (param_names::RETRY_MAX_ATTEMPTS, "2"),
    ];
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

#[test_case::test_case(&[(param_names::RETRY_WINDOW, "0")], false; "disabled_retry_window")]
#[test_case::test_case(&[], false; "python_default")]
#[test_case::test_case(&[(param_names::RETRY_WINDOW, "0")], true; "execute_async")]
#[tokio::test]
async fn should_retry_a_silent_submit_past_the_default_attempt_limit_without_a_retry_window(
    window: &[(ParamKey, &str)],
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
        .chain([(param_names::RETRY_TIMEOUT, "10")])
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
            (param_names::RETRY_MAX_ATTEMPTS, "5"),
            (param_names::RETRY_BACKOFF_BASE_MS, "1000"),
            (param_names::RETRY_BACKOFF_CAP_MS, "1000"),
            (param_names::RETRY_BACKOFF_JITTER, "none"),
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
    WrapperPresets::python(), &[(param_names::RETRY_WINDOW, "60"), (param_names::QUERY_TIMEOUT, "600")], None, 60;
    "explicit_window_with_a_longer_query_timeout"
)]
#[test_case::test_case(
    WrapperPresets::python(), &[(param_names::RETRY_WINDOW, "60")], Some(600), 60;
    "explicit_window_with_a_longer_statement_timeout"
)]
#[tokio::test]
async fn should_fail_a_silent_submit_when_the_retry_window_closes(
    wrapper_presets: WrapperPresets,
    window: &[(ParamKey, &str)],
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
        .chain([(param_names::RETRY_TIMEOUT, "10")])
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
        &[
            (param_names::QUERY_TIMEOUT, query_timeout),
            (param_names::RETRY_TIMEOUT, "10"),
        ],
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
            (param_names::RETRY_WINDOW, "0"),
            (param_names::RETRY_BACKOFF_BASE_MS, "1000"),
            (param_names::RETRY_BACKOFF_CAP_MS, "1000"),
            (param_names::RETRY_BACKOFF_JITTER, "none"),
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
    QueryPath::FetchByQueryId, WrapperPresets::python(), &[(param_names::REQUEST_TIMEOUT, "60")], 60;
    "fetch_by_query_id_python_default"
)]
#[test_case::test_case(
    QueryPath::FetchByQueryId, WrapperPresets::jdbc(), &[(param_names::REQUEST_TIMEOUT, "60")], 60;
    "fetch_by_query_id_shorter_request_timeout_than_the_default_window"
)]
#[test_case::test_case(
    QueryPath::FetchByQueryId, WrapperPresets::python(), &[(param_names::RETRY_WINDOW, "30")], 30;
    "fetch_by_query_id_shorter_explicit_retry_window"
)]
#[test_case::test_case(
    QueryPath::MetadataShow, WrapperPresets::python(), &[(param_names::REQUEST_TIMEOUT, "60")], 60;
    "metadata_show_python_default"
)]
#[tokio::test]
async fn should_stop_result_retries_when_the_request_timeout_closes(
    query_path: QueryPath,
    wrapper_presets: WrapperPresets,
    settings: &[(ParamKey, &str)],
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
            (param_names::RETRY_BACKOFF_BASE_MS, "10000"),
            (param_names::RETRY_BACKOFF_CAP_MS, "10000"),
            (param_names::RETRY_BACKOFF_JITTER, "none"),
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
            (param_names::RETRY_WINDOW, "2"),
            (param_names::RETRY_TIMEOUT, "60"),
            (param_names::RETRY_BACKOFF_BASE_MS, "250"),
            (param_names::RETRY_BACKOFF_CAP_MS, "250"),
            (param_names::RETRY_BACKOFF_JITTER, "none"),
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
