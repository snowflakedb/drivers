//! Integration tests for sync query execution and transport-level retry.
//!
//! Tests verify that:
//! - Sync queries include requestId parameter
//! - Connection reset triggers retry with the same requestId and retryReason=0
//! - Sync mode is the default execution mode
//! - Statement timeout propagates in request body
//!
//! HTTP-status retryReason/retryCount scenarios (503, 429, disabled, multi-retry)
//! live in `integration/query/retry_reason.rs` behind a WireMock fixture.

use sf_core::config::rest_parameters::test_fixtures::test_client_info;
use sf_core::config::rest_parameters::{DEFAULT_LOG_MAX_QUERY_LENGTH, QueryParameters};
use sf_core::config::{ParamStore, param_names, retry::RetryPolicy, settings::Setting};
use sf_core::http::retry::HttpError;
use sf_core::rest::snowflake::query_request;
use sf_core::rest::snowflake::{
    QueryExecutionMode, QueryInput, QueryOptions, snowflake_query_with_client,
};
use sf_core::rest::snowflake::{RestError, SnowflakeResponseError};
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

#[tokio::test]
async fn should_keep_the_retry_window_for_internal_query_result_polls() {
    let (addr, server) = spawn_capture_server(2, |request| {
        if request.starts_with("POST ") {
            json_response(
                r#"{"success":true,"code":"333334","data":{"queryId":"test-query-id","getResultUrl":"/queries/test-query-id/result"}}"#,
            )
        } else {
            crate::common::test_server::service_unavailable_response("{}", 10)
        }
    })
    .await;
    let mut settings = ParamStore::new();
    settings.insert(param_names::RETRY_WINDOW, Setting::Int(2));
    let options = QueryOptions {
        retry_policy: RetryPolicy::query(&settings),
        ..Default::default()
    };
    let result = snowflake_query_with_client(
        &reqwest::Client::new(),
        test_query_params(&addr),
        "test-token",
        QueryInput::new("SELECT 1"),
        options,
        None,
    )
    .await;
    server.await.unwrap();
    match result {
        Err(RestError::HttpRetry {
            source: HttpError::RetryAfterExceeded { .. },
            ..
        }) => {}
        Err(error) => panic!("unexpected poll error: {error:?}"),
        Ok(_) => panic!("the internal query must exhaust the poll retry window"),
    }
}

#[test_case::test_case(false, true; "submission_with_content_length")]
#[test_case::test_case(true, false; "poll_with_chunked_body")]
#[tokio::test]
async fn should_preserve_a_nonretryable_http_status_when_the_body_is_interrupted(
    poll: bool,
    with_content_length: bool,
) {
    use std::sync::atomic::{AtomicUsize, Ordering};

    let (headers, expected_message) = if with_content_length {
        (
            "Content-Length: 16\r\n\r\nDenied",
            "Unexpected response, body length 16.",
        )
    } else {
        (
            "Transfer-Encoding: chunked\r\n\r\n6\r\nDenied\r\n",
            "Unexpected response.",
        )
    };
    let attempts = Arc::new(AtomicUsize::new(0));
    let captured_attempts = attempts.clone();
    let (addr, server) = spawn_capture_server(if poll { 3 } else { 2 }, move |request| {
        if poll && request.starts_with("POST ") {
            return json_response(
                r#"{"success":true,"code":"333334","data":{"queryId":"test-query-id","getResultUrl":"/queries/test-query-id/result"}}"#,
            );
        }
        captured_attempts.fetch_add(1, Ordering::Relaxed);
        format!("HTTP/1.1 403 Forbidden\r\nConnection: close\r\n{headers}").into_bytes()
    })
    .await;
    let mut settings = ParamStore::new();
    settings.insert(param_names::RETRY_MAX_ATTEMPTS, Setting::Int(2));
    let error = snowflake_query_with_client(
        &reqwest::Client::new(),
        test_query_params(&addr),
        "test-token",
        QueryInput::new("SELECT 1"),
        QueryOptions {
            retry_policy: RetryPolicy::query(&settings),
            ..Default::default()
        },
        None,
    )
    .await
    .err()
    .expect("the query should surface HTTP 403");

    server.abort();
    let _ = server.await;
    assert!(
        matches!(
            &error,
            RestError::InvalidSnowflakeResponse {
                source: SnowflakeResponseError::ResponseStatus {
                    status: reqwest::StatusCode::FORBIDDEN,
                    message,
                    ..
                },
                ..
            } if message == expected_message
        ),
        "expected HTTP 403 and {expected_message}, got {error:?}"
    );
    assert_eq!(attempts.load(Ordering::Relaxed), 1);
}

