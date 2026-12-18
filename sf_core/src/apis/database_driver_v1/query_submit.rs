use futures::FutureExt as _;
use futures::future::BoxFuture;
use snafu::{OptionExt, ResultExt};
use std::future::Future;
use std::sync::{Arc, atomic::Ordering};
use std::time::Duration;

use crate::rest::snowflake::async_exec::{
    INLINE_SHORT_POLL_DELAYS, next_poll_delay_ms, poll_detached_once,
};
use tokio::sync::{Mutex, OwnedMutexGuard};
use tokio::time::Instant;

use super::connection::{CloseState, Connection, FinalSessionNames};
use super::error::*;
use super::session_refresh::{with_session_refresh, with_valid_session};
use crate::apis::operation_ctx::{OperationCtx, run_opt};
use crate::config::rest_parameters::QueryParameters;
use crate::config::retry::{CleanupWait, RetryPolicy};
use crate::rest::snowflake::query_response::Response;
use crate::rest::snowflake::{
    AbortOutcome, DetachableQueryOutcome, DetachedContext, QueryExecutionMode, QueryInput,
    QueryOptions, RestError, snowflake_cancel_query, snowflake_query_with_client,
    snowflake_query_with_client_detachable,
};
use crate::utils::sync::MutexRecoverExt;
use crate::xp_backend::XpHost;

const STATEMENT_TIMEOUT_GRACE: Duration = Duration::from_secs(60);

/// Connection fields a query submission reads under one lock.
pub(super) struct QueryTransport {
    pub(super) query_parameters: QueryParameters,
    pub(super) http_client: reqwest::Client,
    pub(super) retry_policy: RetryPolicy,
    pub(super) xp_backend: Option<Arc<dyn XpHost>>,
    /// Bound on the abort POST itself, from `abort_request_timeout`; `None`
    /// leaves it unbounded. Distinct from `cleanup_wait`, which bounds how long
    /// a cancelled or timed-out caller blocks.
    pub(super) abort_request_timeout: Option<Duration>,
    pub(super) cleanup_wait: CleanupWait,
}

pub(super) enum SubmitDeadline {
    Statement {
        query_timeout: Option<Duration>,
        statement_timeout: Option<Duration>,
        /// A cancel can end the operation while the statement still polls.
        cancellable: bool,
    },
    Request(Option<Duration>),
}

/// A client-side bound on one server-side request: its submission, every
/// result poll, and every session refresh in between. A metadata `SHOW`
/// bounds only its submission (see
/// [`AbortReport::run_request_with_submit_deadline`]).
#[derive(Clone, Copy, Debug)]
pub(super) struct ClientDeadline {
    pub(super) budget: Duration,
    /// The statement timeout `budget` was derived from, if it was.
    pub(super) statement_timeout: Option<Duration>,
}

impl ClientDeadline {
    pub(super) fn request(budget: Duration) -> Self {
        Self {
            budget,
            statement_timeout: None,
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct TimedOut {
    deadline: ClientDeadline,
    request_id: uuid::Uuid,
}

impl TimedOut {
    fn error(self, abort: CancellationAbortResult) -> ApiError {
        QueryTimeoutSnafu {
            budget: self.deadline.budget,
            statement_timeout: self.deadline.statement_timeout,
            request_id: self.request_id,
            abort,
        }
        .build()
    }
}

/// Every abort one operation started for its server-side requests.
///
/// [`run_reporting_abort`] creates the report and lends it to the
/// operation's body. Each request runs through [`Self::run_request`], which
/// starts the request's abort when its client deadline fires or when it is
/// dropped unanswered. A request that returns, `Ok` or `Err`, is answered and
/// never aborted: after an error such as exhausted retries or a failed poll,
/// the server may still run the query, which stays recoverable by its
/// `requestId`. Only a request that hits its client deadline, or is dropped
/// while it runs locally, is aborted, including a sibling dropped because
/// another request failed. The operation's result then goes through
/// [`Self::settle`], which waits for the aborts it reports; the timeout of a
/// request whose error the operation handles itself is waited for by
/// [`Self::retire_timeout`] instead. A request is aborted at most once, and
/// each started abort is read by one of those two at most once.
/// `std::sync::Mutex` because no lock is held across an `.await`.
pub(super) struct AbortReport(std::sync::Mutex<Aborts>);

#[derive(Default)]
struct Aborts {
    abandoned: Vec<PendingAbort>,
    timed_out: Vec<(TimedOut, PendingAbort)>,
    session: Option<OwnedMutexGuard<()>>,
}

impl Drop for Aborts {
    /// Keeps the held session, past the operation's return, until every
    /// abort not yet read has answered or reached its cutoff. Never panics:
    /// outside a Tokio runtime the session is released at once, and a
    /// runtime that shuts down drops the wait, releasing the session.
    fn drop(&mut self) {
        let Some(session) = self.session.take() else {
            return;
        };
        let pending: Vec<PendingAbort> = self
            .abandoned
            .drain(..)
            .chain(self.timed_out.drain(..).map(|(_, abort)| abort))
            .filter(|abort| abort.task.is_some())
            .collect();
        if pending.is_empty() {
            return;
        }
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            tracing::warn!("no runtime to hold the session on until its aborts settle");
            return;
        };
        runtime.spawn(async move {
            futures::future::join_all(
                pending
                    .into_iter()
                    .map(|mut abort| async move { abort.outcome().await }),
            )
            .await;
            drop(session);
        });
    }
}

/// A started abort and the instant until which the caller waits for it.
/// `None` waits without a bound.
struct PendingAbort {
    task: AbortTask,
    cutoff: Option<Instant>,
}

impl PendingAbort {
    /// What the abort achieved by its cutoff. Dropped before it ends, the
    /// abort stays pending and can be read again.
    async fn outcome(&mut self) -> CancellationAbortResult {
        abort_outcome_by(self.cutoff, &mut self.task).await
    }
}

/// A timeout taken out of its report while its abort is awaited. Dropped
/// before the wait ends, the timeout goes back where it was, so the
/// operation's settlement still reports it.
struct RetiringTimeout<'a> {
    report: &'a AbortReport,
    position: usize,
    timed_out: TimedOut,
    abort: Option<PendingAbort>,
}

impl RetiringTimeout<'_> {
    async fn settle(mut self) -> ApiError {
        let outcome = match self.abort.as_mut() {
            Some(abort) => abort.outcome().await,
            None => CancellationAbortResult::NotConfirmed,
        };
        self.abort = None;
        self.timed_out.error(outcome)
    }
}

impl Drop for RetiringTimeout<'_> {
    fn drop(&mut self) {
        if let Some(abort) = self.abort.take() {
            let mut aborts = self.report.0.lock_recover();
            let position = self.position.min(aborts.timed_out.len());
            aborts.timed_out.insert(position, (self.timed_out, abort));
        }
    }
}

impl AbortReport {
    /// Hold `session` until the operation is settled and every abort it
    /// started has answered or reached its cutoff, so the next operation on a
    /// serialized session cannot start beside a request this one may still be
    /// running. The operation's result does not wait for the aborts it does
    /// not report.
    pub(super) fn hold_session(&self, session: Option<OwnedMutexGuard<()>>) {
        self.0.lock_recover().session = session;
    }

    /// Run `request`, one server-side request identified by `abort`, within
    /// `deadline`.
    ///
    /// When the deadline fires, the request's abort starts and this returns
    /// `QueryTimeout` at once; [`Self::settle`] waits for that abort until the
    /// deadline plus `cleanup_wait`. When this future is dropped before
    /// `request` finishes, the abort starts at the drop, and a cancellation
    /// waits for it until the drop plus `cleanup_wait`.
    pub(super) async fn run_request<T, F>(
        &self,
        abort: RequestAbort,
        cleanup_wait: CleanupWait,
        deadline: Option<ClientDeadline>,
        request: F,
    ) -> Result<T, ApiError>
    where
        F: Future<Output = Result<T, ApiError>>,
    {
        let mut in_flight = self.in_flight(abort, cleanup_wait);
        let result = in_flight.within(deadline, request).await;
        in_flight.answered();
        result
    }

