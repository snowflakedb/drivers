//! Integration tests for session token refresh functionality.

use sf_core::config::rest_parameters::test_fixtures::test_client_info;
use sf_core::config::retry::{BackoffConfig, RetryPolicy};
use sf_core::rest::snowflake::{
    MASTER_TOKEN_EXPIRED, MASTER_TOKEN_INVALID, MASTER_TOKEN_NOT_FOUND, RestError, SessionTokens,
    issue_token, refresh_session,
};
use sf_core::sensitive::SensitiveString;
use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

fn fast_retry_policy() -> RetryPolicy {
    let default = RetryPolicy::default();
    RetryPolicy {
        max_attempts: 3,
        backoff: BackoffConfig {
            base: Duration::from_millis(5),
            cap: Duration::from_millis(20),
            ..default.backoff
        },
        ..default
    }
}

fn test_tokens() -> SessionTokens {
    SessionTokens {
        session_token: SensitiveString::from("old-session-token"),
        master_token: SensitiveString::from("valid-master-token"),
        session_id: Some(12345),
        session_expires_at: None,
        master_expires_at: None,
        master_validity: None,
    }
}

#[tokio::test]
async fn should_refresh_session_successfully() {
    // Given a server that accepts token refresh requests
    let (addr, attempts, server) = spawn_refresh_server(|_| async move {
        // Successful refresh response
        let body = r#"{"success":true,"data":{"sessionToken":"new-session-token","masterToken":"new-master-token","sessionId":67890}}"#;
        format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            body.len(),
            body
        ).into_bytes()
    }).await;

    let client = reqwest::Client::new();
    let server_url = format!("http://{}", addr);

    // When we refresh the session
    let result = refresh_session(
        &client,
        &server_url,
        &test_client_info(),
        &test_tokens(),
        None,
        &RetryPolicy::default(),
    )
    .await;

    // Then we should get new tokens
    let new_tokens = result.expect("refresh should succeed");
    assert_eq!(new_tokens.session_token.reveal(), "new-session-token");
    assert_eq!(new_tokens.master_token.reveal(), "new-master-token");
    assert_eq!(new_tokens.session_id, Some(67890));
    assert_eq!(attempts.load(Ordering::SeqCst), 1);
    server.await.unwrap();
}

#[tokio::test]
async fn should_fail_when_master_token_expired() {
    // Given a server that returns 401 for expired master token
    let (addr, attempts, server) = spawn_refresh_server(|_| async move {
        b"HTTP/1.1 401 Unauthorized\r\nContent-Length: 21\r\nConnection: close\r\n\r\nMaster token expired".to_vec()
    }).await;

    let client = reqwest::Client::new();
    let server_url = format!("http://{}", addr);

    // When we try to refresh the session
    let result = refresh_session(
        &client,
        &server_url,
        &test_client_info(),
        &test_tokens(),
        None,
        &RetryPolicy::default(),
    )
    .await;

    // Then it should fail with session refresh error
    assert!(result.is_err());
    let err = result.unwrap_err();
    assert!(err.to_string().contains("Session refresh"));
    assert_eq!(attempts.load(Ordering::SeqCst), 1);
    server.await.unwrap();
}

#[tokio::test]
async fn should_fail_when_refresh_returns_error() {
    // Given a server that returns a generic Snowflake refresh error (not a
    // token-lifecycle code, which has dedicated handling)
    let (addr, attempts, server) = spawn_refresh_server(|_| async move {
        let body = r#"{"success":false,"code":"390195","message":"Session refresh was rejected"}"#;
        format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            body.len(),
            body
        ).into_bytes()
    }).await;

    let client = reqwest::Client::new();
    let server_url = format!("http://{}", addr);

    // When we try to refresh the session
    let result = refresh_session(
        &client,
        &server_url,
        &test_client_info(),
        &test_tokens(),
        None,
        &RetryPolicy::default(),
    )
    .await;

    // Then it should fail with the generic session-refresh error
    assert!(result.is_err());
    let err = result.unwrap_err();
    let err_str = err.to_string();
    assert!(
        err_str.contains("Session refresh failed"),
        "Unexpected error message: {}",
        err_str
    );
    assert_eq!(attempts.load(Ordering::SeqCst), 1);
    server.await.unwrap();
}