#[tokio::test]
async fn should_include_request_id_in_query_parameters() {
    // Given a server that captures the request
    let captured_requests = Arc::new(Mutex::new(Vec::<String>::new()));
    let captured_clone = captured_requests.clone();

    let (addr, server) = spawn_capture_server(1, move |request| {
        captured_clone.lock().unwrap().push(request);
        json_response(
            r#"{"success":true,"data":{"queryId":"test-query-id","rowtype":[],"rowset":[]}}"#,
        )
    })
    .await;

    let client = reqwest::Client::new();
    let query_params = test_query_params(&addr);

    // When I execute a sync query
    let result = snowflake_query_with_client(
        &client,
        query_params,
        "test-token",
        QueryInput::new("SELECT 1"),
        QueryOptions::default(),
        None,
    )
    .await;

    assert!(result.is_ok(), "Query should succeed");
    server.abort();

    // Then the request should include requestId and request_guid parameters
    let requests = captured_requests.lock().unwrap();
    assert!(!requests.is_empty(), "Should have captured a request");
    let request = &requests[0];
    assert!(
        request.contains("requestId="),
        "Request should include requestId: {}",
        request
    );
    assert!(
        request.contains("request_guid="),
        "Request should include request_guid: {}",
        request
    );
}

#[tokio::test]
async fn should_retry_sync_query_on_connection_reset() {
    // Given a server that resets on first connection
    let captured_requests = Arc::new(Mutex::new(Vec::<String>::new()));
    let captured_clone = captured_requests.clone();
    let attempt_count = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let attempt_clone = attempt_count.clone();

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();

    let server = tokio::spawn(async move {
        loop {
            let (mut stream, _) = listener.accept().await.unwrap();
            let attempt = attempt_clone.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;

            let mut buf = vec![0u8; 4096];
            let n = stream.read(&mut buf).await.unwrap_or(0);
            let request = String::from_utf8_lossy(&buf[..n]).to_string();
            captured_clone.lock().unwrap().push(request);

            if attempt == 1 {
                // First attempt: close connection abruptly (simulates connection reset)
                drop(stream);
            } else {
                // Second attempt: respond with success
                let body = r#"{"success":true,"data":{"queryId":"test-query-id","rowtype":[],"rowset":[]}}"#;
                let response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = stream.write_all(response.as_bytes()).await;
                let _ = stream.shutdown().await;
                break;
            }
        }
    });

    let client = reqwest::Client::new();
    let query_params = test_query_params(&addr);

    // When a query is submitted in sync mode
    let result = snowflake_query_with_client(
        &client,
        query_params,
        "test-token",
        QueryInput::new("SELECT 1"),
        QueryOptions::default(),
        None,
    )
    .await;

    // Then the driver should retry with the same requestId
    assert!(result.is_ok(), "Query should succeed after retry");
    server.await.ok();

    // And the retry should include retryCount/retryReason parameters
    let requests = captured_requests.lock().unwrap();
    assert!(requests.len() >= 2, "Should have at least 2 requests");

    let first_request_id = extract_query_param(&requests[0], "requestId");
    assert!(
        first_request_id.is_some(),
        "First request should have requestId"
    );

    let second_request = &requests[1];
    let second_request_id = extract_query_param(second_request, "requestId");
    assert_eq!(
        first_request_id, second_request_id,
        "Retry should use same requestId"
    );
    assert!(
        second_request.contains("retryCount=1"),
        "Retry request should include retryCount=1: {}",
        second_request
    );
    assert!(
        second_request.contains("retryReason=0"),
        "Retry request should include retryReason=0 (transport error): {}",
        second_request
    );
}

#[tokio::test]
async fn should_use_sync_mode_by_default() {
    // Given a server that captures the request
    let captured_requests = Arc::new(Mutex::new(Vec::<String>::new()));
    let captured_clone = captured_requests.clone();

    let (addr, server) = spawn_capture_server(1, move |request| {
        captured_clone.lock().unwrap().push(request);
        json_response(
            r#"{"success":true,"data":{"queryId":"test-query-id","rowtype":[],"rowset":[]}}"#,
        )
    })
    .await;

    let client = reqwest::Client::new();
    let query_params = test_query_params(&addr);

    // When I execute a query with Blocking mode
    let result = snowflake_query_with_client(
        &client,
        query_params,
        "test-token",
        QueryInput::new("SELECT 1"),
        QueryOptions::default(),
        None,
    )
    .await;

    assert!(result.is_ok(), "Query should succeed");
    server.abort();

    // Then the request body should have asyncExec=false
    let requests = captured_requests.lock().unwrap();
    assert!(!requests.is_empty());
    let request = &requests[0];

    if let Some(body_start) = request.find("\r\n\r\n") {
        let body = &request[body_start + 4..];
        assert!(
            body.contains("\"asyncExec\":false") || body.contains("\"asyncExec\": false"),
            "Request body should have asyncExec=false: {}",
            body
        );
    }
}

