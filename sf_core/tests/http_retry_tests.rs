use sf_core::config::retry::{Jitter, RetryPolicy};
use std::time::Duration;

#[test]
fn defaults_are_sane() {
    let p = RetryPolicy::default();
    assert!(p.http.retry_safe_reads);
    assert!(p.http.retry_idempotent_writes);
    assert!(!p.http.retry_post_patch);
    assert_eq!(p.max_attempts, 16);
    assert_eq!(p.backoff.base, Duration::from_secs(1));
    assert!(matches!(p.backoff.jitter, Jitter::Symmetric));
    assert_eq!(p.max_elapsed, None);
    let http = RetryPolicy::http(&sf_core::config::param_store::ParamStore::new());
    assert_eq!(http.max_elapsed, Some(Duration::from_secs(300)));
}

#[test]
fn default_query_options_use_an_inactivity_timeout() {
    let options = sf_core::rest::snowflake::QueryOptions::default();
    assert_eq!(
        options.retry_policy.deadline_policy,
        sf_core::config::retry::RetryDeadlinePolicy::StartAttemptsWithinWindow
    );
    assert_eq!(options.retry_policy.per_request_timeout, None);
    assert_eq!(
        options.retry_policy.query_read_timeout,
        Some(Duration::from_secs(60))
    );
}
