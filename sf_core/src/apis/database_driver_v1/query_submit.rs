use futures::FutureExt as _;
use futures::future::{BoxFuture, Shared};
use snafu::{OptionExt, ResultExt};
use std::future::Future;
use std::sync::{Arc, OnceLock, atomic::Ordering};
use std::time::Duration;

use crate::rest::snowflake::async_exec::{
    INLINE_SHORT_POLL_DELAYS, next_poll_delay_ms, poll_detached_once,
};
use tokio::sync::Mutex;
use tokio::time::Instant;

use super::connection::{CloseState, Connection, FinalSessionNames};
use super::error::*;
use super::session_refresh::{with_session_refresh, with_valid_session};
use crate::apis::operation_ctx::{CleanupScope, OperationCtx, run_opt};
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
    },
    Request(Option<Duration>),
}

/// Slot the abort-cleanup writes so `Cancelled` can carry the acknowledgement,
/// and where a fired client deadline is recorded so a later cancellation still
/// reports it. The cleanup is spawned by `OperationCtx::with_cleanup` and
/// outlives the execute future, so its return value is unreadable.
/// `std::sync::Mutex` because the read must not `.await`.
#[derive(Clone, Debug, Default)]
pub(super) struct AbortReport(Arc<std::sync::Mutex<Aborts>>);

#[derive(Debug, Default)]
struct Aborts {
    on_cancel: Vec<(uuid::Uuid, CancellationAbortResult)>,
    timed_out: Option<(TimedOut, CancellationAbortResult)>,
}

/// A client-side deadline that fired for `request_id`.
#[derive(Clone, Copy, Debug)]
pub(super) struct TimedOut {
    pub(super) budget: Duration,
    pub(super) statement_timeout: Option<Duration>,
    pub(super) request_id: uuid::Uuid,
}

impl TimedOut {
    fn error(self, abort: CancellationAbortResult) -> ApiError {
        QueryTimeoutSnafu {
            budget: self.budget,
            statement_timeout: self.statement_timeout,
            request_id: self.request_id,
            abort,
        }
        .build()
    }
}

/// One in-flight abort inside an [`AbortReport`]. Replacing this slot leaves
/// every sibling abort's outcome intact.
struct AbortSlot {
    report: AbortReport,
    index: usize,
}

impl AbortReport {
    /// Record that an abort has been issued and is not yet confirmed.
    ///
    /// Called from the cleanup task, not when the cleanup is armed: a query
    /// that finishes disarms its cleanup, and that must stay "no abort was
    /// issued".
    fn begin(&self, request_id: uuid::Uuid) -> AbortSlot {
        let mut aborts = self.0.lock_recover();
        let index = aborts.on_cancel.len();
        aborts
            .on_cancel
            .push((request_id, CancellationAbortResult::NotConfirmed));
        AbortSlot {
            report: self.clone(),
            index,
        }
    }

    /// Record that a client deadline fired. The first request to time out is
    /// the one reported.
    fn record_timeout(&self, timed_out: TimedOut) {
        self.0
            .lock_recover()
            .timed_out
            .get_or_insert((timed_out, CancellationAbortResult::NotConfirmed));
    }

    /// Record what the timeout's own wait saw of `request_id`'s abort. A
    /// buffered timeout error disarms the request's cancel cleanup, so a later
    /// cancellation finds no cleanup record for it.
    fn record_timeout_abort(&self, request_id: uuid::Uuid, outcome: CancellationAbortResult) {
        if let Some((timed_out, recorded)) = self.0.lock_recover().timed_out.as_mut()
            && timed_out.request_id == request_id
        {
            *recorded = outcome;
        }
    }

    /// Attach the combined abort outcome to a `Cancelled` error; leave every
    /// other error as-is. Several aborts (a metadata call with concurrent
    /// `SHOW`s) collapse to one acknowledgement: all aborted, all not running,
    /// or not confirmed when the results disagree or any of them is unknown.
    ///
    /// A cancellation that arrives once a client deadline has fired reports
    /// that deadline's `QueryTimeout` instead. Its outcome is the confirmed
    /// one that either the cancel cleanup or the timeout's own wait recorded
    /// for that request's abort, or not confirmed if neither saw it answer.
    pub(super) fn attach(&self, error: ApiError) -> ApiError {
        match error {
            ApiError::Cancelled { location, .. } => {
                let aborts = self.0.lock_recover();
                match aborts.timed_out {
                    Some((timed_out, waited)) => timed_out.error(
                        aborts
                            .on_cancel
                            .iter()
                            .filter(|(request_id, _)| *request_id == timed_out.request_id)
                            .map(|(_, outcome)| *outcome)
                            .chain([waited])
                            .find(|outcome| *outcome != CancellationAbortResult::NotConfirmed)
                            .unwrap_or(CancellationAbortResult::NotConfirmed),
                    ),
                    None => ApiError::Cancelled {
                        abort: aborts.outcome(),
                        location,
                    },
                }
            }
            other => other,
        }
    }
}