#[tokio::test]
async fn should_include_statement_timeout_in_parameters_when_set() {
    // Given a server that captures the request body
    let captured_bodies = Arc::new(Mutex::new(Vec::<String>::new()));
    let captured_clone = captured_bodies.clone();

    let (addr, server) = spawn_capture_server(1, move |request| {
        if let Some(body_start) = request.find("\r\n\r\n") {
            captured_clone
                .lock()
                .unwrap()
                .push(request[body_start + 4..].to_string());
        }
        json_response(
            r#"{"success":true,"data":{"queryId":"test-query-id","rowtype":[],"rowset":[]}}"#,
        )
    })
    .await;

    let client = reqwest::Client::new();
    let query_params = test_query_params(&addr);

    // When I execute a query with timeout_seconds set
    let result = snowflake_query_with_client(
        &client,
        query_params,
        "test-token",
        QueryInput {
            sql: "SELECT 1".to_string(),
            bindings: None,
            bind_stage: None,
            describe_only: None,
            query_parameters: Some({
                let mut m = std::collections::HashMap::new();
                m.insert(
                    "STATEMENT_TIMEOUT_IN_SECONDS".to_string(),
                    serde_json::Value::Number(42u32.into()),
                );
                m
            }),
            query_context: query_request::QueryContext::default(),
        },
        QueryOptions::default(),
        None,
    )
    .await;

    assert!(result.is_ok(), "Query should succeed");
    server.abort();

    // Then the request body should include STATEMENT_TIMEOUT_IN_SECONDS=42 in the parameters field
    let bodies = captured_bodies.lock().unwrap();
    assert!(!bodies.is_empty(), "Should have captured a request body");
    let body = &bodies[0];
    let body_json: serde_json::Value = serde_json::from_str(body)
        .unwrap_or_else(|e| panic!("Invalid JSON body: {e}. Body: {body}"));
    let timeout = &body_json["parameters"]["STATEMENT_TIMEOUT_IN_SECONDS"];
    assert!(
        !timeout.is_null(),
        "Request body should contain parameters.STATEMENT_TIMEOUT_IN_SECONDS: {}",
        body
    );
    assert_eq!(
        timeout.as_u64(),
        Some(42),
        "STATEMENT_TIMEOUT_IN_SECONDS should be 42: {}",
        body
    );
}

#[tokio::test]
async fn should_not_include_parameters_when_timeout_not_set() {
    // Given a server that captures the request body
    let captured_bodies = Arc::new(Mutex::new(Vec::<String>::new()));
    let captured_clone = captured_bodies.clone();

    let (addr, server) = spawn_capture_server(1, move |request| {
        if let Some(body_start) = request.find("\r\n\r\n") {
            captured_clone
                .lock()
                .unwrap()
                .push(request[body_start + 4..].to_string());
        }
        json_response(
            r#"{"success":true,"data":{"queryId":"test-query-id","rowtype":[],"rowset":[]}}"#,
        )
    })
    .await;

    let client = reqwest::Client::new();
    let query_params = test_query_params(&addr);

    // When I execute a query with no timeout
    let result = snowflake_query_with_client(
        &client,
        query_params,
        "test-token",
        QueryInput::new("SELECT 1"),
        QueryOptions::default(),
        None,
    )
    .await;

    assert!(result.is_ok(), "Query should succeed");
    server.abort();

    // Then the request body should not include a parameters field
    let bodies = captured_bodies.lock().unwrap();
    assert!(!bodies.is_empty(), "Should have captured a request body");
    let body = &bodies[0];
    assert!(
        !body.contains("STATEMENT_TIMEOUT_IN_SECONDS"),
        "Request body should not contain STATEMENT_TIMEOUT_IN_SECONDS: {}",
        body
    );
}

// Helper functions

