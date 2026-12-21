use crate::common::test_server::run_with_virtual_time;
use reqwest::{Method, StatusCode};
use sf_core::config::param_names;
use sf_core::config::param_store::ParamStore;
use sf_core::config::retry::{BackoffConfig, HttpPolicy, Jitter, RetryPolicy};
use sf_core::http::retry::{
    HttpContext, HttpError, LastStatus, RetryRules, execute_bytes_with_retry,
    execute_bytes_with_retry_capped, execute_with_retry,
};
use std::net::SocketAddr;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicUsize, Ordering},
};
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

#[test_case::test_case(false, 1; "attempt_limit_headers")]
#[test_case::test_case(true, 1; "attempt_limit_body")]
#[test_case::test_case(false, 2; "window_headers_retains_cause")]
#[test_case::test_case(true, 2; "window_body_retains_cause")]
#[tokio::test]
async fn should_preserve_transport_timeout_when_attempt_limit_and_budget_expire_together(
    send_headers: bool,
    max_attempts: u32,
) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let mut request = [0; 4096];
        let read = stream.read(&mut request).await.unwrap();
        assert!(read > 0, "the client must send a request");
        if send_headers {
            stream
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\n")
                .await
                .unwrap();
        }
        std::future::pending::<()>().await;
    });
    let client = reqwest::Client::new();
    let url = format!("http://{address}");
    let context = HttpContext::new(Method::GET, &url).with_retry_rules(RetryRules {
        retry_body_errors: true,
        ..Default::default()
    });
    let policy = RetryPolicy {
        max_attempts,
        max_elapsed: Some(Duration::from_millis(100)),
        ..Default::default()
    };

    let error = execute_bytes_with_retry_capped(|| client.get(&url), &context, &policy, 1024)
        .await
        .expect_err("the sole attempt must time out");
    server.abort();
    let source = std::error::Error::source(&error)
        .and_then(|source| source.downcast_ref::<reqwest::Error>())
        .expect("the timeout must remain in the standard error source chain");
    assert!(
        source.is_timeout(),
        "the original timeout must be retained: {error:?}"
    );
    if max_attempts == 1 {
        assert!(
            matches!(error, HttpError::Transport { .. }),
            "the explicit cap wins: {error:?}"
        );
    } else {
        assert!(
            matches!(
                error,
                HttpError::TransportDeadlineExceeded { attempts: 1, .. }
            ),
            "window exhaustion must retain attempt diagnostics: {error:?}"
        );
    }
}

#[test_case::test_case(false; "retryable_status")]
#[test_case::test_case(true; "unresponsive_endpoint")]
#[tokio::test]
async fn should_keep_crl_attempt_limits_and_http_timeout(stall: bool) {
    use sf_core::crl::cache::CrlCache;
    use sf_core::crl::config::CrlConfig;
    use sf_core::tls::RootStoreProvider;

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let attempts = Arc::new(AtomicUsize::new(0));
    let observed_attempts = attempts.clone();
    let server = tokio::spawn(async move {
        let mut stalled_streams = Vec::new();
        loop {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut request = [0; 4096];
            let read = stream.read(&mut request).await.unwrap();
            assert!(read > 0, "CRL requests must reach the endpoint");
            observed_attempts.fetch_add(1, Ordering::SeqCst);
            if stall {
                stalled_streams.push(stream);
            } else {
                stream.write_all(b"HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").await.unwrap();
            }
        }
    });
    let cache = CrlCache::new(
        CrlConfig {
            enable_disk_caching: false,
            enable_memory_caching: false,
            http_timeout: chrono::Duration::seconds(1),
            ..Default::default()
        },
        &RootStoreProvider::new(),
    )
    .expect("CRL client must be created");
    let result = run_with_virtual_time(
        async move { cache.get(&format!("http://{addr}/test.crl")).await },
        100,
    )
    .await;
    server.abort();
    assert!(result.is_err(), "the failing CRL endpoint must not succeed");
    assert_eq!(
        attempts.load(Ordering::SeqCst),
        6,
        "CRL must keep six attempts"
    );
}

#[test_case::test_case(false; "hard_budget")]
#[test_case::test_case(true; "query_start_window")]
#[tokio::test]
async fn should_retain_connection_refused_when_the_retry_window_ends(query: bool) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    drop(listener);
    let client = reqwest::Client::new();
    let policy = RetryPolicy {
        max_elapsed: Some(if query {
            Duration::from_millis(20)
        } else {
            Duration::from_secs(30)
        }),
        deadline_policy: if query {
            sf_core::config::retry::RetryDeadlinePolicy::StartAttemptsWithinWindow
        } else {
            sf_core::config::retry::RetryDeadlinePolicy::CompleteWithinBudget
        },
        backoff: BackoffConfig {
            base: Duration::from_secs(60),
            factor: 1.0,
            cap: Duration::from_secs(60),
            jitter: Jitter::None,
        },
        ..Default::default()
    };
    let error = execute_bytes_with_retry(
        || client.get(&url),
        &HttpContext::new(Method::GET, &url),
        &policy,
    )
    .await
    .expect_err("the closed endpoint must fail");
    assert!(
        matches!(&error, HttpError::TransportDeadlineExceeded { .. }),
        "expected sourced deadline: {error:?}"
    );
    let source = std::error::Error::source(&error)
        .and_then(|source| source.downcast_ref::<reqwest::Error>())
        .expect("the connection cause must be retained");
    assert!(
        source.is_connect(),
        "the original connection refusal must survive: {error:?}"
    );
}