impl Aborts {
    fn outcome(&self) -> Option<CancellationAbortResult> {
        let slots = &self.on_cancel;
        if slots.is_empty() {
            return None;
        }
        if slots
            .iter()
            .all(|(_, outcome)| *outcome == CancellationAbortResult::Aborted)
        {
            return Some(CancellationAbortResult::Aborted);
        }
        if slots
            .iter()
            .all(|(_, outcome)| *outcome == CancellationAbortResult::NotRunning)
        {
            return Some(CancellationAbortResult::NotRunning);
        }
        Some(CancellationAbortResult::NotConfirmed)
    }
}

impl AbortSlot {
    fn set(&self, outcome: CancellationAbortResult) {
        let mut aborts = self.report.0.lock_recover();
        if let Some((_, slot)) = aborts.on_cancel.get_mut(self.index) {
            *slot = outcome;
        }
    }
}

/// Run a query-submitting operation under `operation_ctx`, attaching to a
/// resulting cancellation whatever its abort-cleanup reported.
///
/// `OperationCtx::run` awaits registered cleanup before reporting, so in the
/// healthy case the report is already final by the time this reads it.
pub(super) async fn run_reporting_abort<T, F>(
    operation_ctx: Option<&OperationCtx>,
    method: &str,
    report: &AbortReport,
    fut: F,
) -> Result<T, ApiError>
where
    F: Future<Output = Result<T, ApiError>>,
{
    run_opt(operation_ctx, method, fut)
        .await
        .map_err(|error| report.attach(error))
}

/// The server-side abort of one request. It is started at most once, by
/// whichever of the request's cancel cleanup and its client-side timeout comes
/// first, and both await that same abort. Owns its inputs because the cleanup
/// task outlives the future that arms it.
#[derive(Clone)]
pub(super) struct RequestAbort {
    conn_arc: Arc<Mutex<Connection>>,
    request_id: uuid::Uuid,
    sql: String,
    what: &'static str,
    started: Arc<OnceLock<SharedAbort>>,
}

impl RequestAbort {
    pub(super) fn new(
        conn_arc: Arc<Mutex<Connection>>,
        request_id: uuid::Uuid,
        sql: String,
        what: &'static str,
    ) -> Self {
        Self {
            conn_arc,
            request_id,
            sql,
            what,
            started: Arc::default(),
        }
    }

    fn start(&self, trigger: &'static str) -> SharedAbort {
        self.started
            .get_or_init(|| {
                let conn_arc = self.conn_arc.clone();
                let request_id = self.request_id.to_string();
                let sql = self.sql.clone();
                let what = self.what;
                spawn_abort(async move {
                    let outcome = abort_query_by_request_id(&conn_arc, request_id, sql).await;
                    match &outcome {
                        Ok(outcome) => tracing::debug!(?outcome, "aborted {what} after {trigger}"),
                        Err(error) => {
                            tracing::warn!(%error, "failed to abort {what} after {trigger}")
                        }
                    }
                    outcome
                })
            })
            .clone()
    }

    /// Cleanup to arm for this request: on cancellation it awaits this abort,
    /// starting it unless the client-side timeout already did, and records the
    /// outcome in `report`.
    pub(super) fn on_cancel(
        &self,
        report: &AbortReport,
    ) -> impl Future<Output = ()> + Send + 'static {
        let abort = self.clone();
        let report = report.clone();
        async move {
            let slot = report.begin(abort.request_id);
            slot.set(abort.start("cancellation").await);
        }
    }
}

fn abort_result(outcome: AbortOutcome) -> CancellationAbortResult {
    match outcome {
        AbortOutcome::Aborted => CancellationAbortResult::Aborted,
        AbortOutcome::NotRunning => CancellationAbortResult::NotRunning,
    }
}

