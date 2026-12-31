use crate::config::retry::{BackoffConfig, HttpPolicy, Jitter, RetryDeadlinePolicy, RetryPolicy};
use crate::http::dpop::DPoPBinding;
use rand::{Rng, rng};
use reqwest::{Method, Response, StatusCode};
use snafu::{IntoError, Location, ResultExt, Snafu};
use std::collections::BTreeSet;
use std::time::Duration;
use tokio::time::Instant;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RetryableStatuses {
    #[default]
    FromPolicy,
    TimeoutThrottledOrServerError,
    ThrottledOrUnavailable,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RetryableSendErrors {
    #[default]
    AnyTransport,
    TransportExceptDecode,
    ConnectOnly,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RetryRules {
    pub statuses: RetryableStatuses,
    pub send_errors: RetryableSendErrors,
    pub retry_body_errors: bool,
    pub return_exhausted_response: bool,
}

impl RetryRules {
    fn retries_status(&self, status: StatusCode, extra: &BTreeSet<u16>) -> bool {
        match self.statuses {
            RetryableStatuses::FromPolicy => should_retry_status(status, extra),
            RetryableStatuses::TimeoutThrottledOrServerError => {
                status == StatusCode::REQUEST_TIMEOUT
                    || status == StatusCode::TOO_MANY_REQUESTS
                    || status.is_server_error()
            }
            RetryableStatuses::ThrottledOrUnavailable => {
                status == StatusCode::TOO_MANY_REQUESTS || status == StatusCode::SERVICE_UNAVAILABLE
            }
        }
    }

    fn retries_send_error(&self, err: &reqwest::Error) -> bool {
        is_retryable_transport(err)
            && match self.send_errors {
                RetryableSendErrors::AnyTransport => true,
                RetryableSendErrors::TransportExceptDecode => !err.is_decode(),
                RetryableSendErrors::ConnectOnly => err.is_connect(),
            }
    }

    fn retries_body_error(&self, err: &HttpError) -> bool {
        self.retry_body_errors
            && match err {
                HttpError::Transport { source, .. } => is_retryable_transport(source),
                HttpError::BodyReadTimeout { .. } => true,
                _ => false,
            }
    }
}

#[derive(Clone, Debug)]
pub struct HttpContext {
    pub method: Method,
    pub path: String,
    /// Whether the request is known idempotent server-side (e.g., PUT/DELETE semantics).
    pub idempotent: bool,
    /// Whether to allow POST/PATCH retries for this request (overrides global default).
    pub allow_post_retry: bool,
    /// How long one attempt may wait for the response headers. An attempt that
    /// waits longer is retried like a transport error. Backoff sleeps between
    /// attempts do not count. `None` means no such timer.
    pub response_timeout: Option<Duration>,
    pub retry_rules: RetryRules,
    dpop: Option<DPoPBinding>,
}

impl HttpContext {
    /// Construct a context with sensible defaults for the supplied method and path.
    pub fn new(method: Method, path: impl Into<String>) -> Self {
        let method_clone = method.clone();
        Self {
            idempotent: matches!(method_clone, Method::PUT | Method::DELETE),
            allow_post_retry: false,
            response_timeout: None,
            retry_rules: RetryRules::default(),
            dpop: None,
            method,
            path: path.into(),
        }
    }

    pub fn with_response_timeout(mut self, timeout: Duration) -> Self {
        self.response_timeout = Some(timeout);
        self
    }

    /// Mark this context as explicitly idempotent (useful for DELETE, PUT, or POST overrides).
    pub fn with_idempotent(mut self, idempotent: bool) -> Self {
        self.idempotent = idempotent;
        self
    }

    /// Allow POST/PATCH retries for this particular request.
    pub fn allow_post_retry(mut self) -> Self {
        self.allow_post_retry = true;
        self
    }

    pub fn with_retry_rules(mut self, rules: RetryRules) -> Self {
        self.retry_rules = rules;
        self
    }

    /// Sign every attempt with a fresh DPoP proof when the request's token is bound.
    pub(crate) fn with_dpop(mut self, dpop: Option<DPoPBinding>) -> Self {
        self.dpop = dpop;
        self
    }
}

async fn send_attempt(
    req_builder: reqwest::RequestBuilder,
    dpop: Option<&DPoPBinding>,
) -> reqwest::Result<Response> {
    let Some(dpop) = dpop else {
        return req_builder.send().await;
    };
    let (client, request) = req_builder.build_split();
    dpop.send(&client, request?).await
}

#[derive(Debug, Snafu, error_trace::ErrorTrace)]
pub enum HttpError {
    #[snafu(display("transport error"))]
    #[snafu(visibility(pub(crate)))]
    Transport {
        source: reqwest::Error,
        #[snafu(implicit)]
        location: Location,
    },
    #[snafu(display(
        "deadline exceeded after {elapsed:?} (budget {configured:?}); {attempts} attempt{}; last status {last_status}",
        if *attempts == 1 { "" } else { "s" }
    ))]
    DeadlineExceeded {
        configured: Duration,
        elapsed: Duration,
        attempts: u32,
        last_status: LastStatus,
        #[snafu(implicit)]
        location: Location,
    },
    #[snafu(display(
        "deadline exceeded after {elapsed:?} (budget {configured:?}); {attempts} attempt{}; last status transport error",
        if *attempts == 1 { "" } else { "s" }
    ))]
    TransportDeadlineExceeded {
        configured: Duration,
        elapsed: Duration,
        attempts: u32,
        source: reqwest::Error,
        #[snafu(implicit)]
        location: Location,
    },
    #[snafu(display(
        "deadline exceeded after {elapsed:?} (budget {configured:?}); {attempts} attempt{}; last status transport error",
        if *attempts == 1 { "" } else { "s" }
    ))]
    BodyReadDeadlineExceeded {
        configured: Duration,
        elapsed: Duration,
        attempts: u32,
        source: Box<HttpError>,
        #[snafu(implicit)]
        location: Location,
    },
    #[snafu(display("max attempts ({attempts}) reached; last status {last_status}"))]
    MaxAttempts {
        attempts: u32,
        last_status: StatusCode,
        #[snafu(implicit)]
        location: Location,
    },
    #[snafu(display("retry-after {retry_after:?} exceeds remaining budget {remaining:?}"))]
    RetryAfterExceeded {
        retry_after: Duration,
        remaining: Duration,
        last_status: LastStatus,
        #[snafu(implicit)]
        location: Location,
    },
    #[snafu(display("response body of {size} bytes exceeds max {max_size} bytes"))]
    ResponseTooLarge {
        size: u64,
        max_size: usize,
        #[snafu(implicit)]
        location: Location,
    },
    #[snafu(display("no response body data within {timeout:?}"))]
    #[snafu(visibility(pub(crate)))]
    BodyReadTimeout {
        timeout: Duration,
        #[snafu(implicit)]
        location: Location,
    },
    #[snafu(display("no response within {timeout:?} after {attempts} attempts"))]
    ResponseTimeout {
        timeout: Duration,
        attempts: u32,
        #[snafu(implicit)]
        location: Location,
    },
}