#[tokio::test]
async fn should_recover_from_query_throttling_after_two_minutes() {
    let start = tokio::time::Instant::now();
    let (addr, attempts, _, server) = spawn_test_server(64, move |_| async move {
        if start.elapsed() < Duration::from_secs(120) {
            b"HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                .to_vec()
        } else {
            b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok".to_vec()
        }
    })
    .await;

    let result = run_with_virtual_time(
        async move {
            let policy = RetryPolicy::query(&ParamStore::new());
            let client = reqwest::Client::new();
            let url = format!("http://{addr}/queries/v1/query-request");
            let context =
                HttpContext::new(Method::POST, "/queries/v1/query-request").allow_post_retry();
            execute_bytes_with_retry(|| client.post(&url), &context, &policy).await
        },
        310,
    )
    .await;
    server.abort();

    assert_eq!(
        result.expect("query must recover after admission pressure clears"),
        b"ok"
    );
    assert!(
        attempts.load(Ordering::SeqCst) > 6,
        "query must outlive the previous six-attempt cutoff"
    );
    assert!(
        start.elapsed() >= Duration::from_secs(120),
        "query must wait for capacity recovery"
    );
    assert!(
        start.elapsed() < Duration::from_secs(300),
        "query must recover within the retry budget"
    );
}

#[test_case::test_case(false, 0; "persistent_throttling_keeps_diagnostics")]
#[test_case::test_case(true, 0; "capacity_returns_at_270_seconds")]
#[test_case::test_case(true, 45; "accepted_query_finishes_after_the_deadline")]
#[tokio::test]
async fn should_allow_query_recovery_through_270_seconds(
    recover_near_deadline: bool,
    response_delay_secs: u64,
) {
    let start = tokio::time::Instant::now();
    let attempt_times = Arc::new(Mutex::new(Vec::new()));
    let observed_times = attempt_times.clone();
    let (addr, attempts, _, server) = spawn_test_server(64, move |_| {
        let observed_times = observed_times.clone();
        async move {
            observed_times
                .lock()
                .expect("attempt times must be accessible")
                .push(start.elapsed());
            if recover_near_deadline && start.elapsed() >= Duration::from_secs(270) {
                tokio::time::sleep(Duration::from_secs(response_delay_secs)).await;
                return b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok"
                    .to_vec();
            }
            b"HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                .to_vec()
        }
    })
    .await;

    let result = run_with_virtual_time(
        async move {
            let policy = RetryPolicy::query(&ParamStore::new());
            let client = reqwest::Client::new();
            let url = format!("http://{addr}/queries/v1/query-request");
            let context =
                HttpContext::new(Method::POST, "/queries/v1/query-request").allow_post_retry();
            execute_bytes_with_retry(|| client.post(&url), &context, &policy).await
        },
        360,
    )
    .await;
    server.abort();

    if recover_near_deadline {
        assert_eq!(
            result.expect("capacity available near the deadline must be tried"),
            b"ok"
        );
        if response_delay_secs > 0 {
            assert!(start.elapsed() > Duration::from_secs(300));
        }
    } else {
        let error = result.expect_err("persistent throttling must exhaust the retry budget");
        match &error {
            HttpError::DeadlineExceeded {
                attempts: actual_attempts,
                last_status,
                ..
            } => {
                assert_eq!(*actual_attempts as usize, attempts.load(Ordering::SeqCst));
                assert_eq!(*last_status, LastStatus::Code(503));
            }
            other => panic!("expected retry deadline, got {other:?}"),
        }
        assert!(error.to_string().contains("last status 503"));
    }
    let times = attempt_times
        .lock()
        .expect("attempt times must be accessible");
    let last_attempt = times.last().expect("at least one request must be sent");
    assert!(
        *last_attempt >= Duration::from_secs(270),
        "last request was at {last_attempt:?}, before the final retry could be scheduled"
    );
    assert!(
        *last_attempt <= Duration::from_secs(302),
        "last request was too late: {last_attempt:?}"
    );
    assert!(
        attempts.load(Ordering::SeqCst) > 6,
        "budget must permit more than six attempts"
    );
}