/// Submit `query_input` with session refresh. Cancellation and client-side
/// timeout abort the query server-side. `cancellation` is `None` when the
/// caller cannot be cancelled. `request_id` is minted by the caller so submit
/// and abort share one identity. The client deadline spans submission,
/// result polling, and session refresh.
pub(super) async fn submit_query(
    cancellation: Option<(&OperationCtx, &AbortReport)>,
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
    let (budget, statement_timeout, retry_polls_until_stopped) = match deadline {
        SubmitDeadline::Statement {
            query_timeout,
            statement_timeout,
        } => {
            if let Some(timeout) = statement_timeout
                && query_timeout.is_none_or(|deadline| timeout + STATEMENT_TIMEOUT_GRACE < deadline)
            {
                (Some(timeout + STATEMENT_TIMEOUT_GRACE), Some(timeout), true)
            } else {
                (
                    query_timeout,
                    None,
                    query_timeout.is_some() || cancellation.is_some(),
                )
            }
        }
        SubmitDeadline::Request(budget) => (budget, None, false),
    };

    let operation_ctx = cancellation.map(|(operation_ctx, _)| operation_ctx);
    let cancellation = cancellation.map(|(operation_ctx, report)| {
        (
            operation_ctx.bind_cleanup_scope(transport.cleanup_wait),
            report,
        )
    });
    let submit = Box::pin(async {
        let attempt = post_then_poll(
            conn_arc,
            transport,
            query_input,
            execution_mode,
            request_id,
            retry_polls_until_stopped,
            operation_ctx,
        );
        let Some((budget, expires)) =
            budget.and_then(|budget| Some((budget, Instant::now().checked_add(budget)?)))
        else {
            return attempt.await;
        };
        match tokio::time::timeout_at(expires, attempt).await {
            Ok(result) => result,
            Err(_elapsed) => Err(abort_after_timeout(
                cancellation,
                &abort,
                wait_until(expires, transport.cleanup_wait),
                TimedOut {
                    budget,
                    statement_timeout,
                    request_id,
                },
            )
            .await),
        }
    });

    match cancellation {
        // Armed here so a cancel during bind-stage upload issues no abort.
        Some((scope, report)) => scope.with_cleanup(abort.on_cancel(report), submit).await,
        None => submit.await,
    }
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

/// Abort the request whose client-side deadline fired and build its
/// `QueryTimeout`, waiting for the abort until `cutoff` (the deadline plus
/// `cleanup_wait`, `None` for no bound) as a cancelled caller does. The abort
/// keeps running detached past `cutoff`.
///
/// Callers run this with the request's [`RequestAbort::on_cancel`] cleanup
/// still armed. A cancel during the wait fires that cleanup, which awaits this
/// same abort, so the request is aborted once; `report` turns the resulting
/// `Cancelled` back into this timeout, and the scope's cleanup wait is capped
/// at `cutoff` so that a sibling abort started by the cancel cannot hold the
/// caller past it.
pub(super) async fn abort_after_timeout(
    cancellation: Option<(&CleanupScope, &AbortReport)>,
    abort: &RequestAbort,
    cutoff: Option<Instant>,
    timed_out: TimedOut,
) -> ApiError {
    if let Some((scope, report)) = cancellation {
        report.record_timeout(timed_out);
        if let Some(cutoff) = cutoff {
            scope.cap_cleanup_wait(cutoff);
        }
    }
    let outcome = abort_outcome_by(cutoff, abort.start("client-side timeout")).await;
    if let Some((_, report)) = cancellation {
        report.record_timeout_abort(timed_out.request_id, outcome);
    }
    timed_out.error(outcome)
}

type SharedAbort = Shared<BoxFuture<'static, CancellationAbortResult>>;

fn spawn_abort<F>(abort: F) -> SharedAbort
where
    F: Future<Output = Result<AbortOutcome, ApiError>> + Send + 'static,
{
    tokio::spawn(abort)
        .map(|finished| match finished {
            Ok(Ok(outcome)) => abort_result(outcome),
            Ok(Err(_)) | Err(_) => CancellationAbortResult::NotConfirmed,
        })
        .boxed()
        .shared()
}

/// When a `wait` that starts at `from` ends. `None` waits without a bound,
/// including a bound past what `Instant` holds.
pub(super) fn wait_until(from: Instant, wait: CleanupWait) -> Option<Instant> {
    match wait {
        CleanupWait::Bounded(wait) => from.checked_add(wait),
        CleanupWait::Unbounded => None,
    }
}

async fn abort_outcome_by(until: Option<Instant>, abort: SharedAbort) -> CancellationAbortResult {
    match until {
        Some(until) => tokio::time::timeout_at(until, abort)
            .await
            .unwrap_or(CancellationAbortResult::NotConfirmed),
        None => abort.await,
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

    fn never_answers() -> impl Future<Output = Result<AbortOutcome, ApiError>> {
        std::future::pending()
    }

    async fn report_abort_within<F>(wait: CleanupWait, abort: F) -> CancellationAbortResult
    where
        F: Future<Output = Result<AbortOutcome, ApiError>> + Send + 'static,
    {
        abort_outcome_by(wait_until(Instant::now(), wait), spawn_abort(abort)).await
    }

    fn timed_out(request_id: uuid::Uuid) -> TimedOut {
        TimedOut {
            budget: Duration::from_secs(8),
            statement_timeout: None,
            request_id,
        }
    }

    fn cancelled() -> ApiError {
        ApiError::Cancelled {
            abort: None,
            location: snafu::location!(),
        }
    }

    #[test]
    fn a_cancellation_after_a_client_deadline_reports_the_first_timeout() {
        let report = AbortReport::default();
        let first = uuid::Uuid::new_v4();
        let second = uuid::Uuid::new_v4();
        report.record_timeout(timed_out(first));
        report
            .begin(second)
            .set(CancellationAbortResult::NotRunning);
        report.record_timeout(timed_out(second));
        report.begin(first).set(CancellationAbortResult::Aborted);

        match report.attach(cancelled()) {
            ApiError::QueryTimeout {
                budget,
                request_id,
                abort,
                ..
            } => {
                assert_eq!(budget, Duration::from_secs(8));
                assert_eq!(request_id, first.to_string());
                assert_eq!(abort, CancellationAbortResult::Aborted);
            }
            other => panic!("expected QueryTimeout, got {other:?}"),
        }
    }

    #[test]
    fn a_cancellation_after_a_client_deadline_without_an_abort_record_is_not_confirmed() {
        let report = AbortReport::default();
        report.record_timeout(timed_out(uuid::Uuid::new_v4()));
        report
            .begin(uuid::Uuid::new_v4())
            .set(CancellationAbortResult::Aborted);

        match report.attach(cancelled()) {
            ApiError::QueryTimeout { abort, .. } => {
                assert_eq!(abort, CancellationAbortResult::NotConfirmed);
            }
            other => panic!("expected QueryTimeout, got {other:?}"),
        }
    }

    #[test]
    fn a_cancellation_after_a_client_deadline_reports_the_abort_outcome_its_own_wait_saw() {
        let report = AbortReport::default();
        let timed_out_request = uuid::Uuid::new_v4();
        report.record_timeout(timed_out(timed_out_request));
        report.record_timeout_abort(timed_out_request, CancellationAbortResult::Aborted);
        report
            .begin(uuid::Uuid::new_v4())
            .set(CancellationAbortResult::NotConfirmed);

        match report.attach(cancelled()) {
            ApiError::QueryTimeout {
                request_id, abort, ..
            } => {
                assert_eq!(request_id, timed_out_request.to_string());
                assert_eq!(abort, CancellationAbortResult::Aborted);
            }
            other => panic!("expected QueryTimeout, got {other:?}"),
        }
    }

    #[test]
    fn a_later_timeout_wait_does_not_replace_the_first_timeouts_abort_outcome() {
        let report = AbortReport::default();
        let first = uuid::Uuid::new_v4();
        let second = uuid::Uuid::new_v4();
        report.record_timeout(timed_out(first));
        report.record_timeout_abort(first, CancellationAbortResult::NotRunning);
        report.record_timeout(timed_out(second));
        report.record_timeout_abort(second, CancellationAbortResult::Aborted);

        match report.attach(cancelled()) {
            ApiError::QueryTimeout {
                request_id, abort, ..
            } => {
                assert_eq!(request_id, first.to_string());
                assert_eq!(abort, CancellationAbortResult::NotRunning);
            }
            other => panic!("expected QueryTimeout, got {other:?}"),
        }
    }

    #[test]
    fn a_cancellation_without_a_client_deadline_stays_cancelled() {
        let report = AbortReport::default();
        report
            .begin(uuid::Uuid::new_v4())
            .set(CancellationAbortResult::Aborted);

        match report.attach(cancelled()) {
            ApiError::Cancelled { abort, .. } => {
                assert_eq!(abort, Some(CancellationAbortResult::Aborted));
            }
            other => panic!("expected Cancelled, got {other:?}"),
        }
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