impl HttpError {
    fn with_transport_source(self, source: Option<Self>) -> Self {
        match (self, source) {
            (
                Self::DeadlineExceeded {
                    configured,
                    elapsed,
                    attempts,
                    last_status: LastStatus::Transport,
                    location,
                },
                Some(Self::Transport { source, .. }),
            ) => Self::TransportDeadlineExceeded {
                configured,
                elapsed,
                attempts,
                source,
                location,
            },
            (
                Self::DeadlineExceeded {
                    configured,
                    elapsed,
                    attempts,
                    last_status: LastStatus::Transport,
                    location,
                },
                Some(source @ Self::BodyReadTimeout { .. }),
            ) => Self::BodyReadDeadlineExceeded {
                configured,
                elapsed,
                attempts,
                source: Box::new(source),
                location,
            },
            (error, _) => error,
        }
    }
}

/// State passed to `build_request` on each attempt inside [`execute_with_retry`].
///
/// Callers that need to append retry metadata (e.g. `retryCount`, `retryReason`)
/// to the outgoing request can read these fields. Callers that don't need retry
/// context simply ignore the parameter.
///
/// Constructed internally by the retry loop with `attempt` starting at 0 and
/// incremented to 1 before the first use, so closures always observe 1-based
/// values.
#[derive(Debug, Clone, Copy, Default)]
pub struct RetryState {
    /// Attempt number as seen by `build_request`: 1 on the first try, 2 on the
    /// first retry, etc. Initialized to 0 and pre-incremented by the retry loop
    /// before each call.
    attempt: u32,
    /// HTTP status code that caused the previous attempt to be retried.
    /// `LastStatus::None` on the first attempt. `LastStatus::Transport` for
    /// transport errors where no HTTP response was received.
    last_status: LastStatus,
}

impl RetryState {
    pub fn new_for_retry_after_error(attempt: u32, last_status_code: u16) -> Self {
        Self {
            attempt,
            last_status: LastStatus::Code(last_status_code),
        }
    }

    pub fn new_for_retry_after_transport_error(attempt: u32) -> Self {
        Self {
            attempt,
            last_status: LastStatus::Transport,
        }
    }

    pub fn get_last_status(&self) -> LastStatus {
        self.last_status
    }

    pub fn get_attempt(&self) -> u32 {
        self.attempt
    }

    fn deadline_exceeded(&self, configured: Duration, start: Instant) -> HttpError {
        DeadlineExceededSnafu {
            configured,
            elapsed: start.elapsed(),
            attempts: self.attempt,
            last_status: self.last_status,
        }
        .build()
    }
}

#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub enum LastStatus {
    #[default]
    None,
    Transport,
    Code(u16),
}

impl std::fmt::Display for LastStatus {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::None => f.write_str("none"),
            Self::Transport => f.write_str("transport error"),
            Self::Code(code) => write!(f, "{code}"),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RetryDelay {
    WithinBudget(Duration),
    FinalAttempt(Duration),
}

impl RetryDelay {
    fn duration(self) -> Duration {
        match self {
            Self::WithinBudget(delay) | Self::FinalAttempt(delay) => delay,
        }
    }
}

#[derive(Clone, Copy)]
enum RetryExhaustion {
    ReturnError,
    PreserveResponse,
}

// Allow a small timer wakeup delay at a retry-start deadline.
const RETRY_START_GRACE: Duration = Duration::from_millis(5);

struct RetryBudget {
    start: Instant,
    duration: Option<Duration>,
    deadline_policy: RetryDeadlinePolicy,
    operation_deadline_wins: bool,
    operation_deadline: Option<Instant>,
}

impl RetryBudget {
    fn new(policy: &RetryPolicy) -> Self {
        let start = Instant::now();
        let operation_remaining = policy
            .operation_deadline
            .map(|deadline| deadline.saturating_duration_since(start));
        let operation_deadline_wins = match (operation_remaining, policy.max_elapsed) {
            (Some(operation), Some(window)) => operation <= window,
            (Some(_), None) => true,
            (None, _) => false,
        };
        Self {
            start,
            duration: if operation_deadline_wins {
                operation_remaining
            } else {
                policy.max_elapsed
            },
            deadline_policy: if operation_deadline_wins {
                RetryDeadlinePolicy::CompleteWithinBudget
            } else {
                policy.deadline_policy
            },
            operation_deadline_wins,
            operation_deadline: policy.operation_deadline,
        }
    }

    fn remaining(&self) -> Option<Duration> {
        self.duration
            .map(|duration| duration.saturating_sub(self.start.elapsed()))
    }

    fn is_exhausted(&self) -> bool {
        self.remaining()
            .is_some_and(|remaining| remaining.is_zero())
    }

    fn exceeded(&self, state: &RetryState) -> HttpError {
        state.deadline_exceeded(self.duration.unwrap_or_default(), self.start)
    }