/// GS 390113/390114/390115 on the refresh endpoint must all surface the
/// discriminable MasterTokenTerminal variant (not the generic
/// SessionRefreshFailed), carrying the real code, so callers can mark the
/// connection expired. Unit-level proof of the refresh_session mapping.
#[tokio::test]
async fn should_map_master_token_terminal_gs_codes_on_refresh() {
    for code in [
        MASTER_TOKEN_NOT_FOUND,
        MASTER_TOKEN_EXPIRED,
        MASTER_TOKEN_INVALID,
    ] {
        // Given a refresh endpoint that returns this master-token-terminal GS code
        let json_body = format!(
            r#"{{"success":false,"code":"{code}","message":"Master token is no longer valid"}}"#
        );
        let (addr, attempts, server) = spawn_refresh_server(move |_| {
            let json_body = json_body.clone();
            async move {
                format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{json_body}",
                    json_body.len(),
                )
                .into_bytes()
            }
        })
        .await;

        let client = reqwest::Client::new();
        let server_url = format!("http://{addr}");

        // When we refresh the session
        let result = refresh_session(
            &client,
            &server_url,
            &test_client_info(),
            &test_tokens(),
            None,
            &RetryPolicy::default(),
        )
        .await;

        // Then the error is MasterTokenTerminal carrying the real GS code
        let err = result.expect_err("master-token-terminal refresh must fail");
        match err {
            RestError::MasterTokenTerminal { code: got, .. } => {
                assert_eq!(got, code, "must preserve the real GS code")
            }
            other => panic!("expected MasterTokenTerminal for GS {code}, got {other:?}"),
        }
        assert_eq!(attempts.load(Ordering::SeqCst), 1);
        server.await.unwrap();
    }
}

async fn spawn_multi_attempt_server<F, Fut>(
    expected_requests: usize,
    responder: F,
) -> (
    SocketAddr,
    Arc<AtomicUsize>,
    Arc<std::sync::Mutex<Vec<String>>>,
    tokio::task::JoinHandle<()>,
)
where
    F: Fn(usize) -> Fut + Send + Sync + 'static,
    Fut: std::future::Future<Output = Option<Vec<u8>>> + Send + 'static,
{
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let attempts = Arc::new(AtomicUsize::new(0));
    let attempts_clone = attempts.clone();
    let request_lines = Arc::new(std::sync::Mutex::new(Vec::new()));
    let request_lines_clone = request_lines.clone();
    let responder = Arc::new(responder);

    let handle = tokio::spawn(async move {
        for _ in 0..expected_requests {
            let (mut stream, _) = listener.accept().await.unwrap();
            let attempt = attempts_clone.fetch_add(1, Ordering::SeqCst) + 1;

            let mut buf = [0u8; 4096];
            let n = stream.read(&mut buf).await.unwrap_or(0);
            let first_line = String::from_utf8_lossy(&buf[..n])
                .lines()
                .next()
                .unwrap_or_default()
                .to_string();
            request_lines_clone.lock().unwrap().push(first_line);

            if let Some(response) = responder(attempt).await {
                stream.write_all(&response).await.unwrap();
            }
            let _ = stream.shutdown().await;
        }
    });

    (addr, attempts, request_lines, handle)
}

fn query_param(request_line: &str, name: &str) -> String {
    let target = request_line.split_whitespace().nth(1).unwrap_or_default();
    let url = reqwest::Url::parse(&format!("http://localhost{target}")).unwrap();
    url.query_pairs()
        .find(|(k, _)| k == name)
        .map(|(_, v)| v.into_owned())
        .unwrap()
}