fn test_query_params(addr: &SocketAddr) -> QueryParameters {
    QueryParameters {
        server_url: format!("http://{}", addr),
        client_info: test_client_info(),
        log_max_query_length: DEFAULT_LOG_MAX_QUERY_LENGTH,
        log_query_text: false,
        log_query_parameters: false,
        include_retry_reason: true,
        external_session_id: None,
        service_name: None,
        dpop_key: None,
    }
}

fn json_response(body: &str) -> Vec<u8> {
    format!(
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        body.len(),
        body
    )
    .into_bytes()
}

fn extract_query_param<'a>(request: &'a str, param: &str) -> Option<&'a str> {
    let search = format!("{}=", param);
    if let Some(start) = request.find(&search) {
        let value_start = start + search.len();
        let remaining = &request[value_start..];
        let end = remaining
            .find(['&', ' ', '\r', '\n'])
            .unwrap_or(remaining.len());
        Some(&remaining[..end])
    } else {
        None
    }
}

async fn spawn_capture_server<F>(
    max_attempts: usize,
    responder: F,
) -> (SocketAddr, tokio::task::JoinHandle<()>)
where
    F: Fn(String) -> Vec<u8> + Send + Sync + 'static,
{
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let responder = Arc::new(responder);
    let attempt = Arc::new(std::sync::atomic::AtomicUsize::new(0));

    let handle = tokio::spawn(async move {
        loop {
            let (mut stream, _) = listener.accept().await.unwrap();
            let current = attempt.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
            let responder = responder.clone();

            // Read request
            let mut buf = vec![0u8; 4096];
            let n = stream.read(&mut buf).await.unwrap_or(0);
            let request = String::from_utf8_lossy(&buf[..n]).to_string();

            let response = responder(request);
            let _ = stream.write_all(&response).await;
            let _ = stream.shutdown().await;

            if current >= max_attempts {
                break;
            }
        }
    });

    (addr, handle)
}

#[derive(Clone, Copy)]
enum BodyDelivery {
    Stall,
    StallPastRetryWindow,
    Reset,
    Steady,
}