    fn attempt_limits(
        &self,
        per_request: Option<Duration>,
        scheduled_retry: Option<RetryDelay>,
        state: &RetryState,
    ) -> Result<(Option<Duration>, bool), HttpError> {
        let now = Instant::now();
        if self
            .operation_deadline
            .is_some_and(|deadline| now >= deadline)
        {
            return Err(self.exceeded(state));
        }
        let elapsed = now.duration_since(self.start);
        let window_retry = self.deadline_policy == RetryDeadlinePolicy::StartAttemptsWithinWindow
            && scheduled_retry.is_some();
        let final_attempt =
            if let Some(duration) = self.duration.filter(|&duration| elapsed >= duration) {
                if !window_retry || elapsed - duration > RETRY_START_GRACE {
                    return Err(self.exceeded(state));
                }
                true
            } else {
                window_retry && matches!(scheduled_retry, Some(RetryDelay::FinalAttempt(_)))
            };
        let timeout = match self.deadline_policy {
            RetryDeadlinePolicy::StartAttemptsWithinWindow => per_request,
            RetryDeadlinePolicy::CompleteWithinBudget => calculate_request_timeout(
                per_request,
                self.duration.map(|duration| duration - elapsed),
            ),
        };
        Ok((timeout, final_attempt))
    }
}

/// Calculate effective timeout for a request attempt.
///
/// When `max_elapsed` is set, returns `min(per_request_timeout, remaining_budget)`.
/// When `max_elapsed` is `None`, returns `per_request_timeout` directly (or `None`
/// meaning no per-attempt timeout — the outer operation timeout is the only guard).
fn calculate_request_timeout(
    per_request_timeout: Option<Duration>,
    remaining: Option<Duration>,
) -> Option<Duration> {
    match (per_request_timeout, remaining) {
        (Some(configured), Some(rem)) => Some(configured.min(rem)),
        (Some(configured), None) => Some(configured),
        (None, Some(rem)) => Some(rem),
        (None, None) => None,
    }
}

/// Shared GS / control-plane retry loop (query, login, logout, REST).
///
/// Intentionally **not** admitted by the transfer [`crate::governor::Governor`].
/// Gating this seam would cap Snowflake HTTP as well as cloud transfer.
/// Transfer reqwest retries use `file_manager::cloud_http::upload_with_retry`
/// instead. See `docs/design/transfer-governor.md`.
pub fn execute_with_retry<T, B, F, H>(
    build_request: B,
    http_ctx: &HttpContext,
    policy: &RetryPolicy,
    on_response: H,
) -> impl Future<Output = Result<T, HttpError>>
where
    B: Fn() -> reqwest::RequestBuilder,
    F: Future<Output = Result<T, HttpError>>,
    H: Fn(Response) -> F,
{
    execute_with_retry_state(
        move |_: &RetryState| build_request(),
        http_ctx,
        policy,
        on_response,
    )
}

pub async fn execute_with_retry_state<T, B, F, H>(
    build_request: B,
    http_ctx: &HttpContext,
    policy: &RetryPolicy,
    on_response: H,
) -> Result<T, HttpError>
where
    B: Fn(&RetryState) -> reqwest::RequestBuilder,
    F: Future<Output = Result<T, HttpError>>,
    H: Fn(Response) -> F,
{
    try_execute_with_retry_state(
        |state: &RetryState| Ok::<_, HttpError>(build_request(state)),
        http_ctx,
        policy,
        on_response,
    )
    .await
}

pub async fn try_execute_with_retry_state<T, E, B, F, H>(
    build_request: B,
    http_ctx: &HttpContext,
    policy: &RetryPolicy,
    on_response: H,
) -> Result<T, E>
where
    B: Fn(&RetryState) -> Result<reqwest::RequestBuilder, E>,
    E: From<HttpError>,
    F: Future<Output = Result<T, HttpError>>,
    H: Fn(Response) -> F,
{
    let mut sleep_ms: f64 = policy.backoff.base.as_millis() as f64;
    let mut retry_state = RetryState::default();
    let budget = RetryBudget::new(policy);
    let mut next_delay = None;
    let mut last_transport_error = None;

    let backoff = &policy.backoff;
    let log_path = strip_query(&http_ctx.path);
    let rules = http_ctx.retry_rules;
    let exhaustion = if rules.return_exhausted_response {
        RetryExhaustion::PreserveResponse
    } else {
        RetryExhaustion::ReturnError
    };
    let may_retry = allow_retry(http_ctx, &policy.http);

    loop {
        let scheduled_retry: Option<RetryDelay> = next_delay.take();
        if let Some(delay) = scheduled_retry {
            tokio::time::sleep(delay.duration()).await;
        }

        let attempt = RetryState {
            attempt: retry_state.attempt.saturating_add(1),
            ..retry_state
        };
        let request = build_request(&attempt);
        let (timeout, final_attempt) = budget
            .attempt_limits(policy.per_request_timeout, scheduled_retry, &retry_state)
            .map_err(|error| error.with_transport_source(last_transport_error.take()))?;
        let mut req_builder = request?;
        retry_state = attempt;
        let attempt_limit_reached =
            policy.limit_attempts && retry_state.attempt >= policy.max_attempts;
        if let Some(t) = timeout {
            tracing::debug!(
                attempt = retry_state.attempt,
                timeout_secs = t.as_secs(),
                remaining_secs = budget.remaining().map(|r| r.as_secs()),
                "Applying per-request timeout"
            );
            req_builder = req_builder.timeout(t);
        }

        tracing::debug!(
            method = %http_ctx.method,
            path = %log_path,
            attempt = retry_state.attempt,
            "outbound HTTP call"
        );

        let result = match http_ctx.response_timeout {
            Some(response_timeout) => {
                match tokio::time::timeout(
                    response_timeout,
                    send_attempt(req_builder, http_ctx.dpop.as_ref()),
                )
                .await
                {
                    Ok(result) => result,
                    Err(_) => {
                        last_transport_error = None;
                        retry_state.last_status = LastStatus::Transport;
                        if final_attempt || budget.is_exhausted() {
                            return Err(budget.exceeded(&retry_state).into());
                        }
                        if !allow_retry(http_ctx, &policy.http) || attempt_limit_reached {
                            return Err(ResponseTimeoutSnafu {
                                timeout: response_timeout,
                                attempts: retry_state.attempt,
                            }
                            .build()
                            .into());
                        }
                        tracing::debug!(
                            method = %http_ctx.method,
                            path = %log_path,
                            attempt = retry_state.attempt,
                            timeout_secs = response_timeout.as_secs(),
                            "No response before the response timeout, retrying"
                        );
                        let delay =
                            transport_retry_delay(&mut sleep_ms, policy, &budget, &retry_state)?;
                        next_delay = Some(delay);
                        continue;
                    }
                }
            }
            None => send_attempt(req_builder, http_ctx.dpop.as_ref()).await,
        };

        match result {
            Ok(resp) => {
                last_transport_error = None;
                let status = resp.status();
                tracing::debug!(
                    status = status.as_u16(),
                    attempt = retry_state.attempt,
                    "HTTP response"
                );
                if status.is_success()
                    || !(may_retry
                        && rules.retries_status(status, &policy.extra_retryable_statuses))
                {
                    match on_response(resp).await {
                        Ok(value) => return Ok(value),
                        Err(error) if may_retry && rules.retries_body_error(&error) => {
                            if attempt_limit_reached {
                                return Err(error.into());
                            }
                            retry_state.last_status = LastStatus::Transport;
                            let delay = if final_attempt || budget.is_exhausted() {
                                Err(budget.exceeded(&retry_state))
                            } else {
                                transport_retry_delay(&mut sleep_ms, policy, &budget, &retry_state)
                            };
                            if budget.operation_deadline_wins
                                && matches!(delay, Err(HttpError::DeadlineExceeded { .. }))
                            {
                                return Err(error.into());
                            }
                            let delay = match delay {
                                Ok(delay) => delay,
                                Err(deadline) => {
                                    return Err(deadline.with_transport_source(Some(error)).into());
                                }
                            };
                            let cause = match &error {
                                HttpError::Transport { source, .. } => transport_kind(source),
                                _ => "response body inactivity timeout",
                            };
                            log_retry(http_ctx, retry_state.attempt, cause, delay.duration());
                            last_transport_error = Some(error);
                            next_delay = Some(delay);
                            continue;
                        }
                        Err(err) => return Err(err.into()),
                    }
                }

                retry_state.last_status = LastStatus::Code(status.as_u16());
                if final_attempt || budget.is_exhausted() {
                    if rules.return_exhausted_response {
                        return on_response(resp).await.map_err(E::from);
                    }
                    return Err(budget.exceeded(&retry_state).into());
                }
                if attempt_limit_reached {
                    if rules.return_exhausted_response {
                        return on_response(resp).await.map_err(E::from);
                    }
                    return Err(MaxAttemptsSnafu {
                        attempts: retry_state.attempt,
                        last_status: status,
                    }
                    .build()
                    .into());
                }

                let retry_after = parse_retry_after(&resp);
                let delay = next_retry_delay(&mut sleep_ms, backoff, retry_after);
                let delay = match retry_delay_within_budget(
                    delay,
                    retry_after,
                    &budget,
                    &retry_state,
                    exhaustion,
                ) {
                    Ok(delay) => delay,
                    Err(err) => {
                        if rules.return_exhausted_response {
                            return on_response(resp).await.map_err(E::from);
                        }
                        return Err(err.into());
                    }
                };
                drop(resp);
                log_retry(
                    http_ctx,
                    retry_state.attempt,
                    status.as_u16(),
                    delay.duration(),
                );
                next_delay = Some(delay);
                continue;
            }
            Err(err) => {
                if !(may_retry && rules.retries_send_error(&err)) {
                    return Err(TransportSnafu.into_error(err).into());
                }
                retry_state.last_status = LastStatus::Transport;
                if attempt_limit_reached {
                    return Err(TransportSnafu.into_error(err).into());
                }
                if final_attempt || budget.is_exhausted() {
                    if budget.operation_deadline_wins {
                        return Err(TransportSnafu.into_error(err).into());
                    }
                    return Err(budget
                        .exceeded(&retry_state)
                        .with_transport_source(Some(TransportSnafu.into_error(err)))
                        .into());
                }
                let delay =
                    match transport_retry_delay(&mut sleep_ms, policy, &budget, &retry_state) {
                        Err(HttpError::DeadlineExceeded { .. })
                            if budget.operation_deadline_wins =>
                        {
                            return Err(TransportSnafu.into_error(err).into());
                        }
                        Err(error) => {
                            return Err(error
                                .with_transport_source(Some(TransportSnafu.into_error(err)))
                                .into());
                        }
                        Ok(delay) => delay,
                    };
                log_retry(
                    http_ctx,
                    retry_state.attempt,
                    transport_kind(&err),
                    delay.duration(),
                );
                last_transport_error = Some(TransportSnafu.into_error(err));
                next_delay = Some(delay);
                continue;
            }
        }
    }
}

fn strip_query(path: &str) -> &str {
    path.split(['?', '#']).next().unwrap_or("")
}

fn transport_kind(err: &reqwest::Error) -> &'static str {
    if err.is_timeout() {
        "timeout"
    } else if err.is_connect() {
        "connect"
    } else if err.is_body() {
        "body"
    } else if err.is_decode() {
        "decode"
    } else if err.is_request() {
        "request"
    } else {
        "other"
    }
}