    /// Run one server-side request, identified by `abort`, whose `submit`
    /// runs within `deadline` and whose `complete` runs without a client
    /// deadline, on its own retry budgets.
    ///
    /// A deadline that fires during `submit` starts the abort as in
    /// [`Self::run_request`]. The request stays guarded until `complete`
    /// ends, so dropping it while `complete` runs starts the abort.
    pub(super) async fn run_request_with_submit_deadline<S, T, F, C>(
        &self,
        abort: RequestAbort,
        cleanup_wait: CleanupWait,
        deadline: Option<ClientDeadline>,
        submit: impl Future<Output = Result<S, ApiError>>,
        complete: C,
    ) -> Result<T, ApiError>
    where
        C: FnOnce(S) -> F,
        F: Future<Output = Result<T, ApiError>>,
    {
        let mut in_flight = self.in_flight(abort, cleanup_wait);
        let result = match in_flight.within(deadline, submit).await {
            Ok(submitted) => complete(submitted).await,
            Err(error) => Err(error),
        };
        in_flight.answered();
        result
    }

    fn in_flight(&self, abort: RequestAbort, cleanup_wait: CleanupWait) -> InFlight<'_> {
        InFlight {
            report: self,
            cleanup_wait,
            request_id: abort.request_id,
            abort: Some(abort),
        }
    }

    /// Settle the operation's `result` once it has ended.
    ///
    /// * A `QueryTimeout` carries what its request's abort achieved by the
    ///   deadline plus `cleanup_wait`.
    /// * A cancellation after a client deadline fired reports the first
    ///   deadline, the same way.
    /// * Any other cancellation carries the combined outcome of the aborts it
    ///   started: all aborted, all not running, or not confirmed when they
    ///   disagree or one did not answer in time. It carries none when no
    ///   request was in flight.
    /// * Success and every other error return at once. An abort started for
    ///   a request the operation dropped keeps running detached.
    ///
    /// The session held through [`Self::hold_session`] is released once the
    /// result is settled and the aborts it does not report have answered or
    /// reached their cutoffs.
    async fn settle<T>(self, result: Result<T, ApiError>) -> Result<T, ApiError> {
        let error = match result {
            Ok(value) => return Ok(value),
            Err(error) => error,
        };
        let mut aborts = self.0.into_inner_recover();
        let timeout = match &error {
            ApiError::QueryTimeout { request_id, .. } => aborts
                .timed_out
                .iter_mut()
                .find(|(timed_out, _)| timed_out.request_id.to_string() == *request_id),
            ApiError::Cancelled { .. } => aborts.timed_out.first_mut(),
            _ => return Err(error),
        };
        if let Some((timed_out, abort)) = timeout {
            return Err(timed_out.error(abort.outcome().await));
        }
        match error {
            ApiError::Cancelled { location, .. } => {
                let outcomes = futures::future::join_all(
                    aborts.abandoned.iter_mut().map(PendingAbort::outcome),
                )
                .await;
                Err(ApiError::Cancelled {
                    abort: combined(&outcomes),
                    location,
                })
            }
            other => Err(other),
        }
    }

    /// Settle `result` the way [`Self::settle`] settles a `QueryTimeout`, when
    /// it is the timeout of one of this report's requests, and retire that
    /// timeout from the report, so neither a later cancellation nor the
    /// operation's settlement reports it. For a request whose error the
    /// operation translates or handles itself. Dropped before the abort wait
    /// ends, the timeout stays in the report. Requests the operation dropped
    /// stay in the report either way.
    pub(super) async fn retire_timeout<T>(
        &self,
        result: Result<T, ApiError>,
    ) -> Result<T, ApiError> {
        let Err(ApiError::QueryTimeout { request_id, .. }) = &result else {
            return result;
        };
        let retiring = {
            let mut aborts = self.0.lock_recover();
            aborts
                .timed_out
                .iter()
                .position(|(timed_out, _)| timed_out.request_id.to_string() == *request_id)
                .map(|position| {
                    let (timed_out, abort) = aborts.timed_out.remove(position);
                    RetiringTimeout {
                        report: self,
                        position,
                        timed_out,
                        abort: Some(abort),
                    }
                })
        };
        match retiring {
            Some(retiring) => Err(retiring.settle().await),
            None => result,
        }
    }
}

fn combined(outcomes: &[CancellationAbortResult]) -> Option<CancellationAbortResult> {
    let first = *outcomes.first()?;
    Some(if outcomes.iter().all(|outcome| *outcome == first) {
        first
    } else {
        CancellationAbortResult::NotConfirmed
    })
}

/// A request that may still be running on the server. Dropping it before it
/// returns, `Ok` or `Err`, or times out starts its abort.
struct InFlight<'a> {
    report: &'a AbortReport,
    cleanup_wait: CleanupWait,
    request_id: uuid::Uuid,
    abort: Option<RequestAbort>,
}

impl InFlight<'_> {
    fn answered(mut self) {
        self.abort = None;
    }

    async fn within<T>(
        &mut self,
        deadline: Option<ClientDeadline>,
        request: impl Future<Output = Result<T, ApiError>>,
    ) -> Result<T, ApiError> {
        let Some((deadline, expires)) = deadline
            .and_then(|deadline| Some((deadline, Instant::now().checked_add(deadline.budget)?)))
        else {
            return request.await;
        };
        match tokio::time::timeout_at(expires, request).await {
            Ok(result) => result,
            Err(_elapsed) => Err(self.timed_out(deadline, expires)),
        }
    }

    fn timed_out(&mut self, deadline: ClientDeadline, expires: Instant) -> ApiError {
        let timed_out = TimedOut {
            deadline,
            request_id: self.request_id,
        };
        if let Some(abort) = self.abort.take() {
            let pending = PendingAbort {
                task: abort.start("client-side timeout"),
                cutoff: wait_until(expires, self.cleanup_wait),
            };
            self.report
                .0
                .lock_recover()
                .timed_out
                .push((timed_out, pending));
        }
        timed_out.error(CancellationAbortResult::NotConfirmed)
    }
}

impl Drop for InFlight<'_> {
    fn drop(&mut self) {
        if let Some(abort) = self.abort.take() {
            let pending = PendingAbort {
                task: abort.start("abandonment"),
                cutoff: wait_until(Instant::now(), self.cleanup_wait),
            };
            self.report.0.lock_recover().abandoned.push(pending);
        }
    }
}

/// Run a query-submitting operation under `operation_ctx`, then
/// [`AbortReport::settle`] its result.
///
/// `body` runs each of the operation's server-side requests as a request of
/// the [`AbortReport`] it is lent. Settling consumes that report, so an
/// operation settles once.
pub(super) async fn run_reporting_abort<T>(
    operation_ctx: Option<&OperationCtx>,
    method: &str,
    body: impl AsyncFnOnce(&AbortReport) -> Result<T, ApiError>,
) -> Result<T, ApiError> {
    let report = AbortReport(std::sync::Mutex::default());
    let result = run_opt(operation_ctx, method, body(&report)).await;
    report.settle(result).await
}

/// The not yet sent abort-request for one server-side request. Starting it
/// consumes it, so a request is aborted at most once.
pub(super) struct RequestAbort {
    request_id: uuid::Uuid,
    what: &'static str,
    send: BoxFuture<'static, Result<AbortOutcome, ApiError>>,
}

impl RequestAbort {
    pub(super) fn new(
        conn_arc: Arc<Mutex<Connection>>,
        request_id: uuid::Uuid,
        sql: String,
        what: &'static str,
    ) -> Self {
        Self {
            request_id,
            what,
            send: async move {
                abort_query_by_request_id(&conn_arc, request_id.to_string(), sql).await
            }
            .boxed(),
        }
    }

    #[cfg(test)]
    fn scripted(
        request_id: uuid::Uuid,
        send: impl Future<Output = Result<AbortOutcome, ApiError>> + Send + 'static,
    ) -> Self {
        Self {
            request_id,
            what: "scripted request",
            send: send.boxed(),
        }
    }