#[tokio::test]
async fn should_retry_refresh_session_on_transient_503_with_stable_request_id() {
    let (addr, attempts, request_lines, server) = spawn_multi_attempt_server(2, |attempt| async move {
        if attempt == 1 {
            Some(
                b"HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                    .to_vec(),
            )
        } else {
            let body = r#"{"success":true,"data":{"sessionToken":"retried-session-token","masterToken":"retried-master-token","sessionId":67890}}"#;
            Some(
                format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                )
                .into_bytes(),
            )
        }
    })
    .await;

    let client = reqwest::Client::new();
    let server_url = format!("http://{addr}");

    let new_tokens = refresh_session(
        &client,
        &server_url,
        &test_client_info(),
        &test_tokens(),
        None,
        &fast_retry_policy(),
    )
    .await
    .expect("refresh should succeed after 503 retry");

    assert_eq!(new_tokens.session_token.reveal(), "retried-session-token");
    assert_eq!(attempts.load(Ordering::SeqCst), 2);
    server.await.unwrap();

    let lines = request_lines.lock().unwrap();
    assert_eq!(lines.len(), 2);
    assert_eq!(
        query_param(&lines[0], "requestId"),
        query_param(&lines[1], "requestId")
    );
    assert_ne!(
        query_param(&lines[0], "request_guid"),
        query_param(&lines[1], "request_guid")
    );
}

#[tokio::test]
async fn should_retry_refresh_session_on_connection_drop() {
    let (addr, attempts, _request_lines, server) =
        spawn_multi_attempt_server(2, |attempt| async move {
            if attempt == 1 {
                None
            } else {
                let body = r#"{"success":true,"data":{"sessionToken":"recovered-session-token","masterToken":"recovered-master-token","sessionId":67890}}"#;
                Some(
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        body.len(),
                        body
                    )
                    .into_bytes(),
                )
            }
        })
        .await;

    let client = reqwest::Client::new();
    let server_url = format!("http://{addr}");

    let new_tokens = refresh_session(
        &client,
        &server_url,
        &test_client_info(),
        &test_tokens(),
        None,
        &fast_retry_policy(),
    )
    .await
    .expect("refresh should recover after dropped connection");

    assert_eq!(new_tokens.session_token.reveal(), "recovered-session-token");
    assert_eq!(attempts.load(Ordering::SeqCst), 2);
    server.await.unwrap();
}

#[tokio::test]
async fn should_retry_token_request_on_transient_503() {
    let (addr, attempts, _request_lines, server) =
        spawn_multi_attempt_server(2, |attempt| async move {
            if attempt == 1 {
                Some(
                    b"HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                        .to_vec(),
                )
            } else {
                let body = r#"{"success":true,"data":{"sessionToken":"issued-session-token","validityInSecondsST":3600}}"#;
                Some(
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        body.len(),
                        body
                    )
                    .into_bytes(),
                )
            }
        })
        .await;

    let client = reqwest::Client::new();
    let server_url = format!("http://{addr}");

    let result = issue_token(
        &client,
        &server_url,
        &test_client_info(),
        &test_tokens(),
        None,
        None,
        &fast_retry_policy(),
    )
    .await
    .expect("issue_token should succeed after 503 retry");

    assert_eq!(result.session_token.reveal(), "issued-session-token");
    assert_eq!(result.validity_in_seconds, Some(3600));
    assert_eq!(attempts.load(Ordering::SeqCst), 2);
    server.await.unwrap();
}

async fn spawn_refresh_server<F, Fut>(
    responder: F,
) -> (SocketAddr, Arc<AtomicUsize>, tokio::task::JoinHandle<()>)
where
    F: Fn(usize) -> Fut + Send + Sync + 'static,
    Fut: std::future::Future<Output = Vec<u8>> + Send + 'static,
{
    let responder = Arc::new(responder);
    let (addr, attempts, _request_lines, handle) = spawn_multi_attempt_server(1, move |attempt| {
        let responder = responder.clone();
        async move { Some(responder(attempt).await) }
    })
    .await;
    (addr, attempts, handle)
}