fn log_retry(http_ctx: &HttpContext, attempt: u32, cause: impl std::fmt::Display, delay: Duration) {
    tracing::debug!(
        method = %http_ctx.method,
        path = %strip_query(&http_ctx.path),
        attempt,
        cause = %cause,
        delay_ms = delay.as_millis() as u64,
        "Retrying HTTP request"
    );
}

pub(crate) fn body_error_to_http(err: CappedBodyError) -> HttpError {
    match err {
        CappedBodyError::TooLarge { size, max_size } => {
            ResponseTooLargeSnafu { size, max_size }.build()
        }
        CappedBodyError::Transport(source) => TransportSnafu.into_error(source),
    }
}

fn next_retry_delay(
    sleep_ms: &mut f64,
    backoff: &BackoffConfig,
    retry_after: Option<Duration>,
) -> Duration {
    let delay_ms = next_delay_ms(sleep_ms, backoff);
    let delay = Duration::from_millis(delay_ms as u64);
    retry_after.map_or(delay, |advised| advised.max(delay))
}

fn retry_delay_within_budget(
    delay: Duration,
    required_delay: Option<Duration>,
    budget: &RetryBudget,
    retry_state: &RetryState,
    exhaustion: RetryExhaustion,
) -> Result<RetryDelay, HttpError> {
    let Some(remaining) = budget.remaining() else {
        return Ok(RetryDelay::WithinBudget(delay));
    };
    if remaining.is_zero() {
        return Err(budget.exceeded(retry_state));
    }
    if let Some(required) = required_delay
        && required >= remaining
    {
        return RetryAfterExceededSnafu {
            retry_after: required,
            remaining,
            last_status: retry_state.last_status,
        }
        .fail();
    }
    if delay >= remaining {
        return match (budget.deadline_policy, exhaustion) {
            (RetryDeadlinePolicy::StartAttemptsWithinWindow, RetryExhaustion::ReturnError) => {
                let earliest = (remaining / 2).max(required_delay.unwrap_or_default());
                Ok(RetryDelay::FinalAttempt(
                    rng().random_range(earliest..=remaining),
                ))
            }
            (RetryDeadlinePolicy::CompleteWithinBudget, _)
            | (_, RetryExhaustion::PreserveResponse) => Err(budget.exceeded(retry_state)),
        };
    }
    Ok(RetryDelay::WithinBudget(delay))
}

fn transport_retry_delay(
    sleep_ms: &mut f64,
    policy: &RetryPolicy,
    budget: &RetryBudget,
    retry_state: &RetryState,
) -> Result<RetryDelay, HttpError> {
    let delay = next_retry_delay(sleep_ms, &policy.backoff, None);
    retry_delay_within_budget(
        delay,
        None,
        budget,
        retry_state,
        RetryExhaustion::ReturnError,
    )
}

fn should_retry_status(status: StatusCode, extra: &BTreeSet<u16>) -> bool {
    extra.contains(&status.as_u16())
        || status == StatusCode::REQUEST_TIMEOUT
        || status == StatusCode::TOO_MANY_REQUESTS
        || status == StatusCode::TEMPORARY_REDIRECT
        || status == StatusCode::PERMANENT_REDIRECT
        || status.is_server_error()
}

fn allow_retry(http_ctx: &HttpContext, http: &HttpPolicy) -> bool {
    match http_ctx.method {
        Method::GET | Method::HEAD | Method::OPTIONS => http.retry_safe_reads,
        Method::PUT | Method::DELETE => http.retry_idempotent_writes || http_ctx.idempotent,
        Method::POST | Method::PATCH => http.retry_post_patch || http_ctx.allow_post_retry,
        _ => false,
    }
}

pub(crate) fn next_delay_ms(state_ms: &mut f64, backoff: &BackoffConfig) -> f64 {
    let prev_ms = *state_ms;
    let (next_state, delay) = match backoff.jitter {
        Jitter::Symmetric => {
            let nominal = prev_ms.min(backoff.cap.as_millis() as f64);
            let next = (nominal * backoff.factor).min(backoff.cap.as_millis() as f64);
            let delay =
                (nominal * rng().random_range(0.5..=1.5)).min(backoff.cap.as_millis() as f64);
            (next, delay)
        }
        Jitter::None => {
            let delay = ((prev_ms.max(backoff.base.as_millis() as f64)) * backoff.factor)
                .min(backoff.cap.as_millis() as f64);
            (delay, delay)
        }
        Jitter::Full => {
            let max = ((prev_ms.max(backoff.base.as_millis() as f64)) * backoff.factor)
                .min(backoff.cap.as_millis() as f64);
            let mut rng = rng();
            let delay = rng.random_range(0.0..=max);
            (delay, delay)
        }
        Jitter::Decorrelated => {
            // decorrelated jitter: new = rand(base, prev*3) capped
            let cap = backoff.cap.as_millis() as f64;
            let lower = (backoff.base.as_millis() as f64).min(cap);
            let upper = (prev_ms.max(lower) * 3.0).min(cap);
            let delay = rng().random_range(lower..=upper);
            (delay, delay)
        }
    };
    *state_ms = next_state;
    delay
}