#[tokio::test(start_paused = true)]
async fn should_not_send_a_query_retry_when_the_timer_wakes_four_seconds_late() {
    let (addr, attempts, _, server) = spawn_test_server(2, |attempt| async move {
        if attempt == 1 {
            b"HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                .to_vec()
        } else {
            b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok".to_vec()
        }
    })
    .await;
    let start = tokio::time::Instant::now();
    let task = tokio::spawn(async move {
        let policy = RetryPolicy {
            max_elapsed: Some(Duration::from_secs(1)),
            backoff: BackoffConfig {
                base: Duration::from_millis(100),
                factor: 2.0,
                cap: Duration::from_secs(60),
                jitter: Jitter::None,
            },
            ..RetryPolicy::query(&ParamStore::new())
        };
        let client = reqwest::Client::new();
        let url = format!("http://{addr}/queries/v1/query-request");
        let context =
            HttpContext::new(Method::POST, "/queries/v1/query-request").allow_post_retry();
        execute_bytes_with_retry(|| client.post(&url), &context, &policy).await
    });

    // Let the first response schedule its 200 ms backoff without advancing the clock.
    for _ in 0..1000 {
        tokio::task::yield_now().await;
    }
    assert_eq!(attempts.load(Ordering::SeqCst), 1);
    assert_eq!(start.elapsed(), Duration::ZERO);
    tokio::time::advance(Duration::from_secs(5)).await;

    let result = task.await.unwrap();
    server.abort();
    assert!(
        matches!(
            result,
            Err(HttpError::DeadlineExceeded {
                attempts: 1,
                last_status: LastStatus::Code(503),
                ..
            })
        ),
        "unexpected result: {result:?}"
    );
    assert_eq!(attempts.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn should_use_a_longer_existing_request_timeout_for_query_recovery() {
    let start = tokio::time::Instant::now();
    let (addr, _, _, server) = spawn_test_server(64, move |_| async move {
        if start.elapsed() < Duration::from_secs(450) {
            b"HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                .to_vec()
        } else {
            b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok".to_vec()
        }
    })
    .await;
    let result = run_with_virtual_time(
        async move {
            let mut settings = ParamStore::new();
            settings.insert(
                param_names::REQUEST_TIMEOUT,
                sf_core::config::settings::Setting::Int(600),
            );
            let policy = RetryPolicy::query(&settings);
            let client = reqwest::Client::new();
            let url = format!("http://{addr}/queries/v1/query-request");
            let context =
                HttpContext::new(Method::POST, "/queries/v1/query-request").allow_post_retry();
            execute_bytes_with_retry(|| client.post(&url), &context, &policy).await
        },
        610,
    )
    .await;
    server.abort();
    assert_eq!(
        result.expect("a configured 600-second window must permit recovery after 450 seconds"),
        b"ok"
    );
}

#[tokio::test]
async fn should_not_send_a_final_attempt_after_a_shorter_request_timeout() {
    let start = tokio::time::Instant::now();
    let last_attempt = Arc::new(Mutex::new(Duration::ZERO));
    let observed_last = last_attempt.clone();
    let (addr, attempts, _, server) = spawn_test_server(64, move |_| {
        let observed_last = observed_last.clone();
        async move {
            *observed_last
                .lock()
                .expect("attempt time must be accessible") = start.elapsed();
            b"HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                .to_vec()
        }
    })
    .await;
    let result = run_with_virtual_time(
        async move {
            let mut settings = ParamStore::new();
            settings.insert(
                param_names::REQUEST_TIMEOUT,
                sf_core::config::settings::Setting::Int(30),
            );
            let mut policy = RetryPolicy::http(&settings);
            policy.backoff = BackoffConfig {
                base: Duration::from_secs(10),
                factor: 1.0,
                cap: Duration::from_secs(10),
                jitter: Jitter::None,
            };
            let client = reqwest::Client::new();
            let url = format!("http://{addr}/status");
            execute_bytes_with_retry(
                || client.get(&url),
                &HttpContext::new(Method::GET, "/status"),
                &policy,
            )
            .await
        },
        40,
    )
    .await;
    server.abort();
    assert!(matches!(result, Err(HttpError::DeadlineExceeded { .. })));
    assert!(
        *last_attempt
            .lock()
            .expect("attempt time must be accessible")
            < Duration::from_secs(30)
    );
    assert!(attempts.load(Ordering::SeqCst) > 1);
    assert!(start.elapsed() <= Duration::from_secs(32));
    let last = *last_attempt
        .lock()
        .expect("attempt time must be accessible");
    assert!(
        start.elapsed().saturating_sub(last) <= Duration::from_secs(2),
        "hard budget must fail immediately after its last request, not sleep until expiry"
    );
}

#[tokio::test]
async fn should_give_the_final_request_its_configured_per_attempt_timeout() {
    let (addr, attempts, _, server) = spawn_test_server(2, |attempt| async move {
        if attempt > 1 {
            tokio::time::sleep(Duration::from_secs(60)).await;
        }
        b"HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            .to_vec()
    })
    .await;
    let start = tokio::time::Instant::now();
    let result = run_with_virtual_time(
        async move {
            let mut settings = ParamStore::new();
            settings.insert(
                param_names::RETRY_WINDOW,
                sf_core::config::settings::Setting::Int(3),
            );
            let mut policy = RetryPolicy::query(&settings);
            policy.per_request_timeout = Some(Duration::from_secs(50));
            policy.backoff = BackoffConfig {
                base: Duration::from_secs(10),
                cap: Duration::from_secs(10),
                factor: 1.0,
                jitter: Jitter::None,
            };
            let client = reqwest::Client::new();
            let url = format!("http://{addr}/queries/v1/query-request");
            let context =
                HttpContext::new(Method::POST, "/queries/v1/query-request").allow_post_retry();
            execute_bytes_with_retry(|| client.post(&url), &context, &policy).await
        },
        70,
    )
    .await;
    server.abort();
    assert!(
        matches!(
            result,
            Err(HttpError::TransportDeadlineExceeded { attempts: 2, .. })
        ),
        "final request must time out with its diagnostics: {result:?}"
    );
    assert_eq!(attempts.load(Ordering::SeqCst), 2);
    assert!(start.elapsed() >= Duration::from_secs(53));
    assert!(
        start.elapsed() <= Duration::from_secs(60),
        "the final request must use its 50-second timeout: {:?}",
        start.elapsed()
    );
}

#[tokio::test]
async fn should_allow_a_query_response_after_a_short_retry_window() {
    let (addr, attempts, _, server) = spawn_test_server(1, |_| async move {
        tokio::time::sleep(Duration::from_secs(40)).await;
        b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok".to_vec()
    })
    .await;
    let result = run_with_virtual_time(
        async move {
            let mut settings = ParamStore::new();
            settings.insert(
                param_names::RETRY_WINDOW,
                sf_core::config::settings::Setting::Int(30),
            );
            let policy = RetryPolicy::query(&settings);
            let client = reqwest::Client::new();
            let url = format!("http://{addr}/queries/v1/query-request");
            let context =
                HttpContext::new(Method::POST, "/queries/v1/query-request").allow_post_retry();
            execute_bytes_with_retry(|| client.post(&url), &context, &policy).await
        },
        60,
    )
    .await;
    server.abort();
    assert_eq!(
        result.expect("a successful accepted query must not be cut short by the retry window"),
        b"ok"
    );
    assert_eq!(
        attempts.load(Ordering::SeqCst),
        1,
        "accepted query must not be resubmitted"
    );
}

#[test_case::test_case(true; "late_accepted_query_finishes")]
#[test_case::test_case(false; "late_failure_is_not_replayed_after_the_window")]
#[tokio::test]
async fn should_keep_the_full_timeout_for_a_late_query_attempt(success: bool) {
    let (addr, attempts, _, server) = spawn_test_server(64, move |attempt| async move {
        if attempt == 1 {
            return b"HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_vec();
        }
        if attempt == 2 {
            tokio::time::sleep(Duration::from_secs(45)).await;
            if !success {
                return b"HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_vec();
            }
        }
        b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok".to_vec()
    }).await;
    let start = tokio::time::Instant::now();
    let result = run_with_virtual_time(
        async move {
            let mut policy = RetryPolicy::query(&ParamStore::new());
            policy.backoff = BackoffConfig {
                base: Duration::from_secs(280),
                cap: Duration::from_secs(280),
                factor: 1.0,
                jitter: Jitter::None,
            };
            let client = reqwest::Client::new();
            let url = format!("http://{addr}/queries/v1/query-request");
            let context =
                HttpContext::new(Method::POST, "/queries/v1/query-request").allow_post_retry();
            execute_bytes_with_retry(|| client.post(&url), &context, &policy).await
        },
        370,
    )
    .await;
    server.abort();
    if success {
        assert_eq!(
            result.expect("an accepted late query must finish normally"),
            b"ok"
        );
    } else {
        assert!(
            matches!(
                result,
                Err(HttpError::DeadlineExceeded {
                    attempts: 2,
                    last_status: LastStatus::Code(503),
                    ..
                })
            ),
            "late failure must end without another submit: {result:?}"
        );
    }
    assert_eq!(
        attempts.load(Ordering::SeqCst),
        2,
        "query must not be replayed after the start window closes"
    );
    assert!(start.elapsed() >= Duration::from_secs(325));
}

struct FailingLoginDns {
    attempts: Arc<AtomicUsize>,
}

impl reqwest::dns::Resolve for FailingLoginDns {
    fn resolve(&self, _name: reqwest::dns::Name) -> reqwest::dns::Resolving {
        self.attempts.fetch_add(1, Ordering::SeqCst);
        Box::pin(async {
            Err(std::io::Error::new(std::io::ErrorKind::NotFound, "test NXDOMAIN").into())
        })
    }
}

#[tokio::test]
async fn should_preserve_dns_failure_with_the_remaining_login_budget() {
    let attempts = Arc::new(AtomicUsize::new(0));
    let observed = attempts.clone();
    let start = tokio::time::Instant::now();
    let result = run_with_virtual_time(
        async move {
            let mut policy = RetryPolicy::login(&ParamStore::new());
            let deadline = tokio::time::Instant::now() + Duration::from_secs(120);
            policy.operation_deadline = Some(deadline);
            tokio::time::sleep(Duration::from_secs(80)).await;
            let client = reqwest::Client::builder()
                .no_proxy()
                .dns_resolver(Arc::new(FailingLoginDns { attempts: observed }))
                .build()
                .expect("DNS test client must build");
            let context =
                HttpContext::new(Method::POST, "/session/v1/login-request").allow_post_retry();
            tokio::time::timeout_at(
                deadline,
                execute_bytes_with_retry(
                    || client.post("http://mistyped-account.test/session/v1/login-request"),
                    &context,
                    &policy,
                ),
            )
            .await
        },
        130,
    )
    .await;
    let error = result
        .expect("inner error must surface before the generic login timeout")
        .expect_err("login must fail DNS resolution");
    assert!(
        matches!(error, HttpError::Transport { .. }),
        "the original DNS source must survive: {error:?}"
    );
    assert!(format!("{error:?}").contains("test NXDOMAIN"));
    assert!(attempts.load(Ordering::SeqCst) > 1);
    assert!(start.elapsed() < Duration::from_secs(120));
}

#[tokio::test]
async fn should_honor_a_shorter_query_operation_timeout_during_retries() {
    let (addr, attempts, _, server) = spawn_test_server(64, |_| async move {
        b"HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            .to_vec()
    })
    .await;
    let start = tokio::time::Instant::now();

    let result = run_with_virtual_time(
        async move {
            let policy = RetryPolicy::query(&ParamStore::new());
            let client = reqwest::Client::new();
            let url = format!("http://{addr}/queries/v1/query-request");
            let context =
                HttpContext::new(Method::POST, "/queries/v1/query-request").allow_post_retry();
            tokio::time::timeout(
                Duration::from_secs(30),
                execute_bytes_with_retry(|| client.post(&url), &context, &policy),
            )
            .await
        },
        40,
    )
    .await;
    server.abort();

    assert!(
        result.is_err(),
        "shorter operation deadline must cancel HTTP retries"
    );
    assert!(start.elapsed() >= Duration::from_secs(30));
    assert!(start.elapsed() <= Duration::from_secs(32));
    assert!(
        attempts.load(Ordering::SeqCst) > 1,
        "operation must retry before its deadline"
    );
}

#[tokio::test]
async fn should_preserve_the_final_response_when_oauth_retry_budget_cannot_fit_a_delay() {
    let (addr, attempts, _, server) = spawn_test_server(1, |_| async move {
        b"HTTP/1.1 503 Service Unavailable\r\nContent-Length: 11\r\nConnection: close\r\n\r\nunavailable".to_vec()
    }).await;
    let policy = RetryPolicy {
        max_elapsed: Some(Duration::from_secs(1)),
        backoff: BackoffConfig {
            base: Duration::from_secs(10),
            factor: 2.0,
            cap: Duration::from_secs(60),
            jitter: Jitter::None,
        },
        ..RetryPolicy::default()
    };
    let context = HttpContext::new(Method::POST, "/oauth/token")
        .allow_post_retry()
        .with_retry_rules(RetryRules {
            return_exhausted_response: true,
            ..RetryRules::default()
        });
    let client = reqwest::Client::new();
    let url = format!("http://{addr}/oauth/token");
    let response = execute_with_retry(
        || client.post(&url),
        &context,
        &policy,
        |response| async { Ok(response) },
    )
    .await
    .expect("OAuth must retain the final HTTP response for error parsing");

    assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(
        response
            .text()
            .await
            .expect("final response body must be readable"),
        "unavailable"
    );
    assert_eq!(attempts.load(Ordering::SeqCst), 1);
    server
        .await
        .expect("test server must finish after its only response");
}

#[tokio::test]
async fn should_retry_get_after_transient_failure() {
    // Given a server that fails once then succeeds
    let (addr, attempts, _targets, server) = spawn_test_server(2, |attempt| async move {
        if attempt == 1 {
            b"HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\nRetry-After: 0\r\nConnection: close\r\n\r\n"
                .to_vec()
        } else {
            b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok".to_vec()
        }
    })
    .await;

    let client = reqwest::Client::new();
    let url = format!("http://{}", addr);
    let http_ctx = HttpContext::new(Method::GET, url.clone());

    // When the helper executes the request
    let body = execute_bytes_with_retry(|| client.get(&url), &http_ctx, &RetryPolicy::default())
        .await
        .expect("retry to succeed");

    // Then it should have retried once and returned the successful body
    assert_eq!(body, b"ok");
    assert_eq!(attempts.load(Ordering::SeqCst), 2);
    server.await.unwrap();
}

#[tokio::test]
async fn should_fail_when_retry_after_exceeds_deadline() {
    // Given a retry policy with a tight deadline and a server that responds with a Retry-After that is after the deadline
    let (addr, _, _targets, server) = spawn_test_server(1, |_| async move {
        b"HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\nRetry-After: 5\r\nConnection: close\r\n\r\n"
            .to_vec()
    })
    .await;

    let client = reqwest::Client::new();
    let url = format!("http://{}", addr);
    let http_ctx = HttpContext::new(Method::GET, url.clone());
    let policy = RetryPolicy {
        http: HttpPolicy {
            retry_safe_reads: true,
            retry_idempotent_writes: true,
            retry_post_patch: false,
        },
        max_attempts: 3,
        backoff: BackoffConfig {
            base: Duration::from_millis(10),
            factor: 1.0,
            cap: Duration::from_millis(10),
            jitter: Jitter::None,
        },
        // Use 2 seconds to avoid race with deadline check on slow CI,
        // but still less than the 5-second Retry-After from server
        max_elapsed: Some(Duration::from_secs(2)),
        deadline_policy: sf_core::config::retry::RetryDeadlinePolicy::CompleteWithinBudget,
        operation_deadline: None,
        per_request_timeout: None,
        ..RetryPolicy::default()
    };

    // When the helper executes the request
    let err = execute_bytes_with_retry(|| client.get(&url), &http_ctx, &policy)
        .await
        .expect_err("should exceed retry-after budget");

    // Then it should return a Retry-After exceeded error
    match err {
        HttpError::RetryAfterExceeded {
            last_status: LastStatus::Code(503),
            ..
        } => {}
        other => panic!("expected RetryAfterExceeded, got {other:?}"),
    }
    server.await.unwrap();
}

#[tokio::test]
async fn should_check_retry_after_against_budget_left_after_slow_response() {
    // Given a server that answers slowly with a Retry-After that fits the whole budget but not what is left of it
    let (addr, attempts, _targets, server) = spawn_test_server(1, |_| async move {
        tokio::time::sleep(Duration::from_millis(1500)).await;
        b"HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\nRetry-After: 1\r\nConnection: close\r\n\r\n"
            .to_vec()
    })
    .await;

    let client = reqwest::Client::new();
    let url = format!("http://{}", addr);
    let http_ctx = HttpContext::new(Method::GET, url.clone());
    let policy = RetryPolicy {
        max_attempts: 3,
        max_elapsed: Some(Duration::from_secs(2)),
        deadline_policy: sf_core::config::retry::RetryDeadlinePolicy::CompleteWithinBudget,
        operation_deadline: None,
        per_request_timeout: None,
        ..RetryPolicy::default()
    };

    // When the helper executes the request
    let err = execute_bytes_with_retry(|| client.get(&url), &http_ctx, &policy)
        .await
        .expect_err("the Retry-After does not fit in the budget left");

    // Then it stops before sleeping instead of sleeping past the deadline
    match err {
        HttpError::RetryAfterExceeded {
            retry_after,
            remaining,
            ..
        } => {
            assert_eq!(retry_after, Duration::from_secs(1));
            assert!(
                remaining < retry_after,
                "remaining {remaining:?} must be measured after the response"
            );
        }
        other => panic!("expected RetryAfterExceeded, got {other:?}"),
    }
    assert_eq!(attempts.load(Ordering::SeqCst), 1);
    server.await.unwrap();
}

#[tokio::test]
async fn should_retry_idempotent_put_after_transient_failure() {
    // Given an idempotent PUT request that fails once then succeeds
    let (addr, attempts, _targets, server) = spawn_test_server(2, |attempt| async move {
        if attempt == 1 {
            b"HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\nRetry-After: 0\r\nConnection: close\r\n\r\n"
                .to_vec()
        } else {
            b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok".to_vec()
        }
    })
    .await;

    let client = reqwest::Client::new();
    let url = format!("http://{}", addr);
    let http_ctx = HttpContext::new(Method::PUT, url.clone()).with_idempotent(true);

    // When the helper executes the request
    let body = execute_bytes_with_retry(
        || client.put(&url).body("payload"),
        &http_ctx,
        &RetryPolicy::default(),
    )
    .await
    .expect("retry to succeed");

    // Then it should have retried once and returned the successful body
    assert_eq!(body, b"ok");
    assert_eq!(attempts.load(Ordering::SeqCst), 2);
    server.await.unwrap();
}

#[tokio::test]
async fn should_fail_after_reaching_max_attempts() {
    // Given a server that always fails with a retryable status
    let (addr, attempts, _targets, server) = spawn_test_server(2, |_| async move {
        b"HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\nRetry-After: 0\r\nConnection: close\r\n\r\n"
            .to_vec()
    })
    .await;

    let client = reqwest::Client::new();
    let url = format!("http://{}", addr);
    let http_ctx = HttpContext::new(Method::GET, url.clone()).with_idempotent(true);
    let policy = RetryPolicy {
        http: HttpPolicy {
            retry_safe_reads: true,
            retry_idempotent_writes: true,
            retry_post_patch: false,
        },
        max_attempts: 2,
        backoff: BackoffConfig {
            base: Duration::from_millis(10),
            factor: 1.0,
            cap: Duration::from_millis(10),
            jitter: Jitter::None,
        },
        max_elapsed: Some(Duration::from_secs(5)),
        deadline_policy: sf_core::config::retry::RetryDeadlinePolicy::CompleteWithinBudget,
        operation_deadline: None,
        per_request_timeout: None,
        ..RetryPolicy::default()
    };

    // When the helper executes the request
    let err = execute_bytes_with_retry(|| client.get(&url), &http_ctx, &policy)
        .await
        .expect_err("should stop after max attempts");

    // Then it should return a max attempts error
    match err {
        HttpError::MaxAttempts {
            attempts,
            last_status,
            ..
        } => {
            assert_eq!(attempts, 2);
            assert_eq!(last_status, StatusCode::SERVICE_UNAVAILABLE);
        }
        other => panic!("expected MaxAttempts, got {other:?}"),
    }
    assert_eq!(attempts.load(Ordering::SeqCst), 2);
    server.await.unwrap();
}

/// Demonstrates sync-style behavior: no retry, fails on first transient error
#[tokio::test]
async fn sync_style_fails_on_transient_error() {
    // Given a server that fails once then succeeds
    let (addr, attempts, _targets, server) = spawn_test_server(2, |attempt| async move {
        if attempt == 1 {
            b"HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                .to_vec()
        } else {
            b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok".to_vec()
        }
    })
    .await;

    let client = reqwest::Client::new();
    let url = format!("http://{}", addr);

    // When using direct execute (sync-style, no retry wrapper)
    let response = client.get(&url).send().await.expect("request to complete");

    // Then it fails with 503 - no retry attempted
    assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(attempts.load(Ordering::SeqCst), 1); // Only one attempt
    drop(server); // Clean up (server still waiting for second connection)
}

/// Demonstrates async-style behavior: retries transient errors, succeeds
#[tokio::test]
async fn async_style_retries_transient_error() {
    // Given a server that fails once then succeeds (same setup)
    let (addr, attempts, _targets, server) = spawn_test_server(2, |attempt| async move {
        if attempt == 1 {
            b"HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\nRetry-After: 0\r\nConnection: close\r\n\r\n"
                .to_vec()
        } else {
            b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok".to_vec()
        }
    })
    .await;

    let client = reqwest::Client::new();
    let url = format!("http://{}", addr);
    let http_ctx = HttpContext::new(Method::GET, url.clone());

    // When using execute_with_retry (async-style)
    let body = execute_bytes_with_retry(|| client.get(&url), &http_ctx, &RetryPolicy::default())
        .await
        .expect("retry to succeed");

    // Then it retries and succeeds
    assert_eq!(body, b"ok");
    assert_eq!(attempts.load(Ordering::SeqCst), 2); // Two attempts
    server.await.unwrap();
}

#[tokio::test]
async fn should_retry_after_connection_reset() {
    // Given a server that resets the connection on first attempt, then succeeds
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let attempts = Arc::new(AtomicUsize::new(0));
    let attempts_clone = attempts.clone();

    let server = tokio::spawn(async move {
        loop {
            let (mut stream, _) = listener.accept().await.unwrap();
            let attempt = attempts_clone.fetch_add(1, Ordering::SeqCst) + 1;

            if attempt == 1 {
                // First attempt: accept connection then immediately close (connection reset)
                drop(stream);
            } else {
                // Second attempt: read request and respond successfully
                let mut buf = [0u8; 1024];
                let _ = stream.read(&mut buf).await;
                let response =
                    b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok";
                stream.write_all(response).await.unwrap();
                let _ = stream.shutdown().await;
                break;
            }
        }
    });

    let client = reqwest::Client::new();
    let url = format!("http://{}", addr);
    let http_ctx = HttpContext::new(Method::GET, url.clone());

    // When the helper executes the request
    let body = execute_bytes_with_retry(|| client.get(&url), &http_ctx, &RetryPolicy::default())
        .await
        .expect("should retry after connection reset");

    // Then it should have retried and succeeded
    assert_eq!(body, b"ok");
    assert_eq!(attempts.load(Ordering::SeqCst), 2);
    server.await.unwrap();
}

#[tokio::test]
async fn should_not_retry_401_unauthorized() {
    // Given a server that returns 401 Unauthorized
    let (addr, attempts, _targets, server) = spawn_test_server(1, |_| async move {
        b"HTTP/1.1 401 Unauthorized\r\nContent-Length: 16\r\nConnection: close\r\n\r\nSession expired".to_vec()
    })
    .await;

    let client = reqwest::Client::new();
    let url = format!("http://{}", addr);
    let http_ctx = HttpContext::new(Method::GET, url.clone());

    // When the helper executes the request
    let result =
        execute_bytes_with_retry(|| client.get(&url), &http_ctx, &RetryPolicy::default()).await;

    // Then it should NOT retry (401 is not retryable) and return the response
    // The caller is responsible for handling 401 as session expired
    assert!(result.is_err()); // 401 is surfaced as Transport error
    assert_eq!(attempts.load(Ordering::SeqCst), 1); // No retry
    server.await.unwrap();
}

#[tokio::test]
async fn should_follow_307_redirect_to_a_relative_location() {
    // Given a server that responds with a 307 pointing at a relative path,
    // then 200 OK on the redirected request
    let (addr, attempts, targets, server) = spawn_test_server(2, |attempt| async move {
        if attempt == 1 {
            b"HTTP/1.1 307 Temporary Redirect\r\nLocation: /redirected\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_vec()
        } else {
            b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok".to_vec()
        }
    })
    .await;

    let client = reqwest::Client::new();
    let url = format!("http://{}", addr);
    let http_ctx = HttpContext::new(Method::GET, url.clone());

    // When the helper executes the request
    let body = execute_bytes_with_retry(|| client.get(&url), &http_ctx, &RetryPolicy::default())
        .await
        .expect("redirect to be followed and request to succeed");

    // Then the client should have transparently followed the redirect and
    // returned the final response's body
    assert_eq!(body, b"ok");
    assert_eq!(attempts.load(Ordering::SeqCst), 2);
    assert_eq!(
        targets.lock().unwrap().as_slice(),
        ["/", "/redirected"],
        "second request must follow Location: /redirected"
    );
    server.await.unwrap();
}

#[tokio::test]
async fn should_follow_308_redirect_to_a_relative_location() {
    // Given a server that responds with a 308 pointing at a relative path,
    // then 200 OK on the redirected request
    let (addr, attempts, targets, server) = spawn_test_server(2, |attempt| async move {
        if attempt == 1 {
            b"HTTP/1.1 308 Permanent Redirect\r\nLocation: /redirected\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_vec()
        } else {
            b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok".to_vec()
        }
    })
    .await;

    let client = reqwest::Client::new();
    let url = format!("http://{}", addr);
    let ctx = HttpContext::new(Method::GET, url.clone());

    // When the helper executes the request
    let body = execute_bytes_with_retry(|| client.get(&url), &ctx, &RetryPolicy::default())
        .await
        .expect("redirect to be followed and request to succeed");

    // Then the client should have transparently followed the redirect and
    // returned the final response's body
    assert_eq!(body, b"ok");
    assert_eq!(attempts.load(Ordering::SeqCst), 2);
    assert_eq!(
        targets.lock().unwrap().as_slice(),
        ["/", "/redirected"],
        "second request must follow Location: /redirected"
    );
    server.await.unwrap();
}

#[tokio::test]
async fn should_retry_get_after_429_too_many_requests() {
    // Given a server that returns 429 once then succeeds
    let (addr, attempts, _targets, server) = spawn_test_server(2, |attempt| async move {
        if attempt == 1 {
            b"HTTP/1.1 429 Too Many Requests\r\nContent-Length: 0\r\nRetry-After: 0\r\nConnection: close\r\n\r\n"
                .to_vec()
        } else {
            b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok".to_vec()
        }
    })
    .await;

    let client = reqwest::Client::new();
    let url = format!("http://{}", addr);
    let http_ctx = HttpContext::new(Method::GET, url.clone());

    // When the helper executes the request
    let body = execute_bytes_with_retry(|| client.get(&url), &http_ctx, &RetryPolicy::default())
        .await
        .expect("retry to succeed");

    // Then it should have retried once and returned the successful body
    assert_eq!(body, b"ok");
    assert_eq!(attempts.load(Ordering::SeqCst), 2);
    server.await.unwrap();
}

#[tokio::test]
async fn should_accumulate_backoff_wall_clock_across_retries() {
    // Given a server that fails with a retryable status 3 times (no
    // Retry-After header, so the computed backoff curve applies rather than
    // a server-dictated delay), then succeeds on the 4th attempt. The retry
    // loop seeds sleep_ms at `base` and computes each next delay as
    // `max(prev, base) * factor`, so base=50ms/factor=2/no jitter yields the
    // sequence 100ms, 200ms, 400ms between attempts.
    let (addr, attempts, _targets, server) = spawn_test_server(4, |attempt| async move {
        if attempt < 4 {
            b"HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                .to_vec()
        } else {
            b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok".to_vec()
        }
    })
    .await;

    let client = reqwest::Client::new();
    let url = format!("http://{}", addr);
    let http_ctx = HttpContext::new(Method::GET, url.clone());
    let policy = RetryPolicy {
        http: HttpPolicy {
            retry_safe_reads: true,
            retry_idempotent_writes: true,
            retry_post_patch: false,
        },
        max_attempts: 4,
        backoff: BackoffConfig {
            base: Duration::from_millis(50),
            factor: 2.0,
            cap: Duration::from_secs(10),
            jitter: Jitter::None,
        },
        max_elapsed: None,
        deadline_policy: sf_core::config::retry::RetryDeadlinePolicy::CompleteWithinBudget,
        operation_deadline: None,
        per_request_timeout: None,
        ..RetryPolicy::default()
    };

    // When the helper executes the request
    let start = Instant::now();
    let body = execute_bytes_with_retry(|| client.get(&url), &http_ctx, &policy)
        .await
        .expect("retry to eventually succeed");
    let elapsed = start.elapsed();

    // Then it retries 3 times (backed off 100ms, 200ms, 400ms) before succeeding on attempt 4
    assert_eq!(body, b"ok");
    assert_eq!(attempts.load(Ordering::SeqCst), 4);

    // And cumulative backoff wall-clock time is at least 100+200+400 = 700ms —
    // the shape of the curve is unit-tested elsewhere, this proves the summed
    // elapsed time actually observed end to end.
    assert!(
        elapsed >= Duration::from_millis(700),
        "expected cumulative backoff >= 700ms (100+200+400), took {:?}",
        elapsed
    );
    server.await.unwrap();
}

fn http_request_target(request: &[u8]) -> String {
    let first_line = request
        .split(|&b| b == b'\n')
        .next()
        .and_then(|line| std::str::from_utf8(line).ok())
        .unwrap_or("");
    first_line
        .split_whitespace()
        .nth(1)
        .unwrap_or("")
        .to_string()
}

async fn spawn_test_server<F, Fut>(
    max_attempts: usize,
    responder: F,
) -> (
    SocketAddr,
    Arc<AtomicUsize>,
    Arc<Mutex<Vec<String>>>,
    tokio::task::JoinHandle<()>,
)
where
    F: Fn(usize) -> Fut + Send + Sync + 'static,
    Fut: std::future::Future<Output = Vec<u8>> + Send + 'static,
{
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let attempts = Arc::new(AtomicUsize::new(0));
    let attempts_clone = attempts.clone();
    let targets = Arc::new(Mutex::new(Vec::new()));
    let targets_clone = targets.clone();
    let responder = Arc::new(responder);

    let handle = tokio::spawn(async move {
        loop {
            let (mut stream, _) = listener.accept().await.unwrap();
            let attempt = attempts_clone.fetch_add(1, Ordering::SeqCst) + 1;
            let responder = responder.clone();
            let mut buf = [0u8; 1024];
            let n = stream.read(&mut buf).await.unwrap_or(0);
            targets_clone
                .lock()
                .unwrap()
                .push(http_request_target(&buf[..n]));
            let response = responder(attempt).await;
            stream.write_all(&response).await.unwrap();
            let _ = stream.shutdown().await;
            if attempt >= max_attempts {
                break;
            }
        }
    });

    (addr, attempts, targets, handle)
}