    fn start(self, trigger: &'static str) -> AbortTask {
        let Self { what, send, .. } = self;
        spawn_abort(async move {
            let outcome = send.await;
            match &outcome {
                Ok(outcome) => tracing::debug!(?outcome, "aborted {what} after {trigger}"),
                Err(error) => tracing::warn!(%error, "failed to abort {what} after {trigger}"),
            }
            outcome
        })
    }
}

fn abort_result(outcome: AbortOutcome) -> CancellationAbortResult {
    match outcome {
        AbortOutcome::Aborted => CancellationAbortResult::Aborted,
        AbortOutcome::NotRunning => CancellationAbortResult::NotRunning,
    }
}

/// Submit `query_input` with session refresh, as one request of `report`'s
/// operation (see [`AbortReport::run_request`]). `request_id` is minted by the
/// caller so submit and abort share one identity. `operation_ctx` is the
/// operation's context, which gets the query ID once the server accepts the
/// query for polling.
#[allow(clippy::too_many_arguments)]
pub(super) async fn submit_query(
    operation_ctx: Option<&OperationCtx>,
    report: &AbortReport,
    conn_arc: &Arc<Mutex<Connection>>,
    transport: &QueryTransport,
    query_input: QueryInput<'_>,
    execution_mode: QueryExecutionMode,
    request_id: uuid::Uuid,
    deadline: SubmitDeadline,
) -> Result<Response, ApiError> {
    let abort = RequestAbort::new(
        conn_arc.clone(),
        request_id,
        query_input.sql.clone(),
        "query",
    );
    let (deadline, retry_polls_until_stopped) = match deadline {
        SubmitDeadline::Statement {
            query_timeout,
            statement_timeout,
            cancellable,
        } => {
            if let Some(timeout) = statement_timeout
                && query_timeout.is_none_or(|deadline| timeout + STATEMENT_TIMEOUT_GRACE < deadline)
            {
                let deadline = ClientDeadline {
                    budget: timeout + STATEMENT_TIMEOUT_GRACE,
                    statement_timeout: Some(timeout),
                };
                (Some(deadline), true)
            } else {
                (
                    query_timeout.map(ClientDeadline::request),
                    query_timeout.is_some() || cancellable,
                )
            }
        }
        SubmitDeadline::Request(budget) => (budget.map(ClientDeadline::request), false),
    };
    let request = Box::pin(post_then_poll(
        conn_arc,
        transport,
        query_input,
        execution_mode,
        request_id,
        retry_polls_until_stopped,
        operation_ctx,
    ));
    report
        .run_request(abort, transport.cleanup_wait, deadline, request)
        .await
}

enum Posted {
    Done(Box<Response>),
    Poll(DetachedContext),
}

#[derive(Clone, Copy)]
pub(super) enum PollRefresh {
    Submit,
    ValidSession,
}

pub(super) async fn poll_until_complete(
    conn_arc: &Arc<Mutex<Connection>>,
    http_client: &reqwest::Client,
    query_parameters: &QueryParameters,
    retry_policy: &RetryPolicy,
    detached_ctx: DetachedContext,
    refresh: PollRefresh,
) -> Result<Response, ApiError> {
    let mut is_first_poll = true;
    let mut delay_i = 0;
    let mut sleep_ms = retry_policy.poll_backoff.base.as_millis() as f64;
    loop {
        if !is_first_poll {
            let delay = if delay_i < INLINE_SHORT_POLL_DELAYS.len() {
                INLINE_SHORT_POLL_DELAYS[delay_i]
            } else {
                sleep_ms = next_poll_delay_ms(sleep_ms, &retry_policy.poll_backoff);
                Duration::from_millis(sleep_ms as u64)
            };
            delay_i += 1;
            if !delay.is_zero() {
                tokio::time::sleep(delay).await;
            }
        }

        let poll = {
            let http_client = http_client.clone();
            let query_parameters = query_parameters.clone();
            let retry_policy = retry_policy.clone();
            let detached_ctx = detached_ctx.clone();
            move |token: crate::sensitive::SensitiveString| {
                let http_client = http_client.clone();
                let query_parameters = query_parameters.clone();
                let retry_policy = retry_policy.clone();
                let detached_ctx = detached_ctx.clone();
                async move {
                    poll_detached_once(
                        &http_client,
                        &query_parameters,
                        token.reveal(),
                        &detached_ctx,
                        &retry_policy,
                        is_first_poll,
                    )
                    .await
                }
            }
        };
        let step = match refresh {
            PollRefresh::Submit => with_session_refresh(conn_arc, poll).await?,
            PollRefresh::ValidSession => with_valid_session(conn_arc, poll).await?,
        };
        is_first_poll = false;
        if let Some(response) = step {
            return Ok(response);
        }
    }
}

async fn post_then_poll(
    conn_arc: &Arc<Mutex<Connection>>,
    transport: &QueryTransport,
    query_input: QueryInput<'_>,
    execution_mode: QueryExecutionMode,
    request_id: uuid::Uuid,
    retry_polls_until_stopped: bool,
    operation_ctx: Option<&OperationCtx>,
) -> Result<Response, ApiError> {
    let posted = with_session_refresh(conn_arc, |token| {
        let query_input = query_input.clone();
        async move {
            match snowflake_query_with_client_detachable(
                &transport.http_client,
                &transport.query_parameters,
                token.reveal(),
                query_input,
                QueryOptions {
                    retry_policy: transport.retry_policy.clone(),
                    execution_mode,
                    request_id: Some(request_id),
                },
                transport.xp_backend.as_deref(),
            )
            .await
            {
                DetachableQueryOutcome::Completed(result) => {
                    result.map(|response| Posted::Done(Box::new(response)))
                }
                DetachableQueryOutcome::Detached(detached_ctx) => Ok(Posted::Poll(*detached_ctx)),
            }
        }
    })
    .await;

    let result = match posted {
        Ok(Posted::Done(response)) => Ok(*response),
        Ok(Posted::Poll(detached_ctx)) => {
            if let (Some(operation_ctx), Some(query_id)) = (operation_ctx, detached_ctx.query_id())
            {
                operation_ctx.set_query_id(query_id.to_owned());
            }
            let poll_policy =
                retry_polls_until_stopped.then(|| transport.retry_policy.for_accepted_query_poll());
            let polled = poll_until_complete(
                conn_arc,
                &transport.http_client,
                &transport.query_parameters,
                poll_policy.as_ref().unwrap_or(&transport.retry_policy),
                detached_ctx,
                PollRefresh::Submit,
            )
            .await;
            match (execution_mode, &polled) {
                (QueryExecutionMode::Async, Err(ApiError::Query { source, .. }))
                    if matches!(
                        source.as_ref(),
                        RestError::AsyncPollResultNotFound {
                            is_first_poll: true,
                            ..
                        }
                    ) =>
                {
                    with_session_refresh(conn_arc, |token| {
                        let query_input = query_input.clone();
                        async move {
                            snowflake_query_with_client(
                                &transport.http_client,
                                transport.query_parameters.clone(),
                                token.reveal(),
                                query_input,
                                QueryOptions {
                                    retry_policy: transport.retry_policy.clone(),
                                    execution_mode: QueryExecutionMode::Blocking,
                                    request_id: Some(request_id),
                                },
                                transport.xp_backend.as_deref(),
                            )
                            .await
                        }
                    })
                    .await
                }
                _ => polled,
            }
        }
        Err(error) => Err(error),
    };

    if let Err(ApiError::Query { source, .. }) = &result
        && let RestError::QueryFailed {
            query_context: Some(qctx),
            ..
        } = source.as_ref()
    {
        let mut conn = conn_arc.lock().await;
        conn.query_context_cache
            .update_query_context_cache(Some(qctx), None)
            .await;
    }
    result
}

/// A started abort's task, which yields its outcome and the instant it
/// finished. `None` once the outcome is read, or when no runtime was there to
/// send the abort on.
type AbortTask = Option<tokio::task::JoinHandle<(CancellationAbortResult, Instant)>>;