fn parse_retry_after(resp: &Response) -> Option<Duration> {
    let h = resp.headers().get(reqwest::header::RETRY_AFTER)?;
    let s = h.to_str().ok()?;
    let secs = s.parse::<u64>().ok()?;
    Some(Duration::from_secs(secs))
}

fn has_tls_error(e: &(dyn std::error::Error + 'static)) -> bool {
    let mut source: Option<&(dyn std::error::Error + 'static)> = Some(e);
    while let Some(cause) = source {
        if cause.downcast_ref::<rustls::Error>().is_some() {
            return true;
        }
        if let Some(io_err) = cause.downcast_ref::<std::io::Error>()
            && let Some(inner) = io_err.get_ref()
        {
            source = Some(inner);
            continue;
        }
        source = cause.source();
    }
    false
}

fn is_retryable_transport(e: &reqwest::Error) -> bool {
    !has_tls_error(e)
        && (e.is_timeout() || e.is_connect() || e.is_request() || e.is_body() || e.is_decode())
}

/// Convenience helper: execute with retries and return the response body as bytes.
/// Status is validated; non-2xx statuses surface as `HttpError::Transport`.
pub async fn execute_bytes_with_retry<B>(
    build: B,
    http_ctx: &HttpContext,
    policy: &RetryPolicy,
) -> Result<Vec<u8>, HttpError>
where
    B: Fn() -> reqwest::RequestBuilder,
{
    let resp = execute_with_retry(build, http_ctx, policy, |r| async move { Ok(r) }).await?;
    match resp.error_for_status() {
        Ok(ok) => {
            let bytes = ok.bytes().await.context(TransportSnafu)?;
            Ok(bytes.to_vec())
        }
        Err(e) => Err(TransportSnafu.into_error(e)),
    }
}

/// Error from [`read_body_capped`]. Deliberately narrow — either the payload
/// exceeded the cap or the transport failed mid-stream — so each call site can
/// map the two cases into its own error taxonomy without a catch-all arm.
#[derive(Debug)]
pub enum CappedBodyError {
    /// The advertised `Content-Length` or the running accumulated size exceeded
    /// `max_size`. `size` is the offending byte count observed so far.
    TooLarge { size: u64, max_size: usize },
    /// The underlying `reqwest` byte stream failed while reading the body.
    Transport(reqwest::Error),
}

/// Stream `resp`'s body into memory, aborting with [`CappedBodyError::TooLarge`]
/// as soon as the advertised `Content-Length` or the running accumulated size
/// exceeds `max_size`. Unlike a bare `content_length()` check this bounds memory
/// even when the response uses `Transfer-Encoding: chunked` or omits the header
/// entirely. This is the single-shot primitive for call sites that run their own
/// request execution; [`execute_bytes_with_retry_capped`] wraps it with the
/// retry path.
pub async fn read_body_capped(resp: Response, max_size: usize) -> Result<Vec<u8>, CappedBodyError> {
    use futures::StreamExt;
    if let Some(len) = resp.content_length()
        && len > max_size as u64
    {
        return Err(CappedBodyError::TooLarge {
            size: len,
            max_size,
        });
    }
    let mut stream = resp.bytes_stream();
    let mut buf: Vec<u8> = Vec::new();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(CappedBodyError::Transport)?;
        if buf.len() + chunk.len() > max_size {
            return Err(CappedBodyError::TooLarge {
                size: (buf.len() + chunk.len()) as u64,
                max_size,
            });
        }
        buf.extend_from_slice(&chunk);
    }
    Ok(buf)
}

/// Like [`execute_bytes_with_retry`] but streams the response body through
/// [`read_body_capped`] and aborts with [`HttpError::ResponseTooLarge`] the
/// moment the advertised `Content-Length` or the accumulated body size exceeds
/// `max_size`. The size rejection is a property of the payload (not a transient
/// failure), so it is surfaced without further retries. Transport/status
/// failures still flow through the normal retry path.
pub async fn execute_bytes_with_retry_capped<B>(
    build: B,
    http_ctx: &HttpContext,
    policy: &RetryPolicy,
    max_size: usize,
) -> Result<Vec<u8>, HttpError>
where
    B: Fn() -> reqwest::RequestBuilder,
{
    execute_with_retry(build, http_ctx, policy, |resp| async move {
        let resp = resp.error_for_status().context(TransportSnafu)?;
        read_body_capped(resp, max_size).await.map_err(|e| match e {
            CappedBodyError::TooLarge { size, max_size } => {
                ResponseTooLargeSnafu { size, max_size }.build()
            }
            CappedBodyError::Transport(source) => TransportSnafu.into_error(source),
        })
    })
    .await
}

#[cfg(test)]
mod retry_state_tests {
    use super::*;

    #[test]
    fn default_retry_state_is_pre_first_attempt() {
        let state = RetryState::default();
        assert_eq!(state.attempt, 0);
        assert!(matches!(state.last_status, LastStatus::None));
    }
}

#[cfg(test)]
mod timeout_tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    #[test]
    fn no_timeout_when_both_none() {
        assert_eq!(calculate_request_timeout(None, None), None);
    }

    #[test]
    fn falls_back_to_remaining_when_per_request_not_configured() {
        let result = calculate_request_timeout(None, Some(Duration::from_secs(10)));
        assert_eq!(result, Some(Duration::from_secs(10)));
    }

    #[test]
    fn uses_per_request_when_no_budget() {
        let result = calculate_request_timeout(Some(Duration::from_secs(5)), None);
        assert_eq!(result, Some(Duration::from_secs(5)));
    }

    #[test]
    fn uses_configured_when_more_time_available() {
        let result =
            calculate_request_timeout(Some(Duration::from_secs(5)), Some(Duration::from_secs(15)));
        assert_eq!(result, Some(Duration::from_secs(5)));
    }

    #[test]
    fn uses_remaining_when_less_than_configured() {
        let result =
            calculate_request_timeout(Some(Duration::from_secs(10)), Some(Duration::from_secs(3)));
        assert_eq!(result, Some(Duration::from_secs(3)));
    }

    #[tokio::test]
    async fn retry_sleep_uses_budget_remaining_after_the_attempt() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind loopback listener");
        let addr = listener.local_addr().expect("listener address");
        let requests = Arc::new(AtomicUsize::new(0));
        let server_requests = Arc::clone(&requests);
        tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                let attempt = server_requests.fetch_add(1, Ordering::SeqCst) + 1;
                tokio::spawn(async move {
                    let mut request = Vec::new();
                    let mut byte = [0u8; 1];
                    while socket.read_exact(&mut byte).await.is_ok() {
                        request.push(byte[0]);
                        if request.ends_with(b"\r\n\r\n") {
                            break;
                        }
                    }
                    if attempt == 1 {
                        tokio::time::sleep(Duration::from_millis(200)).await;
                        socket
                            .write_all(
                                b"HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\n\r\n",
                            )
                            .await
                            .expect("write retryable response");
                    } else {
                        socket
                            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n")
                            .await
                            .expect("write success response");
                    }
                });
            }
        });

        let client = reqwest::Client::new();
        let url = format!("http://{addr}/");
        let policy = RetryPolicy {
            max_attempts: 2,
            max_elapsed: Some(Duration::from_secs(1)),
            deadline_policy: RetryDeadlinePolicy::CompleteWithinBudget,
            operation_deadline: None,
            backoff: BackoffConfig {
                base: Duration::from_millis(900),
                factor: 1.0,
                cap: Duration::from_millis(900),
                jitter: Jitter::None,
            },
            ..RetryPolicy::default()
        };

        let started = std::time::Instant::now();
        let err = execute_with_retry(
            || client.get(&url),
            &HttpContext::new(Method::GET, &url),
            &policy,
            |response| async move { Ok(response) },
        )
        .await
        .expect_err("the post-attempt remaining budget cannot fit the retry delay");
        let elapsed = started.elapsed();

        assert!(
            matches!(
                err,
                HttpError::RetryAfterExceeded { .. } | HttpError::DeadlineExceeded { .. }
            ),
            "expected a deadline-related error, got {err:?}"
        );
        assert!(
            elapsed < Duration::from_millis(800),
            "the refused retry must not sleep the backoff (elapsed={elapsed:?})"
        );
        assert_eq!(
            requests.load(Ordering::SeqCst),
            1,
            "an attempt that consumes the retry budget must not be followed by another request"
        );
    }
}