#[test_case::test_case(QueryExecutionMode::Blocking, false, BodyDelivery::Stall; "sync_submit_stall")]
#[test_case::test_case(QueryExecutionMode::Blocking, false, BodyDelivery::StallPastRetryWindow; "sync_submit_stall_past_retry_window")]
#[test_case::test_case(QueryExecutionMode::Blocking, false, BodyDelivery::Reset; "sync_submit_reset")]
#[test_case::test_case(QueryExecutionMode::Async, false, BodyDelivery::Stall; "async_submit_stall")]
#[test_case::test_case(QueryExecutionMode::Async, false, BodyDelivery::Reset; "async_submit_reset")]
#[test_case::test_case(QueryExecutionMode::Blocking, true, BodyDelivery::Stall; "poll_stall")]
#[test_case::test_case(QueryExecutionMode::Blocking, true, BodyDelivery::Reset; "poll_reset")]
#[test_case::test_case(QueryExecutionMode::Blocking, false, BodyDelivery::Steady; "sync_submit_steady")]
#[test_case::test_case(QueryExecutionMode::Blocking, true, BodyDelivery::Steady; "poll_steady")]
#[tokio::test]
async fn should_read_query_responses_with_an_inactivity_timeout(
    execution_mode: QueryExecutionMode,
    poll: bool,
    delivery: BodyDelivery,
) {
    use axum::serve::ListenerExt;
    use std::time::Duration;
    use tokio::time::Instant;

    const SUBMIT: &str = "/queries/v1/query-request";
    const POLL: &str = "/queries/test-query-id/result";
    const ACCEPTED: &str = r#"{"success":true,"code":"333334","data":{"queryId":"test-query-id","getResultUrl":"/queries/test-query-id/result"}}"#;
    const DONE: &str = r#"{"success":true,"data":{"queryId":"test-query-id","rowset":[]}}"#;

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let captured_requests = Arc::new(Mutex::new(Vec::new()));
    let server_requests = captured_requests.clone();
    let app = axum::Router::new().fallback(move |uri: axum::http::Uri| {
        let server_requests = server_requests.clone();
        async move {
            if poll && uri.path() == SUBMIT {
                return axum::body::Body::from(ACCEPTED);
            }
            assert_eq!(uri.path(), if poll { POLL } else { SUBMIT });

            let attempt = {
                let mut requests = server_requests.lock().unwrap();
                requests.push(uri);
                requests.len()
            };
            if attempt == 1 {
                streamed_query_body(delivery, DONE)
            } else {
                axum::body::Body::from(DONE)
            }
        }
    });
    let listener = listener.tap_io(|stream| stream.set_nodelay(true).unwrap());
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

    let steady = matches!(delivery, BodyDelivery::Steady);
    let window_expires = matches!(delivery, BodyDelivery::StallPastRetryWindow);
    let mut settings = ParamStore::new();
    settings.insert(param_names::RETRY_MAX_ATTEMPTS, Setting::Int(2));
    if !steady {
        settings.insert(param_names::QUERY_READ_TIMEOUT, Setting::Int(5));
    }
    if window_expires {
        settings.insert(param_names::RETRY_WINDOW, Setting::Int(2));
    }
    let (response, elapsed) = crate::common::test_server::run_with_virtual_time(
        async move {
            let start = Instant::now();
            let response = snowflake_query_with_client(
                &reqwest::Client::new(),
                test_query_params(&addr),
                "test-token",
                QueryInput::new("SELECT 1"),
                QueryOptions {
                    retry_policy: RetryPolicy::statement_submission(&settings, false),
                    execution_mode,
                    ..Default::default()
                },
                None,
            )
            .await;
            (response, start.elapsed())
        },
        if steady { 370 } else { 25 },
    )
    .await;

    server.abort();
    let requests = captured_requests.lock().unwrap();
    assert_eq!(
        requests.len(),
        if steady || window_expires { 1 } else { 2 },
        "query finished after {elapsed:?}"
    );

    if window_expires {
        let Err(error) = response else {
            panic!("the retry window should expire");
        };
        let RestError::HttpRetry { source, .. } = error else {
            panic!("expected an HTTP retry error, got {error:?}");
        };
        let HttpError::BodyReadDeadlineExceeded {
            attempts: 1,
            source: ref cause,
            ..
        } = source
        else {
            panic!("expected the retry window to expire after one attempt, got {source:?}");
        };
        assert!(matches!(
            cause.as_ref(),
            HttpError::BodyReadTimeout { timeout, .. } if *timeout == Duration::from_secs(5)
        ));
        let message = "no response body data within 5s";
        assert_eq!(
            std::error::Error::source(&source)
                .map(ToString::to_string)
                .as_deref(),
            Some(message)
        );
        let trace = error_trace::ErrorTrace::error_trace(&source);
        assert_eq!(
            trace.last().map(|entry| entry.message.as_str()),
            Some(message)
        );
        return;
    }

    let response = response.expect("the query should receive a complete response");
    assert_eq!(response.data.query_id.as_deref(), Some("test-query-id"));
    if steady {
        assert!(elapsed > Duration::from_secs(300), "{elapsed:?}");
    }
    if !poll && let [first, retry] = requests.as_slice() {
        let request_id = |uri: &axum::http::Uri| {
            url::form_urlencoded::parse(uri.query().unwrap_or_default().as_bytes())
                .find_map(|(key, value)| (key == "requestId").then(|| value.into_owned()))
                .expect("submission must include a requestId")
        };
        assert_eq!(
            request_id(first),
            request_id(retry),
            "submission retry must reuse the original requestId"
        );
    }
}

fn streamed_query_body(delivery: BodyDelivery, json: &'static str) -> axum::body::Body {
    use axum::body::Body;
    use bytes::Bytes;
    use futures::StreamExt;
    use std::io;
    use std::time::Duration;

    match delivery {
        BodyDelivery::Steady => {
            let mut parts = vec![Bytes::from_static(json.as_bytes())];
            parts.extend(std::iter::repeat_n(Bytes::from(vec![b' '; 128 * 1024]), 8));
            Body::from_stream(futures::stream::iter(parts).then(|part| async move {
                tokio::time::sleep(Duration::from_secs(38)).await;
                Ok::<_, io::Error>(part)
            }))
        }
        BodyDelivery::Stall | BodyDelivery::StallPastRetryWindow | BodyDelivery::Reset => {
            let prefix = futures::stream::iter([Ok(Bytes::from_static(&json.as_bytes()[..16]))]);
            let interrupted = futures::stream::once(async move {
                match delivery {
                    BodyDelivery::Stall | BodyDelivery::StallPastRetryWindow => {
                        std::future::pending().await
                    }
                    _ => {
                        tokio::time::sleep(Duration::from_secs(1)).await;
                        Err(io::Error::from(io::ErrorKind::ConnectionReset))
                    }
                }
            });
            Body::from_stream(prefix.chain(interrupted))
        }
    }
}