/// Spawn `abort` so it runs to its end whether or not anyone awaits it.
/// Never panics, so it is safe to call from `Drop`: outside a Tokio runtime
/// the abort is not sent and reports not confirmed.
fn spawn_abort<F>(abort: F) -> AbortTask
where
    F: Future<Output = Result<AbortOutcome, ApiError>> + Send + 'static,
{
    let Ok(runtime) = tokio::runtime::Handle::try_current() else {
        tracing::warn!("no runtime to send the abort-request on");
        return None;
    };
    Some(runtime.spawn(async move {
        let outcome = match abort.await {
            Ok(outcome) => abort_result(outcome),
            Err(_) => CancellationAbortResult::NotConfirmed,
        };
        (outcome, Instant::now())
    }))
}

/// When a `wait` that starts at `from` ends. `None` waits without a bound,
/// including a bound past what `Instant` holds.
pub(super) fn wait_until(from: Instant, wait: CleanupWait) -> Option<Instant> {
    match wait {
        CleanupWait::Bounded(wait) => from.checked_add(wait),
        CleanupWait::Unbounded => None,
    }
}

/// What `abort` achieved by `until`, however late this is awaited: an abort
/// that finished after `until` is not confirmed. `None` waits without a bound.
async fn abort_outcome_by(
    until: Option<Instant>,
    abort: &mut AbortTask,
) -> CancellationAbortResult {
    let Some(task) = abort.as_mut() else {
        return CancellationAbortResult::NotConfirmed;
    };
    let finished = match until {
        None => task.await,
        Some(until) => match tokio::time::timeout_at(until, task).await {
            Ok(finished) => finished,
            Err(_elapsed) => return CancellationAbortResult::NotConfirmed,
        },
    };
    *abort = None;
    match finished {
        Ok((outcome, finished)) if until.is_none_or(|until| finished <= until) => outcome,
        Ok(_) | Err(_) => CancellationAbortResult::NotConfirmed,
    }
}

/// `POST /queries/v1/abort-request`. Aborts are idempotent server-side.
pub(super) async fn abort_query_by_request_id(
    conn_arc: &Arc<Mutex<Connection>>,
    request_id: String,
    sql_text: String,
) -> Result<AbortOutcome, ApiError> {
    let transport = query_context(conn_arc).await?;

    let cancel = with_valid_session(conn_arc, |token| {
        let transport = &transport;
        let request_id = &request_id;
        let sql_text = &sql_text;
        async move {
            snowflake_cancel_query(
                &transport.http_client,
                &transport.query_parameters,
                token.reveal(),
                request_id,
                sql_text,
                transport.xp_backend.as_deref(),
            )
            .await
        }
    });

    bound_abort(transport.abort_request_timeout, &request_id, cancel).await
}

/// Waits for `cancel` for at most `timeout`; `None` waits without a bound.
async fn bound_abort<F>(
    timeout: Option<Duration>,
    request_id: &str,
    cancel: F,
) -> Result<AbortOutcome, ApiError>
where
    F: Future<Output = Result<AbortOutcome, ApiError>>,
{
    let Some(timeout) = timeout else {
        return cancel.await;
    };
    tokio::time::timeout(timeout, cancel)
        .await
        .unwrap_or_else(|_elapsed| {
            tracing::warn!(timeout_secs = timeout.as_secs(), "abort-request timed out");
            Err(CancelTimeoutSnafu {
                timeout,
                request_id,
            }
            .build())
        })
}

/// Transport for a query, or `ConnectionClosed` if the connection is not open
/// (`Closing` included: logout is already in flight).
pub(super) async fn query_context(
    conn: &Arc<Mutex<Connection>>,
) -> Result<QueryTransport, ApiError> {
    let conn = conn.lock().await;
    if conn.close_state.load(Ordering::SeqCst) != CloseState::Open {
        return ConnectionClosedSnafu {}.fail();
    }
    let settings = conn.effective_settings();
    Ok(QueryTransport {
        query_parameters: conn.query_transport_parameters().await?,
        http_client: conn
            .http_client
            .clone()
            .context(ConnectionNotInitializedSnafu)?,
        retry_policy: RetryPolicy::query(&settings),
        xp_backend: conn.xp_backend_arc().context(QuerySnafu)?,
        abort_request_timeout: conn.timeout_config.abort_request_timeout,
        cleanup_wait: conn.timeout_config.cleanup_wait,
    })
}