#[cfg(test)]
mod jitter_tests {
    use super::*;
    use crate::config::{ParamStore, param_names, settings::Setting};

    #[test]
    fn decorrelated_jitter_keeps_the_legacy_default_base_with_a_small_cap() {
        let mut params = ParamStore::new();
        params.insert(param_names::RETRY_BACKOFF_CAP_MS, Setting::Int(750));
        params.insert(
            param_names::RETRY_BACKOFF_JITTER,
            Setting::String("decorrelated".to_string()),
        );
        let backoff = RetryPolicy::query(&params).backoff;
        assert_eq!(backoff.base, Duration::from_millis(250));
        let mut state_ms = backoff.base.as_millis() as f64;
        let delays: Vec<_> = (0..16)
            .map(|_| next_delay_ms(&mut state_ms, &backoff))
            .collect();
        assert!(delays.iter().all(|delay| (250.0..=750.0).contains(delay)));
        assert!(delays.iter().any(|delay| *delay != delays[0]));
    }

    #[test]
    fn decorrelated_jitter_uses_the_cap_when_the_explicit_base_reaches_it() {
        let mut params = ParamStore::new();
        params.insert(param_names::RETRY_BACKOFF_CAP_MS, Setting::Int(750));
        params.insert(
            param_names::RETRY_BACKOFF_JITTER,
            Setting::String("decorrelated".to_string()),
        );
        for base in [750, 1_000] {
            params.insert(param_names::RETRY_BACKOFF_BASE_MS, Setting::Int(base));
            let backoff = RetryPolicy::query(&params).backoff;
            let mut state_ms = backoff.base.as_millis() as f64;
            for _ in 0..3 {
                assert_eq!(next_delay_ms(&mut state_ms, &backoff), 750.0);
            }
        }
    }

    #[test]
    fn symmetric_jitter_uses_the_nominal_exponential_schedule() {
        let backoff = BackoffConfig {
            base: Duration::from_secs(1),
            factor: 2.0,
            cap: Duration::from_secs(16),
            jitter: Jitter::Symmetric,
        };
        let mut state_ms = 1000.0;
        for nominal_ms in [1000.0_f64, 2000.0, 4000.0, 8000.0, 16000.0, 16000.0] {
            let delay_ms = next_delay_ms(&mut state_ms, &backoff);
            assert!(
                (nominal_ms * 0.5..=(nominal_ms * 1.5).min(16000.0)).contains(&delay_ms),
                "delay {delay_ms} must be within 50% of {nominal_ms}, capped at 16000 ms"
            );
            assert_eq!(
                state_ms,
                (nominal_ms * 2.0).min(16000.0),
                "sampled jitter must not change exponential growth"
            );
        }
    }

    #[test]
    fn symmetric_jitter_honors_a_zero_cap() {
        let backoff = BackoffConfig {
            base: Duration::from_secs(1),
            factor: 2.0,
            cap: Duration::ZERO,
            jitter: Jitter::Symmetric,
        };
        assert_eq!(next_delay_ms(&mut 1000.0, &backoff), 0.0);
    }

    #[test]
    fn retry_after_can_extend_but_cannot_shorten_the_local_backoff() {
        let backoff = BackoffConfig {
            base: Duration::from_secs(1),
            factor: 2.0,
            cap: Duration::from_secs(60),
            jitter: Jitter::None,
        };
        assert_eq!(
            next_retry_delay(&mut 1000.0, &backoff, Some(Duration::ZERO)),
            Duration::from_secs(2)
        );
        assert_eq!(
            next_retry_delay(&mut 1000.0, &backoff, Some(Duration::from_secs(5))),
            Duration::from_secs(5)
        );
    }

    #[test]
    fn default_backoff_does_not_spend_its_attempt_limit_before_five_minutes() {
        let policy = RetryPolicy::default();
        let mut nominal = policy.backoff.base.as_secs_f64();
        let mut minimum_wait = 0.0;
        for _ in 1..policy.max_attempts {
            minimum_wait += nominal * 0.5;
            nominal = (nominal * policy.backoff.factor).min(policy.backoff.cap.as_secs_f64());
        }
        assert!(
            minimum_wait >= 300.0,
            "even the shortest permitted waits must leave room to use the whole retry budget: {minimum_wait}"
        );
    }

    /// Randomized jitter is sampled independently, so repeated calls with the
    /// same previous delay must not always agree.
    fn assert_jitter_varies_across_calls(jitter: Jitter) {
        let backoff = BackoffConfig {
            base: Duration::from_millis(100),
            factor: 2.0,
            cap: Duration::from_millis(10_000),
            jitter: jitter.clone(),
        };
        let delays: Vec<f64> = (0..20)
            .map(|_| next_delay_ms(&mut 1000.0, &backoff))
            .collect();
        assert!(
            delays.iter().any(|&d| d != delays[0]),
            "{jitter:?} should not return the same delay on every call, got {delays:?}"
        );
    }

    #[test]
    fn decorrelated_jitter_produces_different_delays_across_calls() {
        assert_jitter_varies_across_calls(Jitter::Decorrelated);
    }

