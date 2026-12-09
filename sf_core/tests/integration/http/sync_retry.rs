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
use sf_core::config::{ParamStore, retry::RetryPolicy, settings::Setting};
use sf_core::http::retry::HttpError;
use sf_core::rest::snowflake::RestError;
use sf_core::rest::snowflake::query_request;
use sf_core::rest::snowflake::{QueryInput, QueryOptions, snowflake_query_with_client};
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
    settings.insert("retry_window".to_owned(), Setting::Int(2));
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