/// Write session names/params on success, and the query-context cache from any
/// response. `queryContext` can arrive on a failed envelope; session names from
/// a failed response are not applied.
pub(super) async fn update_caches(
    conn_arc: &Arc<Mutex<Connection>>,
    query: &str,
    response: &Response,
) {
    let mut conn = conn_arc.lock().await;
    if response.success {
        conn.update_session_params_cache(
            query,
            response.data.parameters.as_ref(),
            &FinalSessionNames {
                database: response.data.final_database_name.clone(),
                schema: response.data.final_schema_name.clone(),
                warehouse: response.data.final_warehouse_name.clone(),
                role: response.data.final_role_name.clone(),
            },
        )
        .await;
        conn.start_heartbeat_if_session_keeps_alive().await;
    }
    conn.query_context_cache
        .update_query_context_cache(
            response.data.query_context.as_ref(),
            response.data.parameters.as_ref(),
        )
        .await;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::apis::database_driver_v1::global_state::WrapperPresets;
    use crate::config::ParamStore;
    use crate::rest::snowflake::query_response::{Data, QueryContext, QueryContextEntry};
    use futures::{StreamExt as _, TryStreamExt as _};

    fn never_answers() -> impl Future<Output = Result<AbortOutcome, ApiError>> {
        std::future::pending()
    }

    async fn report_abort_within<F>(wait: CleanupWait, abort: F) -> CancellationAbortResult
    where
        F: Future<Output = Result<AbortOutcome, ApiError>> + Send + 'static,
    {
        abort_outcome_by(wait_until(Instant::now(), wait), &mut spawn_abort(abort)).await
    }

    const CLEANUP_WAIT: CleanupWait = CleanupWait::Bounded(Duration::from_secs(5));

    type AbortStarts = Arc<std::sync::Mutex<Vec<(usize, Instant)>>>;

    #[derive(Clone, Copy, Debug)]
    enum Answer {
        Aborted,
        NotRunning,
        Fails,
        Never,
    }

    fn secs(secs: u64) -> Duration {
        Duration::from_secs(secs)
    }

    fn deadline(budget: u64) -> Option<ClientDeadline> {
        Some(ClientDeadline::request(secs(budget)))
    }

    fn scripted_abort(
        request: usize,
        answer: Answer,
        after: Duration,
        starts: &AbortStarts,
    ) -> RequestAbort {
        let starts = Arc::clone(starts);
        RequestAbort::scripted(uuid::Uuid::new_v4(), async move {
            starts.lock_recover().push((request, Instant::now()));
            match answer {
                Answer::Never => std::future::pending::<()>().await,
                _ => tokio::time::sleep(after).await,
            }
            match answer {
                Answer::Aborted => Ok(AbortOutcome::Aborted),
                Answer::NotRunning => Ok(AbortOutcome::NotRunning),
                Answer::Fails | Answer::Never => Err(ConnectionClosedSnafu {}.build()),
            }
        })
    }

    async fn answers_after(after: Duration) -> Result<u8, ApiError> {
        tokio::time::sleep(after).await;
        Ok(7)
    }

    fn cancel_after(operation_ctx: &OperationCtx, after: Duration) {
        let token = operation_ctx.token().clone();
        tokio::spawn(async move {
            tokio::time::sleep(after).await;
            token.cancel();
        });
    }

    fn started_aborts(starts: &AbortStarts) -> Vec<(usize, Instant)> {
        let mut started = starts.lock_recover().clone();
        started.sort_by_key(|(request, _)| *request);
        started
    }

    async fn let_detached_aborts_run() {
        tokio::time::sleep(secs(3600)).await;
    }

    #[tokio::test(start_paused = true)]
    async fn a_request_that_answers_in_time_starts_no_abort() {
        let starts = AbortStarts::default();
        let abort = scripted_abort(0, Answer::Aborted, secs(1), &starts);

        let result = run_reporting_abort(None, "test", async |report| {
            report
                .run_request(abort, CLEANUP_WAIT, deadline(10), answers_after(secs(5)))
                .await
        })
        .await;

        assert!(matches!(result, Ok(7)), "unexpected: {result:?}");
        let_detached_aborts_run().await;
        assert!(started_aborts(&starts).is_empty());
    }

    #[tokio::test(start_paused = true)]
    async fn a_submit_deadline_does_not_bound_what_follows_the_submission() {
        let started = Instant::now();
        let starts = AbortStarts::default();
        let abort = scripted_abort(0, Answer::Aborted, secs(1), &starts);

        let result = run_reporting_abort(None, "test", async |report| {
            report
                .run_request_with_submit_deadline(
                    abort,
                    CLEANUP_WAIT,
                    deadline(10),
                    answers_after(secs(5)),
                    |_| answers_after(secs(30)),
                )
                .await
        })
        .await;

        assert!(matches!(result, Ok(7)), "unexpected: {result:?}");
        assert_eq!(started.elapsed(), secs(35));
        let_detached_aborts_run().await;
        assert!(started_aborts(&starts).is_empty());
    }

    #[tokio::test(start_paused = true)]
    async fn a_request_dropped_after_its_timed_submission_is_aborted_at_the_drop() {
        let started = Instant::now();
        let starts = AbortStarts::default();
        let operation_ctx = OperationCtx::with_own_token();
        cancel_after(&operation_ctx, secs(20));
        let abort = scripted_abort(0, Answer::Aborted, secs(1), &starts);

        let result = run_reporting_abort(Some(&operation_ctx), "test", async |report| {
            report
                .run_request_with_submit_deadline(
                    abort,
                    CLEANUP_WAIT,
                    deadline(10),
                    answers_after(secs(5)),
                    |_| answers_after(secs(60)),
                )
                .await
        })
        .await;

        match result {
            Err(ApiError::Cancelled { abort, .. }) => {
                assert_eq!(abort, Some(CancellationAbortResult::Aborted));
            }
            other => panic!("expected Cancelled, got {other:?}"),
        }
        assert_eq!(started_aborts(&starts), [(0, started + secs(20))]);
    }

    #[test_case::test_case(Answer::Aborted, CancellationAbortResult::Aborted, 12; "aborted")]
    #[test_case::test_case(
        Answer::NotRunning, CancellationAbortResult::NotRunning, 12; "not_running"
    )]
    #[test_case::test_case(Answer::Fails, CancellationAbortResult::NotConfirmed, 12; "failed")]
    #[test_case::test_case(
        Answer::Never, CancellationAbortResult::NotConfirmed, 15; "never_answers"
    )]
    #[tokio::test(start_paused = true)]
    async fn a_timed_out_request_reports_its_abort_outcome_by_the_deadline_plus_cleanup_wait(
        answer: Answer,
        expected: CancellationAbortResult,
        returns_at: u64,
    ) {
        let started = Instant::now();
        let starts = AbortStarts::default();
        let abort = scripted_abort(0, answer, secs(2), &starts);

        let result = run_reporting_abort(None, "test", async |report| {
            report
                .run_request(abort, CLEANUP_WAIT, deadline(10), answers_after(secs(60)))
                .await
        })
        .await;

        assert_eq!(started.elapsed(), secs(returns_at));
        match result {
            Err(ApiError::QueryTimeout { budget, abort, .. }) => {
                assert_eq!(budget, secs(10));
                assert_eq!(abort, expected);
            }
            other => panic!("expected QueryTimeout, got {other:?}"),
        }
        assert_eq!(started_aborts(&starts), [(0, started + secs(10))]);
    }

    #[derive(Clone, Copy, Debug)]
    enum LateRead {
        TheTimeoutReturnsLate,
        ACancelFollowsTheDeadline,
    }

    #[test_case::test_matrix(
        [(4, CancellationAbortResult::Aborted), (6, CancellationAbortResult::NotConfirmed)],
        [LateRead::TheTimeoutReturnsLate, LateRead::ACancelFollowsTheDeadline]
    )]
    #[tokio::test(start_paused = true)]
    async fn an_abort_read_after_its_cutoff_counts_only_if_it_answered_by_the_cutoff(
        (acknowledged_after, expected): (u64, CancellationAbortResult),
        read: LateRead,
    ) {
        let started = Instant::now();
        let starts = AbortStarts::default();
        let operation_ctx = OperationCtx::with_own_token();
        cancel_after(&operation_ctx, secs(17));
        let abort = scripted_abort(0, Answer::Aborted, secs(acknowledged_after), &starts);

        let result = run_reporting_abort(Some(&operation_ctx), "test", async |report| {
            let timed_out = report
                .run_request(abort, CLEANUP_WAIT, deadline(10), answers_after(secs(60)))
                .await;
            match read {
                LateRead::TheTimeoutReturnsLate => {
                    tokio::time::sleep(secs(7)).await;
                    timed_out
                }
                LateRead::ACancelFollowsTheDeadline => std::future::pending().await,
            }
        })
        .await;

        assert_eq!(started.elapsed(), secs(17));
        match result {
            Err(ApiError::QueryTimeout { abort, .. }) => assert_eq!(abort, expected),
            other => panic!("expected QueryTimeout, got {other:?}"),
        }
        assert_eq!(started_aborts(&starts), [(0, started + secs(10))]);
    }

    #[tokio::test(start_paused = true)]
    async fn a_cancellation_after_a_client_deadline_reports_the_first_timeout() {
        let started = Instant::now();
        let starts = AbortStarts::default();
        let operation_ctx = OperationCtx::with_own_token();
        cancel_after(&operation_ctx, secs(12));
        let first = scripted_abort(0, Answer::NotRunning, secs(1), &starts);
        let first_id = first.request_id;
        let second = scripted_abort(1, Answer::Aborted, secs(1), &starts);

        let result = run_reporting_abort(Some(&operation_ctx), "test", async |report| {
            let _timeouts = futures::join!(
                report.run_request(first, CLEANUP_WAIT, deadline(8), answers_after(secs(60))),
                report.run_request(second, CLEANUP_WAIT, deadline(10), answers_after(secs(60))),
            );
            std::future::pending::<Result<u8, ApiError>>().await
        })
        .await;

        assert_eq!(started.elapsed(), secs(12));
        match result {
            Err(ApiError::QueryTimeout {
                budget,
                request_id,
                abort,
                ..
            }) => {
                assert_eq!(budget, secs(8));
                assert_eq!(request_id, first_id.to_string());
                assert_eq!(abort, CancellationAbortResult::NotRunning);
            }
            other => panic!("expected QueryTimeout, got {other:?}"),
        }
        assert_eq!(
            started_aborts(&starts),
            [(0, started + secs(8)), (1, started + secs(10))]
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_retired_timeout_is_settled_at_once_and_not_reported_by_a_later_cancellation() {
        let started = Instant::now();
        let starts = AbortStarts::default();
        let operation_ctx = OperationCtx::with_own_token();
        cancel_after(&operation_ctx, secs(20));
        let abort = scripted_abort(0, Answer::Aborted, secs(2), &starts);

        let result = run_reporting_abort(Some(&operation_ctx), "test", async |report| {
            let timed_out = report
                .run_request(abort, CLEANUP_WAIT, deadline(10), answers_after(secs(60)))
                .await;
            let retired = report.retire_timeout(timed_out).await;
            assert_eq!(started.elapsed(), secs(12));
            match retired {
                Err(ApiError::QueryTimeout { abort, .. }) => {
                    assert_eq!(abort, CancellationAbortResult::Aborted);
                }
                other => panic!("expected QueryTimeout, got {other:?}"),
            }
            std::future::pending::<Result<u8, ApiError>>().await
        })
        .await;

        assert_eq!(started.elapsed(), secs(20));
        match result {
            Err(ApiError::Cancelled { abort, .. }) => assert_eq!(abort, None),
            other => panic!("expected Cancelled, got {other:?}"),
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_cancellation_while_a_timeout_is_retired_reports_that_timeout() {
        let started = Instant::now();
        let starts = AbortStarts::default();
        let operation_ctx = OperationCtx::with_own_token();
        cancel_after(&operation_ctx, secs(12));
        let abort = scripted_abort(0, Answer::Aborted, secs(4), &starts);

        let result = run_reporting_abort(Some(&operation_ctx), "test", async |report| {
            let timed_out = report
                .run_request(abort, CLEANUP_WAIT, deadline(10), answers_after(secs(60)))
                .await;
            report.retire_timeout(timed_out).await
        })
        .await;

        assert_eq!(started.elapsed(), secs(14));
        match result {
            Err(ApiError::QueryTimeout { budget, abort, .. }) => {
                assert_eq!(budget, secs(10));
                assert_eq!(abort, CancellationAbortResult::Aborted);
            }
            other => panic!("expected QueryTimeout, got {other:?}"),
        }
    }

    #[test_case::test_case(
        [Answer::Aborted, Answer::Aborted], Some(CancellationAbortResult::Aborted), 7;
        "all_aborted"
    )]
    #[test_case::test_case(
        [Answer::NotRunning, Answer::NotRunning], Some(CancellationAbortResult::NotRunning), 7;
        "all_not_running"
    )]
    #[test_case::test_case(
        [Answer::Aborted, Answer::NotRunning], Some(CancellationAbortResult::NotConfirmed), 7;
        "disagreeing"
    )]
    #[test_case::test_case(
        [Answer::Aborted, Answer::Never], Some(CancellationAbortResult::NotConfirmed), 10;
        "one_never_answers"
    )]
    #[tokio::test(start_paused = true)]
    async fn a_cancellation_reports_the_combined_outcome_of_the_aborts_it_started(
        answers: [Answer; 2],
        expected: Option<CancellationAbortResult>,
        returns_at: u64,
    ) {
        let started = Instant::now();
        let starts = AbortStarts::default();
        let operation_ctx = OperationCtx::with_own_token();
        cancel_after(&operation_ctx, secs(5));
        let [first, second] = answers;
        let first = scripted_abort(0, first, secs(2), &starts);
        let second = scripted_abort(1, second, secs(2), &starts);

        let result = run_reporting_abort(Some(&operation_ctx), "test", async |report| {
            futures::try_join!(
                report.run_request(first, CLEANUP_WAIT, None, answers_after(secs(60))),
                report.run_request(second, CLEANUP_WAIT, None, answers_after(secs(60))),
            )
        })
        .await;

        assert_eq!(started.elapsed(), secs(returns_at));
        match result {
            Err(ApiError::Cancelled { abort, .. }) => assert_eq!(abort, expected),
            other => panic!("expected Cancelled, got {other:?}"),
        }
        assert_eq!(
            started_aborts(&starts),
            [(0, started + secs(5)), (1, started + secs(5))]
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_cancellation_with_no_request_in_flight_carries_no_abort_outcome() {
        let started = Instant::now();
        let operation_ctx = OperationCtx::with_own_token();
        cancel_after(&operation_ctx, secs(5));

        let result: Result<u8, ApiError> =
            run_reporting_abort(Some(&operation_ctx), "test", async |_| {
                std::future::pending().await
            })
            .await;

        assert_eq!(started.elapsed(), secs(5));
        match result {
            Err(ApiError::Cancelled { abort, .. }) => assert_eq!(abort, None),
            other => panic!("expected Cancelled, got {other:?}"),
        }
    }

    #[test_case::test_case(CleanupWait::Bounded(Duration::from_secs(5)); "bounded_wait")]
    #[test_case::test_case(CleanupWait::Unbounded; "unbounded_wait")]
    #[tokio::test(start_paused = true)]
    async fn an_error_returns_at_once_while_the_abort_of_a_dropped_sibling_continues(
        cleanup_wait: CleanupWait,
    ) {
        let started = Instant::now();
        let starts = AbortStarts::default();
        let operation_ctx = OperationCtx::with_own_token();
        let failing = scripted_abort(0, Answer::Aborted, secs(1), &starts);
        let running = scripted_abort(1, Answer::Never, secs(1), &starts);

        let result = run_reporting_abort(Some(&operation_ctx), "test", async |report| {
            futures::try_join!(
                report.run_request(failing, cleanup_wait, None, async {
                    tokio::time::sleep(secs(3)).await;
                    Err::<u8, _>(ConnectionClosedSnafu {}.build())
                }),
                report.run_request(running, cleanup_wait, None, answers_after(secs(60))),
            )
        })
        .await;

        assert_eq!(started.elapsed(), secs(3));
        assert!(
            matches!(result, Err(ApiError::ConnectionClosed { .. })),
            "unexpected: {result:?}"
        );
        let_detached_aborts_run().await;
        assert_eq!(started_aborts(&starts), [(1, started + secs(3))]);
    }

    #[derive(Clone, Copy, Debug)]
    enum Shape {
        Alone,
        BesideARunningSibling,
    }

    #[derive(Clone, Copy, Debug)]
    enum ServerAnswer {
        Succeeds,
        Fails,
    }

    #[derive(Clone, Copy, Debug)]
    enum Deadline {
        None,
        BeforeTheAnswer,
        AtTheAnswer,
        AfterTheAnswer,
    }

    #[derive(Clone, Copy, Debug)]
    enum Cancel {
        Never,
        BeforeTheDeadline,
        AtTheDeadline,
        DuringTheAbortWait,
        AfterTheAbortAnswered,
    }

    #[derive(Clone, Copy, Debug)]
    enum AbortScript {
        Acknowledged,
        AnswersAfterTheCutoff,
        NeverAnswers,
        Fails,
    }

    #[derive(Clone, Copy, Debug)]
    enum Wait {
        Bounded,
        Unbounded,
    }

    #[derive(Clone, Copy, Debug)]
    struct Interleaving {
        shape: Shape,
        answer: ServerAnswer,
        deadline: Deadline,
        cancel: Cancel,
        abort: AbortScript,
        wait: Wait,
    }

    const DEADLINE_SECS: u64 = 10;
    const WAIT_SECS: u64 = 5;
    const SIBLING_ANSWER_SECS: u64 = 30;

    impl Interleaving {
        fn requests(self) -> Vec<(u64, bool)> {
            let answer_at = match self.deadline {
                Deadline::None | Deadline::BeforeTheAnswer => 2 * DEADLINE_SECS,
                Deadline::AtTheAnswer => DEADLINE_SECS,
                Deadline::AfterTheAnswer => DEADLINE_SECS / 2,
            };
            let first = (answer_at, matches!(self.answer, ServerAnswer::Succeeds));
            match self.shape {
                Shape::Alone => vec![first],
                Shape::BesideARunningSibling => vec![first, (SIBLING_ANSWER_SECS, true)],
            }
        }

        fn deadline(self) -> Option<u64> {
            match self.deadline {
                Deadline::None => None,
                _ => Some(DEADLINE_SECS),
            }
        }

        fn cancel(self) -> Option<u64> {
            match self.cancel {
                Cancel::Never => None,
                Cancel::BeforeTheDeadline => Some(7),
                Cancel::AtTheDeadline => Some(DEADLINE_SECS),
                Cancel::DuringTheAbortWait => Some(12),
                Cancel::AfterTheAbortAnswered => Some(16),
            }
        }

        fn cleanup_wait(self) -> CleanupWait {
            match self.wait {
                Wait::Bounded => CleanupWait::Bounded(secs(WAIT_SECS)),
                Wait::Unbounded => CleanupWait::Unbounded,
            }
        }

        fn abort_script(self) -> (Answer, Duration) {
            match self.abort {
                AbortScript::Acknowledged => (Answer::Aborted, secs(4)),
                AbortScript::AnswersAfterTheCutoff => (Answer::Aborted, secs(30)),
                AbortScript::NeverAnswers => (Answer::Never, secs(0)),
                AbortScript::Fails => (Answer::Fails, secs(4)),
            }
        }

        /// What the caller sees of an abort started at `started`: when it
        /// stops waiting, and the outcome it reports. `None` waits forever.
        fn awaited(self, started: u64) -> Option<(u64, CancellationAbortResult)> {
            let cutoff = match self.wait {
                Wait::Bounded => Some(started + WAIT_SECS),
                Wait::Unbounded => None,
            };
            let (answer, after) = self.abort_script();
            let answered = match answer {
                Answer::Aborted => {
                    Some((started + after.as_secs(), CancellationAbortResult::Aborted))
                }
                Answer::NotRunning => Some((
                    started + after.as_secs(),
                    CancellationAbortResult::NotRunning,
                )),
                Answer::Fails => Some((
                    started + after.as_secs(),
                    CancellationAbortResult::NotConfirmed,
                )),
                Answer::Never => None,
            };
            match (answered, cutoff) {
                (Some((at, outcome)), Some(cutoff)) if at <= cutoff => Some((at, outcome)),
                (_, Some(cutoff)) => Some((cutoff, CancellationAbortResult::NotConfirmed)),
                (answered, None) => answered,
            }
        }

        /// The model: each request ends when it answers or, strictly earlier,
        /// when the deadline fires. The operation ends when the first request
        /// fails, or when the last one succeeds, unless a cancel strictly
        /// before that drops every request still in flight. A request is
        /// aborted once if it timed out or was dropped in flight.
        fn expected(self) -> Expected {
            let deadline = self.deadline();
            let ends: Vec<(u64, Option<bool>)> = self
                .requests()
                .into_iter()
                .map(|(at, succeeds)| match deadline {
                    Some(deadline) if deadline < at => (deadline, None),
                    _ => (at, Some(succeeds)),
                })
                .collect();
            let failure = (0..ends.len())
                .filter(|&request| ends[request].1 != Some(true))
                .min_by_key(|&request| (ends[request].0, request));
            let decided = match failure {
                Some(request) => ends[request].0,
                None => ends.iter().map(|&(at, _)| at).max().unwrap_or(0),
            };
            let in_flight_at = |instant: u64| -> Vec<(usize, u64)> {
                (0..ends.len())
                    .filter(|&request| ends[request].0 > instant)
                    .map(|request| (request, instant))
                    .collect()
            };

            if let Some(cancel) = self.cancel().filter(|&cancel| cancel < decided) {
                let aborts = in_flight_at(cancel);
                let (settled, returns_at) = if aborts.is_empty() {
                    (Settled::Cancelled(None), Some(cancel))
                } else {
                    match self.awaited(cancel) {
                        Some((at, abort)) => (Settled::Cancelled(Some(abort)), Some(at)),
                        None => (Settled::Hangs, None),
                    }
                };
                return Expected {
                    settled,
                    returns_at,
                    aborts,
                };
            }

            let mut aborts: Vec<(usize, u64)> = (0..ends.len())
                .filter(|&request| ends[request].1.is_none() && ends[request].0 <= decided)
                .map(|request| (request, ends[request].0))
                .collect();
            aborts.extend(in_flight_at(decided));
            aborts.sort_unstable();
            let (settled, returns_at) = match failure {
                None => (Settled::Succeeded, Some(decided)),
                Some(request) if ends[request].1.is_some() => (Settled::Failed, Some(decided)),
                Some(request) => match self.awaited(ends[request].0) {
                    Some((at, abort)) => {
                        (Settled::TimedOut { request, abort }, Some(at.max(decided)))
                    }
                    None => (Settled::Hangs, None),
                },
            };
            Expected {
                settled,
                returns_at,
                aborts,
            }
        }

        /// The session the operation holds is released once it returns and
        /// every abort it started has answered or reached its cutoff. `None`
        /// holds it forever.
        fn session_released_at(self, expected: &Expected) -> Option<u64> {
            expected
                .aborts
                .iter()
                .try_fold(expected.returns_at?, |released, &(_, started)| {
                    Some(released.max(self.awaited(started)?.0))
                })
        }
    }

    #[derive(Debug, PartialEq)]
    enum Settled {
        Succeeded,
        Failed,
        TimedOut {
            request: usize,
            abort: CancellationAbortResult,
        },
        Cancelled(Option<CancellationAbortResult>),
        Hangs,
    }

    #[derive(Debug)]
    struct Expected {
        settled: Settled,
        returns_at: Option<u64>,
        aborts: Vec<(usize, u64)>,
    }

    #[test_case::test_matrix(
        [Shape::Alone, Shape::BesideARunningSibling],
        [ServerAnswer::Succeeds, ServerAnswer::Fails],
        [Deadline::None, Deadline::BeforeTheAnswer, Deadline::AtTheAnswer, Deadline::AfterTheAnswer],
        [
            Cancel::Never,
            Cancel::BeforeTheDeadline,
            Cancel::AtTheDeadline,
            Cancel::DuringTheAbortWait,
            Cancel::AfterTheAbortAnswered
        ],
        [
            AbortScript::Acknowledged,
            AbortScript::AnswersAfterTheCutoff,
            AbortScript::NeverAnswers,
            AbortScript::Fails
        ],
        [Wait::Bounded, Wait::Unbounded]
    )]
    #[tokio::test(start_paused = true)]
    async fn every_interleaving_settles_as_the_model_predicts(
        shape: Shape,
        answer: ServerAnswer,
        deadline: Deadline,
        cancel: Cancel,
        abort: AbortScript,
        wait: Wait,
    ) {
        let case = Interleaving {
            shape,
            answer,
            deadline,
            cancel,
            abort,
            wait,
        };
        let expected = case.expected();
        let started = Instant::now();
        let starts = AbortStarts::default();
        let operation_ctx = OperationCtx::with_own_token();
        if let Some(at) = case.cancel() {
            cancel_after(&operation_ctx, secs(at));
        }
        let (abort_answer, abort_after) = case.abort_script();
        let requests: Vec<_> = case
            .requests()
            .into_iter()
            .enumerate()
            .map(|(request, answer)| {
                (
                    scripted_abort(request, abort_answer, abort_after, &starts),
                    answer,
                )
            })
            .collect();
        let request_ids: Vec<_> = requests.iter().map(|(abort, _)| abort.request_id).collect();
        let deadline = case
            .deadline()
            .map(|budget| ClientDeadline::request(secs(budget)));
        let session = Arc::new(Mutex::new(()));
        let held = Arc::clone(&session).lock_owned().await;
        let next_operation = tokio::spawn(async move {
            let _session = session.lock().await;
            Instant::now()
        });
        let body = async |report: &AbortReport| {
            report.hold_session(Some(held));
            futures::stream::iter(requests)
                .map(|(abort, (answer_at, succeeds))| {
                    report.run_request(abort, case.cleanup_wait(), deadline, async move {
                        tokio::time::sleep(secs(answer_at)).await;
                        if succeeds {
                            Ok(())
                        } else {
                            ConnectionClosedSnafu {}.fail()
                        }
                    })
                })
                .buffer_unordered(4)
                .try_collect::<Vec<()>>()
                .await
        };

        let settled = tokio::time::timeout(
            secs(3600),
            run_reporting_abort(Some(&operation_ctx), "interleaving", body),
        )
        .await;
        let returned_after = started.elapsed();
        let_detached_aborts_run().await;

        match (&expected.settled, &settled) {
            (Settled::Hangs, Err(_still_waiting)) => {}
            (Settled::Succeeded, Ok(Ok(_))) => {}
            (Settled::Failed, Ok(Err(ApiError::ConnectionClosed { .. }))) => {}
            (
                Settled::TimedOut { request, abort },
                Ok(Err(ApiError::QueryTimeout {
                    request_id,
                    abort: reported,
                    ..
                })),
            ) => {
                assert_eq!(*request_id, request_ids[*request].to_string());
                assert_eq!(reported, abort, "{case:?}");
            }
            (
                Settled::Cancelled(abort),
                Ok(Err(ApiError::Cancelled {
                    abort: reported, ..
                })),
            ) => {
                assert_eq!(reported, abort, "{case:?}");
            }
            (expected, settled) => panic!("{case:?}: expected {expected:?}, got {settled:?}"),
        }
        if let Some(returns_at) = expected.returns_at {
            assert_eq!(returned_after, secs(returns_at), "{case:?}");
        }
        let aborts: Vec<_> = started_aborts(&starts)
            .into_iter()
            .map(|(request, at)| (request, at.duration_since(started).as_secs()))
            .collect();
        assert_eq!(aborts, expected.aborts, "{case:?}");
        let released = futures::FutureExt::now_or_never(next_operation)
            .map(|entered| entered.unwrap().duration_since(started).as_secs());
        assert_eq!(
            released,
            case.session_released_at(&expected),
            "session release in {case:?}"
        );
    }

    async fn report_holding_beside_a_pending_abort(session: &Arc<Mutex<()>>) -> AbortReport {
        let report = AbortReport(std::sync::Mutex::default());
        report.hold_session(Some(Arc::clone(session).lock_owned().await));
        let abort = scripted_abort(0, Answer::Never, secs(0), &AbortStarts::default());
        drop(report.in_flight(abort, CLEANUP_WAIT));
        report
    }

    fn current_thread_runtime() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .start_paused(true)
            .build()
            .unwrap()
    }

    #[test]
    fn a_report_dropped_outside_a_runtime_releases_its_session_at_once() {
        let session = Arc::new(Mutex::new(()));
        let runtime = current_thread_runtime();
        let report = runtime.block_on(report_holding_beside_a_pending_abort(&session));

        drop(report);

        assert!(session.try_lock().is_ok());
    }

    #[test]
    fn a_session_held_for_a_pending_abort_is_released_when_its_runtime_shuts_down() {
        let session = Arc::new(Mutex::new(()));
        let runtime = current_thread_runtime();
        runtime.block_on(async { drop(report_holding_beside_a_pending_abort(&session).await) });
        assert!(
            session.try_lock().is_err(),
            "the pending abort holds the session"
        );

        drop(runtime);

        assert!(session.try_lock().is_ok());
    }

    #[tokio::test(start_paused = true)]
    async fn unbounded_abort_outlives_any_finite_timeout() {
        let waited = tokio::time::timeout(
            Duration::from_secs(3600),
            bound_abort(None, "request-id", never_answers()),
        )
        .await;

        assert!(waited.is_err(), "an unbounded abort returned on its own");
    }

    #[tokio::test(start_paused = true)]
    async fn bounded_abort_reports_timeout_at_its_bound() {
        let started = tokio::time::Instant::now();
        let outcome =
            bound_abort(Some(Duration::from_secs(30)), "request-id", never_answers()).await;

        assert_eq!(started.elapsed(), Duration::from_secs(30));
        match outcome {
            Err(ApiError::CancelTimeout {
                timeout,
                request_id,
                ..
            }) => {
                assert_eq!(timeout, Duration::from_secs(30));
                assert_eq!(request_id, "request-id");
            }
            other => panic!("expected CancelTimeout, got {other:?}"),
        }
    }

    #[test_case::test_case(Ok(AbortOutcome::Aborted), CancellationAbortResult::Aborted; "aborted")]
    #[test_case::test_case(
        Ok(AbortOutcome::NotRunning), CancellationAbortResult::NotRunning; "not_running"
    )]
    #[test_case::test_case(
        Err(ConnectionClosedSnafu {}.build()), CancellationAbortResult::NotConfirmed; "failed"
    )]
    #[tokio::test(start_paused = true)]
    async fn timeout_abort_reports_what_the_abort_achieved(
        abort: Result<AbortOutcome, ApiError>,
        expected: CancellationAbortResult,
    ) {
        let started = tokio::time::Instant::now();
        let outcome = report_abort_within(CleanupWait::default(), async move {
            tokio::time::sleep(Duration::from_secs(2)).await;
            abort
        })
        .await;

        assert_eq!(outcome, expected);
        assert_eq!(started.elapsed(), Duration::from_secs(2));
    }

    #[tokio::test(start_paused = true)]
    async fn timeout_abort_is_not_confirmed_once_the_wait_ends() {
        let started = tokio::time::Instant::now();
        let outcome = report_abort_within(
            CleanupWait::Bounded(Duration::from_secs(5)),
            never_answers(),
        )
        .await;

        assert_eq!(outcome, CancellationAbortResult::NotConfirmed);
        assert_eq!(started.elapsed(), Duration::from_secs(5));
    }

    #[tokio::test(start_paused = true)]
    async fn timeout_abort_without_a_wait_bound_waits_for_the_outcome() {
        let started = tokio::time::Instant::now();
        let outcome = report_abort_within(CleanupWait::Unbounded, async {
            tokio::time::sleep(Duration::from_secs(600)).await;
            Ok(AbortOutcome::Aborted)
        })
        .await;

        assert_eq!(outcome, CancellationAbortResult::Aborted);
        assert_eq!(started.elapsed(), Duration::from_secs(600));
    }

    #[tokio::test]
    async fn query_context_returns_transport_fields() {
        let mut conn = Connection::new();
        conn.server_url = Some("https://account.snowflakecomputing.com".to_string());
        conn.client_info = Some(crate::config::rest_parameters::test_fixtures::test_client_info());
        conn.http_client = Some(reqwest::Client::new());
        conn.retry_policy = RetryPolicy::default();
        let conn = Arc::new(Mutex::new(conn));

        let transport = query_context(&conn).await.unwrap();
        assert_eq!(
            transport.query_parameters.server_url,
            "https://account.snowflakecomputing.com"
        );
    }

    #[tokio::test]
    async fn query_context_errors_when_not_initialized() {
        let conn = Arc::new(Mutex::new(Connection::new()));

        let err = query_context(&conn).await.err().unwrap();
        assert!(
            err.to_string().contains("not initialized"),
            "unexpected: {err}"
        );
    }

    fn response_with_qcc(success: bool, database: Option<&str>) -> Response {
        let mut data = Data::default();
        data.query_context = Some(QueryContext {
            entries: Some(vec![QueryContextEntry {
                id: 7,
                timestamp: 100,
                priority: 0,
                context: Some("ctx".into()),
            }]),
        });
        data.final_database_name = database.map(str::to_string);
        Response {
            success,
            code: None,
            message: None,
            data,
        }
    }

    async fn conn_with_qcc_enabled() -> Arc<Mutex<Connection>> {
        let mut conn = Connection::new();
        conn.query_context_cache
            .init(Some(&ParamStore::new()), &WrapperPresets::default());
        Arc::new(Mutex::new(conn))
    }

    #[tokio::test]
    async fn update_caches_writes_qcc_on_failed_response() {
        let conn = conn_with_qcc_enabled().await;
        let response = response_with_qcc(false, Some("should_not_apply"));

        update_caches(&conn, "SELECT 1", &response).await;

        let conn = conn.lock().await;
        let snap = conn.query_context_cache.get_query_context_snapshot().await;
        let entries = snap.entries.expect("QCC entries on a failed envelope");
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].id, 7);
        assert!(
            conn.final_session_names.read().unwrap().database.is_none(),
            "failed response must not write session names"
        );
    }

    #[tokio::test]
    async fn update_caches_writes_qcc_and_session_names_on_success() {
        let conn = conn_with_qcc_enabled().await;
        let response = response_with_qcc(true, Some("applied_db"));

        update_caches(&conn, "SELECT 1", &response).await;

        let conn = conn.lock().await;
        let snap = conn.query_context_cache.get_query_context_snapshot().await;
        assert_eq!(snap.entries.as_ref().map(|e| e[0].id), Some(7));
        assert_eq!(
            conn.final_session_names.read().unwrap().database.as_deref(),
            Some("applied_db")
        );
    }
}