    #[test]
    fn full_jitter_produces_different_delays_across_calls() {
        assert_jitter_varies_across_calls(Jitter::Full);
    }

    #[test]
    fn no_jitter_is_deterministic() {
        let backoff = BackoffConfig {
            base: Duration::from_millis(100),
            factor: 2.0,
            cap: Duration::from_millis(10_000),
            jitter: Jitter::None,
        };
        let delays: Vec<f64> = (0..5)
            .map(|_| next_delay_ms(&mut 1000.0, &backoff))
            .collect();
        assert!(
            delays.iter().all(|&d| d == delays[0]),
            "Jitter::None must be deterministic, got {delays:?}"
        );
        assert_eq!(delays[0], 2000.0);
    }
}

#[cfg(test)]
mod transport_classification_tests {
    use super::*;
    use crate::tls::test_helpers::tls_server::TlsTestServer;
    use crate::tls::test_helpers::x509::test_setup;
    use rustls::CertificateError;
    use std::io;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[derive(Debug)]
    struct Wrapper(io::Error);

    impl std::fmt::Display for Wrapper {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("wrapper")
        }
    }

    impl std::error::Error for Wrapper {
        fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
            Some(&self.0)
        }
    }

    fn revoked_io_error() -> io::Error {
        io::Error::other(rustls::Error::InvalidCertificate(CertificateError::Revoked))
    }

    fn reqwest_client(timeout: Duration) -> reqwest::Client {
        test_setup();
        reqwest::Client::builder().timeout(timeout).build().unwrap()
    }

    async fn closed_port_url() -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        drop(listener);
        format!("http://{addr}/")
    }

    async fn silent_server_url() -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let mut held = Vec::new();
            while let Ok((sock, _)) = listener.accept().await {
                held.push(sock);
            }
        });
        format!("http://{addr}/")
    }

    fn fast_policy(max_attempts: u32) -> RetryPolicy {
        RetryPolicy {
            max_attempts,
            backoff: BackoffConfig {
                base: Duration::from_millis(1),
                factor: 1.0,
                cap: Duration::from_millis(1),
                jitter: Jitter::None,
            },
            ..RetryPolicy::default()
        }
    }

    async fn get_counting_attempts(
        client: &reqwest::Client,
        url: &str,
        policy: &RetryPolicy,
    ) -> (Result<Response, HttpError>, usize) {
        let attempts = AtomicUsize::new(0);
        let result = execute_with_retry_state(
            |_: &RetryState| {
                attempts.fetch_add(1, Ordering::SeqCst);
                client.get(url)
            },
            &HttpContext::new(Method::GET, "/"),
            policy,
            |r| async move { Ok(r) },
        )
        .await;
        (result, attempts.load(Ordering::SeqCst))
    }

    #[test]
    fn should_detect_rustls_error_at_chain_root() {
        let err = rustls::Error::InvalidCertificate(CertificateError::Revoked);
        assert!(has_tls_error(&err));
    }

    #[test]
    fn should_detect_rustls_error_wrapped_in_io_error() {
        assert!(has_tls_error(&revoked_io_error()));
    }

    #[test]
    fn should_detect_rustls_error_behind_io_error_deeper_in_chain() {
        assert!(has_tls_error(&Wrapper(revoked_io_error())));
    }

    #[test]
    fn should_not_detect_tls_error_in_io_error_without_rustls_cause() {
        assert!(!has_tls_error(&io::Error::from(
            io::ErrorKind::ConnectionRefused
        )));
        assert!(!has_tls_error(&Wrapper(io::Error::other("reset"))));
    }

    #[tokio::test]
    async fn should_classify_connection_refused_as_retryable() {
        let err = reqwest_client(Duration::from_secs(5))
            .get(closed_port_url().await)
            .send()
            .await
            .expect_err("closed port must refuse the connection");
        assert!(err.is_connect(), "expected a connect error, got {err:?}");
        assert!(is_retryable_transport(&err));
    }

    #[tokio::test]
    async fn should_classify_timeout_as_retryable() {
        let err = reqwest_client(Duration::from_millis(100))
            .get(silent_server_url().await)
            .send()
            .await
            .expect_err("silent server must time out");
        assert!(err.is_timeout(), "expected a timeout, got {err:?}");
        assert!(is_retryable_transport(&err));
    }

    #[tokio::test]
    async fn should_classify_untrusted_certificate_as_not_retryable() {
        let server = TlsTestServer::spawn_self_signed().await;
        let err = reqwest_client(Duration::from_secs(5))
            .get(server.url("/"))
            .send()
            .await
            .expect_err("self-signed certificate must be rejected");
        assert!(err.is_connect(), "expected a connect error, got {err:?}");
        assert!(!is_retryable_transport(&err));
    }

    #[tokio::test]
    async fn should_retry_connection_refused_until_max_attempts() {
        let client = reqwest_client(Duration::from_secs(5));
        let url = closed_port_url().await;

        let (result, attempts) = get_counting_attempts(&client, &url, &fast_policy(3)).await;

        assert!(
            matches!(result, Err(HttpError::Transport { .. })),
            "expected a transport error, got {result:?}"
        );
        assert_eq!(attempts, 3);
    }

    #[tokio::test]
    async fn should_not_retry_when_tls_handshake_fails() {
        let client = reqwest_client(Duration::from_secs(5));
        let server = TlsTestServer::spawn_self_signed().await;

        let (result, attempts) =
            get_counting_attempts(&client, &server.url("/"), &fast_policy(3)).await;

        assert!(
            matches!(result, Err(HttpError::Transport { .. })),
            "expected a transport error, got {result:?}"
        );
        assert_eq!(attempts, 1);
        assert_eq!(server.handshakes(), 1);
    }
}

#[cfg(test)]
mod capped_body_tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    /// Serve one HTTP/1.1 response that carries `body_len` bytes using
    /// `Transfer-Encoding: chunked` and **no** `Content-Length`, then closes.
    /// With no advertised length this exercises the streaming accumulation path
    /// in [`read_body_capped`]. Returns the URL to GET.
    async fn serve_chunked_once(body_len: usize) -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind loopback");
        let addr = listener.local_addr().expect("local addr");
        tokio::spawn(async move {
            if let Ok((mut sock, _)) = listener.accept().await {
                let mut scratch = [0u8; 1024];
                let _ = sock.read(&mut scratch).await; // best-effort drain request
                let head =
                    "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n";
                let _ = sock.write_all(head.as_bytes()).await;
                // Single chunk of `body_len` bytes, then the terminating chunk.
                let _ = sock.write_all(format!("{body_len:x}\r\n").as_bytes()).await;
                let _ = sock.write_all(&vec![b'x'; body_len]).await;
                let _ = sock.write_all(b"\r\n0\r\n\r\n").await;
                let _ = sock.flush().await;
            }
        });
        format!("http://{addr}/")
    }

    /// A chunked response with no `Content-Length` that exceeds the cap is
    /// rejected once the accumulated size crosses `max_size` — the header-only
    /// check would have missed this entirely.
    #[tokio::test]
    async fn read_body_capped_rejects_chunked_body_without_content_length() {
        let url = serve_chunked_once(4096).await;
        let resp = reqwest::Client::new()
            .get(&url)
            .send()
            .await
            .expect("request should succeed");
        assert!(
            resp.content_length().is_none(),
            "chunked server must not advertise Content-Length"
        );
        let err = read_body_capped(resp, 512)
            .await
            .expect_err("oversized chunked body must be rejected");
        assert!(
            matches!(err, CappedBodyError::TooLarge { max_size, .. } if max_size == 512),
            "expected TooLarge {{ max_size: 512 }}, got {err:?}"
        );
    }

    /// A chunked response within the cap is returned verbatim, confirming the
    /// cap is an upper bound rather than a hard rejection of chunked framing.
    #[tokio::test]
    async fn read_body_capped_accepts_chunked_body_within_cap() {
        let url = serve_chunked_once(100).await;
        let resp = reqwest::Client::new()
            .get(&url)
            .send()
            .await
            .expect("request should succeed");
        let bytes = read_body_capped(resp, 4096)
            .await
            .expect("within-cap chunked body must be returned");
        assert_eq!(bytes.len(), 100);
    }
}

#[cfg(test)]
mod retry_rules_tests {
    use super::*;

    fn retried(statuses: RetryableStatuses) -> Vec<u16> {
        let rules = RetryRules {
            statuses,
            ..RetryRules::default()
        };
        [400u16, 307, 308, 408, 429, 500, 502, 503, 504]
            .into_iter()
            .filter(|code| {
                rules.retries_status(StatusCode::from_u16(*code).unwrap(), &BTreeSet::new())
            })
            .collect()
    }

    #[test]
    fn policy_statuses_keep_the_default_set() {
        assert_eq!(
            retried(RetryableStatuses::FromPolicy),
            vec![307, 308, 408, 429, 500, 502, 503, 504]
        );
    }

    #[test]
    fn timeout_throttled_or_server_error_statuses_exclude_redirects() {
        assert_eq!(
            retried(RetryableStatuses::TimeoutThrottledOrServerError),
            vec![408, 429, 500, 502, 503, 504]
        );
    }

    #[test]
    fn throttled_or_unavailable_statuses_are_429_and_503() {
        assert_eq!(
            retried(RetryableStatuses::ThrottledOrUnavailable),
            vec![429, 503]
        );
    }

    #[test]
    fn delay_that_reaches_the_end_of_the_budget_does_not_fit() {
        let policy = RetryPolicy {
            max_elapsed: Some(Duration::from_secs(10)),
            ..RetryPolicy::default()
        };
        let budget = RetryBudget::new(&policy);
        let state = RetryState::default();
        assert!(
            retry_delay_within_budget(
                Duration::from_secs(1),
                Some(Duration::from_secs(1)),
                &budget,
                &state,
                RetryExhaustion::ReturnError
            )
            .is_ok()
        );
        assert!(matches!(
            retry_delay_within_budget(
                Duration::from_secs(10),
                Some(Duration::from_secs(10)),
                &budget,
                &state,
                RetryExhaustion::ReturnError
            ),
            Err(HttpError::RetryAfterExceeded { .. })
        ));
        let unlimited = RetryBudget::new(&RetryPolicy {
            max_elapsed: None,
            ..policy
        });
        assert!(
            retry_delay_within_budget(
                Duration::from_secs(10),
                Some(Duration::from_secs(10)),
                &unlimited,
                &state,
                RetryExhaustion::ReturnError
            )
            .is_ok()
        );
    }

    #[tokio::test(start_paused = true)]
    async fn final_retry_is_jittered_without_ignoring_retry_after() {
        let budget = RetryBudget::new(&RetryPolicy {
            max_elapsed: Some(Duration::from_secs(10)),
            deadline_policy: RetryDeadlinePolicy::StartAttemptsWithinWindow,
            ..RetryPolicy::default()
        });
        let state = RetryState::default();
        for required_delay in [None, Some(Duration::from_secs(8))] {
            let delays: Vec<_> = (0..16)
                .map(|_| {
                    let delay = retry_delay_within_budget(
                        Duration::from_secs(12),
                        required_delay,
                        &budget,
                        &state,
                        RetryExhaustion::ReturnError,
                    )
                    .unwrap();
                    assert!(matches!(delay, RetryDelay::FinalAttempt(_)));
                    delay.duration()
                })
                .collect();
            let earliest = required_delay.unwrap_or(Duration::from_secs(5));
            assert!(
                delays
                    .iter()
                    .all(|delay| (earliest..=Duration::from_secs(10)).contains(delay))
            );
            assert!(delays.iter().any(|delay| *delay != delays[0]));
        }
    }

    #[tokio::test(start_paused = true)]
    async fn retry_waking_at_the_deadline_is_final_only_under_a_start_window() {
        let policy = RetryPolicy {
            max_elapsed: Some(Duration::from_secs(10)),
            deadline_policy: RetryDeadlinePolicy::StartAttemptsWithinWindow,
            ..RetryPolicy::default()
        };
        let window = RetryBudget::new(&policy);
        let hard_budget = RetryBudget::new(&RetryPolicy {
            deadline_policy: RetryDeadlinePolicy::CompleteWithinBudget,
            ..policy
        });
        let state = RetryState::default();
        let retry = Some(RetryDelay::WithinBudget(Duration::from_millis(9_999)));
        let per_request = Some(Duration::from_secs(300));
        assert_eq!(
            window.attempt_limits(per_request, retry, &state).unwrap(),
            (per_request, false)
        );

        tokio::time::advance(Duration::from_secs(10) + RETRY_START_GRACE / 2).await;

        assert_eq!(
            window.attempt_limits(per_request, retry, &state).unwrap(),
            (per_request, true)
        );
        assert!(
            hard_budget
                .attempt_limits(per_request, retry, &state)
                .is_err()
        );
        assert!(window.attempt_limits(per_request, None, &state).is_err());

        tokio::time::advance(RETRY_START_GRACE).await;
        for scheduled in [
            retry,
            Some(RetryDelay::FinalAttempt(Duration::from_secs(9))),
        ] {
            assert!(
                window
                    .attempt_limits(per_request, scheduled, &state)
                    .is_err()
            );
        }
    }

    #[test]
    fn spent_budget_is_a_deadline_error_even_for_a_zero_delay() {
        for deadline_policy in [
            RetryDeadlinePolicy::CompleteWithinBudget,
            RetryDeadlinePolicy::StartAttemptsWithinWindow,
        ] {
            let budget = RetryBudget {
                start: Instant::now() - Duration::from_secs(5),
                duration: Some(Duration::from_secs(5)),
                deadline_policy,
                operation_deadline_wins: false,
                operation_deadline: None,
            };
            assert!(matches!(
                retry_delay_within_budget(
                    Duration::ZERO,
                    None,
                    &budget,
                    &RetryState::default(),
                    RetryExhaustion::ReturnError
                ),
                Err(HttpError::DeadlineExceeded { .. })
            ));
        }
    }
}
