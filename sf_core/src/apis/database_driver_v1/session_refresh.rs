use snafu::{IntoError, OptionExt, ResultExt};
use std::future::Future;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU64, Ordering};
use tokio::sync::{Mutex, RwLock, RwLockWriteGuard};

use super::connection::{CloseState, Connection};
use super::error::*;
use super::session::Session;
use crate::rest::snowflake::{self, RestError, SessionTokens};
use crate::sensitive::SensitiveString;

#[derive(Default)]
pub struct SessionRenewal {
    pub(crate) is_master_token_expired: AtomicBool,
    pub(crate) session_terminated: AtomicBool,
    /// `0` when no refusal is recorded.
    terminal_renewal_code: AtomicI32,
    completed_renewals: AtomicU64,
    /// Serializes `POST /session/token-request` renewals across network I/O and
    /// lets query paths wait for an in-flight renewal, separate from the short
    /// synchronous lock on `Session::tokens()`.
    renew_lock: RwLock<()>,
}

impl SessionRenewal {
    pub fn new() -> Self {
        Self::default()
    }
}

/// This function:
/// 1. Reads the session token (allows concurrent readers)
/// 2. Runs the provided function with that token
/// 3. On SessionExpired error, acquires write lock, refreshes, and retries
pub async fn with_valid_session<F, Fut, T>(
    conn: &Arc<Mutex<Connection>>,
    f: F,
) -> Result<T, ApiError>
where
    F: Fn(SensitiveString) -> Fut,
    Fut: Future<Output = Result<T, RestError>>,
{
    let mut refresh_ctx = RefreshContext::from_arc(conn).await?;
    refresh_ctx.execute_with_refresh(f).await
}

/// Run `submit` against the connection's session token, refreshing the session
/// and retrying whenever the attempt fails with an expired token.
///
/// Sibling of [`with_valid_session`], which runs the same shape through
/// `RefreshContext`'s `Refresher` impl. The two differ in what they surface for a
/// non-renewable master token: this one reports
/// [`ApiError::MasterTokenTerminal`] carrying the GS code, that one propagates the
/// attempt's own [`ApiError::Query`]. The query-submitting paths use this one.
pub(super) async fn with_session_refresh<F, Fut, T>(
    conn: &Arc<Mutex<Connection>>,
    submit: F,
) -> Result<T, ApiError>
where
    F: Fn(SensitiveString) -> Fut,
    Fut: Future<Output = Result<T, RestError>>,
{
    let mut refresh_ctx = RefreshContext::from_arc(conn).await?;
    let mut last_error = None;
    loop {
        let session_token = refresh_ctx.refresh_token(last_error).await?;
        match submit(session_token).await {
            Ok(value) => {
                refresh_ctx.reset_refresh_budget();
                return Ok(value);
            }
            Err(error) => last_error = Some(error),
        }
    }
}

fn warn_session_expired_not_refreshed(error: &RestError) {
    if matches!(error, RestError::SessionExpired { .. }) {
        tracing::warn!("Session expired again right after a refresh, not refreshing");
    }
}

/// Context for automatic session token refresh.
///
/// Instead of a higher-order function pattern, `RefreshContext` gives callers
/// a loop-based API:
///
/// ```ignore
/// let mut refresh_ctx = RefreshContext::new(&conn)?;
/// let mut last_error: Option<RestError> = None;
/// loop {
///     let token = refresh_ctx.refresh_token(last_error).await?;
///     match do_something(token).await {
///         Ok(result) => return Ok(result),
///         Err(e) => last_error = Some(e),
///     }
/// }
/// ```
///
/// On first call (`last_error = None`), reads the session token (concurrent readers allowed).
/// On subsequent calls with a `SessionExpired` error, acquires write lock and refreshes.
/// On non-SessionExpired errors, propagates the error immediately.
/// One refresh is allowed per failure streak: a `SessionExpired` that follows a
/// refresh is propagated until a call succeeds with the refreshed token
/// ([`RefreshContext::reset_refresh_budget`]). Tracks the state of the refresh lifecycle.
enum RefreshState {
    /// No token has been read yet.
    Initial,
    /// The token last handed out. `can_refresh` is whether this streak still
    /// has a refresh left.
    CurrentToken {
        token: SensitiveString,
        can_refresh: bool,
    },
}

pub struct RefreshContext {
    session: Arc<dyn Session>,
    state: RefreshState,
    renewal: Arc<SessionRenewal>,
    skip_session_refresh: bool,
}

fn renewal_failure(err: RestError) -> ApiError {
    match err {
        RestError::MasterTokenTerminal { code, .. } => MasterTokenTerminalSnafu {
            master_token_gs_code: Some(code),
        }
        .build(),
        other => SessionRefreshSnafu.into_error(other),
    }
}

impl RefreshContext {
    /// Create a `RefreshContext` for a query operation.
    ///
    /// Rejects context creation if the connection is already closed, preventing
    /// in-flight queries from performing token refreshes after `close()` is called.
    /// This is safe because the query's early close-state check already rejected
    /// the operation; this provides a second gate for races between that check and
    /// the token refresh setup.
    pub async fn from_arc(conn: &Arc<Mutex<Connection>>) -> Result<Self, ApiError> {
        let guard = conn.lock().await;
        // `Closing` counts as closed here: a token refresh must not race a logout
        // that is already in flight.
        if guard.close_state.load(Ordering::SeqCst) != CloseState::Open {
            return ConnectionClosedSnafu {}.fail();
        }
        Self::new(&guard)
    }

    /// Create a `RefreshContext` from individual components (no `Connection` needed).
    ///
    /// `renewal` is the owning connection's shared state, so a master-token expiry
    /// detected here (for example on the background heartbeat path) is observable
    /// via `Connection::is_expired`.
    pub(crate) fn from_parts(session: Arc<dyn Session>, renewal: Arc<SessionRenewal>) -> Self {
        Self {
            session,
            state: RefreshState::Initial,
            renewal,
            skip_session_refresh: false,
        }
    }

    /// Create a new `RefreshContext` by extracting connection info.
    ///
    /// Does **not** check the close state. Use `from_arc` for query paths (which
    /// must reject creation on a closed connection). The logout path calls
    /// `new` directly because logout itself runs while the state is `Closing`.
    pub fn new(conn: &Connection) -> Result<Self, ApiError> {
        Ok(Self {
            session: conn.session()?,
            state: RefreshState::Initial,
            renewal: conn.renewal.clone(),
            skip_session_refresh: conn.external_session_id.is_some(),
        })
    }

    async fn renew_session_tokens(
        &self,
        tokens: &SessionTokens,
    ) -> Result<snowflake::RenewedSession, RestError> {
        self.session.renew(tokens).await
    }

    fn read_tokens(&self) -> Result<SessionTokens, ApiError> {
        self.session
            .tokens()
            .read()
            .clone()
            .context(ConnectionNotInitializedSnafu)
    }

    /// Returns the current session token after waiting for any in-flight
    /// renewal to finish. Query paths use this so they pick up the renewed
    /// token instead of racing with an expired one; snapshot readers read
    /// `session.tokens()` directly without waiting.
    async fn await_session_token(&self) -> Result<SensitiveString, ApiError> {
        let _renewing = self.renewal.renew_lock.read().await;
        self.session
            .tokens()
            .read()
            .as_ref()
            .map(|t| t.session_token.clone())
            .context(ConnectionNotInitializedSnafu)
    }

    /// Renews the session while holding `renew_lock` and stores the renewed
    /// tokens unless the session has been cleared in the meantime. A failure
    /// that ends renewal for good is recorded on the connection, so later
    /// renewals are refused.
    async fn renew_locked(
        &self,
        _renew_guard: &RwLockWriteGuard<'_, ()>,
        tokens: &SessionTokens,
    ) -> Result<snowflake::RenewedSession, ApiError> {
        self.refused_renewal()?;

        let renewed = match self.renew_session_tokens(tokens).await {
            Ok(renewed) => renewed,
            Err(err) => {
                self.record_failed_renewal(&err);
                return Err(renewal_failure(err));
            }
        };
        let mut stored = self.session.tokens().write();
        if stored.is_some() {
            *stored = Some(renewed.tokens.clone());
        }
        drop(stored);
        self.renewal
            .completed_renewals
            .fetch_add(1, Ordering::SeqCst);
        Ok(renewed)
    }

    /// Fails without a server round-trip when the locally tracked master-token
    /// deadline has passed, so there is no GS code to carry.
    fn refuse_predicted_master_expiry(
        &self,
        tokens: Option<&SessionTokens>,
    ) -> Result<(), ApiError> {
        if tokens.is_some_and(SessionTokens::is_master_expired) {
            tracing::error!("Master token expired, full re-authentication required");
            self.renewal
                .is_master_token_expired
                .store(true, Ordering::SeqCst);
            return MasterTokenTerminalSnafu {
                master_token_gs_code: None,
            }
            .fail();
        }
        Ok(())
    }

    /// Renews the session whether or not the current session token has expired,
    /// and stores the renewed tokens on the connection. When another renewal
    /// completes while this call waits for the renewal lock, this returns those
    /// tokens instead of renewing again, with no session validity.
    pub(crate) async fn renew_session(&self) -> Result<snowflake::RenewedSession, ApiError> {
        if self.skip_session_refresh {
            return Err(RestError::MissingMasterToken {
                operation: "session refresh",
                location: snafu::Location::default(),
            })
            .context(SessionRefreshSnafu);
        }
        let renewals_before = self.renewal.completed_renewals.load(Ordering::SeqCst);
        let renew_guard = self.renewal.renew_lock.write().await;
        let current = self.read_tokens()?;
        if self.renewal.completed_renewals.load(Ordering::SeqCst) != renewals_before {
            tracing::debug!("Session already renewed by another request");
            return Ok(snowflake::RenewedSession {
                tokens: current,
                session_validity: None,
            });
        }
        self.renew_locked(&renew_guard, &current).await
    }

    /// The session this context refreshes.
    pub(super) fn session(&self) -> &Arc<dyn Session> {
        &self.session
    }

    /// Records a server answer that takes the session away, and reports whether it did.
    pub(super) fn record_session_gone(&self, err: &RestError) -> bool {
        if !snowflake::reports_session_gone(err) {
            return false;
        }
        tracing::error!("Server reported the session no longer exists");
        self.note_terminal_renewal(err);
        self.renewal
            .session_terminated
            .store(true, Ordering::SeqCst);
        true
    }

    fn record_failed_renewal(&self, err: &RestError) {
        match err {
            RestError::MasterTokenTerminal { .. } => {
                tracing::error!(
                    "Server reported master token can never be renewed during refresh, full re-authentication required"
                );
                self.note_terminal_renewal(err);
                self.renewal
                    .is_master_token_expired
                    .store(true, Ordering::SeqCst);
            }
            RestError::SessionRefreshFailed { code, .. }
                if snowflake::is_unrecoverable_session(*code) =>
            {
                tracing::error!(code, "Server refused the session renewal");
                self.note_terminal_renewal(err);
                self.renewal
                    .session_terminated
                    .store(true, Ordering::SeqCst);
            }
            _ => {}
        }
    }

    fn note_terminal_renewal(&self, err: &RestError) {
        let code = match err {
            RestError::MasterTokenTerminal { code, .. }
            | RestError::SessionRefreshFailed { code, .. }
            | RestError::Heartbeat { code, .. } => Some(*code),
            RestError::QueryFailed { code, .. } => *code,
            _ => None,
        };
        if let Some(code) = code {
            let _ = self.renewal.terminal_renewal_code.compare_exchange(
                0,
                code,
                Ordering::SeqCst,
                Ordering::SeqCst,
            );
        }
    }

    fn refused_renewal(&self) -> Result<(), ApiError> {
        if self.renewal.is_master_token_expired.load(Ordering::SeqCst) {
            let code = self.renewal.terminal_renewal_code.load(Ordering::SeqCst);
            return MasterTokenTerminalSnafu {
                master_token_gs_code: (code != 0).then_some(code),
            }
            .fail();
        }
        if self.renewal.session_terminated.load(Ordering::SeqCst) {
            let stored = self.renewal.terminal_renewal_code.load(Ordering::SeqCst);
            let code = if stored != 0 {
                stored
            } else {
                snowflake::SESSION_GONE
            };
            return Err(RestError::SessionRefreshFailed {
                message: "Session renewal was already refused.".to_string(),
                code,
                location: snafu::Location::default(),
            })
            .context(SessionRefreshSnafu);
        }
        Ok(())
    }

    /// Ends the refresh streak after a call succeeded with the current token, so
    /// a later `SessionExpired` is refreshed again. Does nothing when no refresh
    /// has happened.
    pub(super) fn reset_refresh_budget(&mut self) {
        if let RefreshState::CurrentToken { can_refresh, .. } = &mut self.state {
            *can_refresh = true;
        }
    }

    /// Get a valid session token, optionally refreshing if the previous call failed.
    ///
    /// - `last_error = None`: reads the current session token.
    /// - `last_error = Some(SessionExpired)`: refreshes the session and returns a new token.
    /// - `last_error = Some(other)`: propagates the error immediately.
    ///
    /// One refresh is allowed per failure streak. If the refreshed token also triggers
    /// SessionExpired before any call succeeded with it, the error is propagated.
    pub async fn refresh_token(
        &mut self,
        last_error: Option<RestError>,
    ) -> Result<SensitiveString, ApiError> {
        if let Some(err) = last_error.as_ref() {
            self.record_session_gone(err);
        }
        match &self.state {
            // No token issued yet - read the current session token
            RefreshState::Initial => {
                let token = self.await_session_token().await?;
                self.state = RefreshState::CurrentToken {
                    token: token.clone(),
                    can_refresh: true,
                };
                Ok(token)
            }

            RefreshState::CurrentToken {
                token: failed_token,
                can_refresh: true,
            } => match last_error {
                // Server returned GS 390113/390114/390115 — master token can
                // never be renewed; mark expired immediately so the connection's
                // `is_master_token_expired` flag is visible to external observers
                // before the error propagates.
                Some(err @ RestError::MasterTokenTerminal { code, .. }) => {
                    tracing::error!(
                        code,
                        "Server reported master token can never be renewed, full re-authentication required"
                    );
                    self.note_terminal_renewal(&err);
                    self.renewal
                        .is_master_token_expired
                        .store(true, Ordering::SeqCst);
                    MasterTokenTerminalSnafu {
                        master_token_gs_code: Some(code),
                    }
                    .fail()
                }
                Some(err @ RestError::SessionExpired { .. }) => {
                    if self.skip_session_refresh {
                        return Err(err).context(QuerySnafu);
                    }
                    tracing::info!("Session expired, attempting refresh");
                    let failed_token = failed_token.clone();

                    let renew_guard = self.renewal.renew_lock.write().await;
                    let current = self.read_tokens()?;

                    if current.session_token.reveal() != failed_token.reveal() {
                        tracing::debug!("Session already refreshed by another request");
                        let token = current.session_token;
                        self.state = RefreshState::CurrentToken {
                            token: token.clone(),
                            can_refresh: false,
                        };
                        return Ok(token);
                    }

                    self.refuse_predicted_master_expiry(Some(&current))?;
                    let new_session_token = self
                        .renew_locked(&renew_guard, &current)
                        .await?
                        .tokens
                        .session_token;
                    drop(renew_guard);
                    self.state = RefreshState::CurrentToken {
                        token: new_session_token.clone(),
                        can_refresh: false,
                    };

                    tracing::info!("Session refreshed, retrying operation");

                    Ok(new_session_token)
                }
                Some(other) => Err(other).context(QuerySnafu),
                None => {
                    let token = self.await_session_token().await?;
                    self.state = RefreshState::CurrentToken {
                        token: token.clone(),
                        can_refresh: true,
                    };
                    Ok(token)
                }
            },

            RefreshState::CurrentToken {
                can_refresh: false, ..
            } => match last_error {
                Some(err) => {
                    warn_session_expired_not_refreshed(&err);
                    Err(err).context(QuerySnafu)
                }
                None => InvalidRefreshStateSnafu {
                    message: "refresh_token called with None after this streak's refresh was spent"
                        .to_string(),
                }
                .fail(),
            },
        }
    }

    /// Execute an async operation with automatic token refresh on session expiry.
    ///
    /// On `SessionExpired`, refreshes the session token via master token and
    /// retries. A successful call starts a new refresh streak, so a later
    /// expiry is refreshed again. Implemented on top of the generic
    /// [`refresh::execute_with_refresh`](crate::refresh::execute_with_refresh)
    /// helper. Named to parallel
    /// [`execute_with_retry`](crate::http::retry::execute_with_retry).
    pub async fn execute_with_refresh<F, Fut, T>(&mut self, f: F) -> Result<T, ApiError>
    where
        F: Fn(SensitiveString) -> Fut,
        Fut: Future<Output = Result<T, RestError>>,
    {
        crate::refresh::execute_with_refresh(self, |token| {
            let fut = f(token);
            async move { fut.await.context(QuerySnafu) }
        })
        .await
    }
}

impl crate::refresh::Refresher<SensitiveString, ApiError> for RefreshContext {
    fn current(&mut self) -> crate::refresh::RefreshFuture<'_, Result<SensitiveString, ApiError>> {
        Box::pin(async move {
            let token = self.await_session_token().await?;
            // Stamp the token into the state machine on every read outside a
            // refresh streak so that `refresh()` can detect — by comparing
            // this token against the cache after acquiring the write lock —
            // whether another request already rotated while we were waiting.
            if !matches!(
                self.state,
                RefreshState::CurrentToken {
                    can_refresh: false,
                    ..
                }
            ) {
                self.state = RefreshState::CurrentToken {
                    token: token.clone(),
                    can_refresh: true,
                };
            }
            Ok(token)
        })
    }

    /// Whether `err` warrants a session refresh. Note the deliberate
    /// side-effect: for a non-renewable master-token terminal
    /// (GS 390113/390114/390115) this sets `is_master_token_expired` here
    /// (before declining to refresh), because `refresh()` is never reached
    /// for that error.
    fn should_refresh(&self, err: &ApiError) -> bool {
        let ApiError::Query { source, .. } = err else {
            return false;
        };
        // GS 390113/390114/390115: master token can never be renewed — mark
        // connection as expired and do NOT attempt a refresh.
        if matches!(source.as_ref(), RestError::MasterTokenTerminal { .. }) {
            tracing::error!(
                "Server reported master token can never be renewed, full re-authentication required"
            );
            self.note_terminal_renewal(source.as_ref());
            self.renewal
                .is_master_token_expired
                .store(true, Ordering::SeqCst);
            return false;
        }
        if self.record_session_gone(source.as_ref()) {
            return false;
        }
        matches!(source.as_ref(), RestError::SessionExpired { .. }) && !self.skip_session_refresh
    }

    fn refresh(&mut self) -> crate::refresh::RefreshFuture<'_, Result<bool, ApiError>> {
        Box::pin(async move {
            // One refresh per failure streak: the first refresh call does
            // the work, later calls return Ok(false) so the generic helper
            // propagates the original error until `note_success` starts a
            // new streak. `Initial` is
            // unreachable in practice — `execute_with_refresh` always
            // calls `current()` first, which transitions Initial →
            // CurrentToken { can_refresh: true } — but we keep a safe fallback rather than
            // panicking on a misuse from a future caller.
            let failed_token = match &self.state {
                RefreshState::CurrentToken {
                    token,
                    can_refresh: true,
                } => token.clone(),
                RefreshState::CurrentToken {
                    can_refresh: false, ..
                } => {
                    tracing::warn!("Session expired again right after a refresh, not refreshing");
                    return Ok(false);
                }
                RefreshState::Initial => {
                    debug_assert!(
                        false,
                        "RefreshContext::refresh() called before current(); \
                         execute_with_refresh always calls current() first"
                    );
                    return Ok(false);
                }
            };

            let renew_guard = self.renewal.renew_lock.write().await;
            let current = self.read_tokens()?;

            if current.session_token.reveal() != failed_token.reveal() {
                tracing::debug!("Session already refreshed by another request");
                self.state = RefreshState::CurrentToken {
                    token: current.session_token,
                    can_refresh: false,
                };
                return Ok(true);
            }

            self.refuse_predicted_master_expiry(Some(&current))?;
            tracing::info!("Session expired, attempting refresh");
            let new_session_token = self
                .renew_locked(&renew_guard, &current)
                .await?
                .tokens
                .session_token;
            drop(renew_guard);
            self.state = RefreshState::CurrentToken {
                token: new_session_token,
                can_refresh: false,
            };

            tracing::info!("Session refreshed, retrying operation");
            Ok(true)
        })
    }

    fn note_success(&mut self) {
        self.reset_refresh_budget();
    }
}

#[cfg(test)]
mod tests {
    use super::super::session::{HostSession, HttpSession};
    use super::*;
    use crate::rest::snowflake::TokenExpiry;

    #[tokio::test]
    async fn session_refresh_skips_http_when_host_backend_active() {
        let tokens = SessionTokens {
            session_token: "keep-session".into(),
            master_token: "keep-master".into(),
            session_id: Some(7),
            session_expires_at: None,
            master_expires_at: None,
            master_validity: None,
        };
        let ctx = RefreshContext::from_parts(
            Arc::new(HostSession::new(tokens.clone())),
            Arc::new(SessionRenewal::new()),
        );
        let renewed = ctx
            .renew_session_tokens(&tokens)
            .await
            .expect("XP refresh must not send HTTP");
        assert_eq!(renewed.tokens.session_token.reveal(), "keep-session");
        assert_eq!(renewed.tokens.master_token.reveal(), "keep-master");
        assert_eq!(renewed.tokens.session_id, Some(7));
        assert!(renewed.session_validity.is_none());
    }

    fn http_session(server_url: &str) -> Arc<dyn Session> {
        http_session_with_retry_policy(server_url, crate::config::retry::RetryPolicy::default())
    }

    fn http_session_with_retry_policy(
        server_url: &str,
        retry_policy: crate::config::retry::RetryPolicy,
    ) -> Arc<dyn Session> {
        Arc::new(HttpSession::new(
            reqwest::Client::new(),
            server_url.to_string(),
            crate::config::rest_parameters::test_fixtures::test_client_info(),
            None,
            None,
            retry_policy,
            SessionTokens {
                session_token: "session".into(),
                master_token: "master".into(),
                session_id: Some(1),
                session_expires_at: None,
                master_expires_at: None,
                master_validity: None,
            },
            Default::default(),
        ))
    }

    fn session_gone_context(server_url: &str) -> RefreshContext {
        RefreshContext::from_parts(http_session(server_url), Arc::new(SessionRenewal::new()))
    }

    fn query_failed_with(code: i32) -> RestError {
        RestError::QueryFailed {
            message: "Session no longer exists.".to_string(),
            code: Some(code),
            sql_state: None,
            ids: snowflake::QueryIds::default(),
            location: snafu::Location::default(),
            query_context: None,
        }
    }

    fn refresh_failed_with(code: i32) -> RestError {
        RestError::SessionRefreshFailed {
            message: "Session refresh refused.".to_string(),
            code,
            location: snafu::Location::default(),
        }
    }

    #[tokio::test]
    async fn should_record_a_session_the_server_reports_gone() {
        let mut ctx = session_gone_context("http://127.0.0.1:1");
        ctx.refresh_token(None).await.unwrap();

        let err = ctx
            .refresh_token(Some(query_failed_with(snowflake::SESSION_GONE)))
            .await
            .expect_err("a gone session leaves nothing to refresh");

        assert!(
            matches!(&err, ApiError::Query { source, .. } if snowflake::reports_session_gone(source)),
            "the server's own error must propagate, got {err:?}"
        );
        assert!(ctx.renewal.session_terminated.load(Ordering::SeqCst));
    }

    #[tokio::test]
    async fn should_record_a_session_reported_gone_after_a_refresh() {
        let server = wiremock::MockServer::start().await;
        wiremock::Mock::given(wiremock::matchers::method("POST"))
            .and(wiremock::matchers::path("/session/token-request"))
            .respond_with(
                wiremock::ResponseTemplate::new(200).set_body_json(serde_json::json!({
                    "success": true,
                    "data": {
                        "sessionToken": "renewed-session",
                        "masterToken": "renewed-master",
                        "sessionId": 2
                    }
                })),
            )
            .mount(&server)
            .await;

        let mut ctx = session_gone_context(&server.uri());
        ctx.refresh_token(None).await.unwrap();
        ctx.refresh_token(Some(RestError::SessionExpired {
            location: snafu::Location::default(),
        }))
        .await
        .expect("the renewal succeeds");

        ctx.refresh_token(Some(query_failed_with(snowflake::SESSION_GONE)))
            .await
            .expect_err("a gone session leaves nothing to refresh");

        assert!(
            ctx.renewal.session_terminated.load(Ordering::SeqCst),
            "a session reported gone after the refresh must still be recorded"
        );
    }

    #[tokio::test]
    async fn should_record_a_session_reported_gone_on_the_retrying_path() {
        use crate::refresh::Refresher;

        let ctx = session_gone_context("http://127.0.0.1:1");

        let refresh = Refresher::<SensitiveString, ApiError>::should_refresh(
            &ctx,
            &ApiError::Query {
                source: Box::new(query_failed_with(snowflake::SESSION_GONE)),
                location: snafu::Location::default(),
            },
        );

        assert!(!refresh, "a gone session must not be refreshed");
        assert!(ctx.renewal.session_terminated.load(Ordering::SeqCst));
    }

    fn reads_terminated(ctx: &RefreshContext) -> bool {
        ctx.renewal.session_terminated.load(Ordering::SeqCst)
            || ctx.renewal.is_master_token_expired.load(Ordering::SeqCst)
    }

    fn terminated_after(record: impl FnOnce(&RefreshContext)) -> bool {
        let ctx = session_gone_context("http://127.0.0.1:1");
        record(&ctx);
        reads_terminated(&ctx)
    }

    fn master_token_terminal() -> RestError {
        RestError::MasterTokenTerminal {
            code: snowflake::MASTER_TOKEN_EXPIRED,
            location: snafu::Location::default(),
        }
    }

    fn server_answers() -> Vec<RestError> {
        vec![
            query_failed_with(snowflake::SESSION_GONE),
            query_failed_with(snowflake::SESSION_CLOSED),
            query_failed_with(1003),
            master_token_terminal(),
            RestError::SessionExpired {
                location: snafu::Location::default(),
            },
        ]
    }

    #[test]
    fn should_mark_the_session_terminated_exactly_when_a_query_error_says_so() {
        use crate::refresh::Refresher;

        for source in server_answers() {
            let err = ApiError::Query {
                source: Box::new(source),
                location: snafu::Location::default(),
            };

            let terminated = terminated_after(|ctx| {
                Refresher::<SensitiveString, ApiError>::should_refresh(ctx, &err);
            });

            assert_eq!(terminated, err.terminates_session(), "{err:?}");
        }
    }

    #[tokio::test]
    async fn should_mark_the_session_terminated_exactly_when_a_refresh_error_says_so() {
        let answers = server_answers()
            .into_iter()
            .filter(|answer| !matches!(answer, RestError::SessionExpired { .. }));
        for answer in answers {
            let mut ctx = session_gone_context("http://127.0.0.1:1");
            ctx.refresh_token(None).await.unwrap();

            let err = ctx
                .refresh_token(Some(answer))
                .await
                .expect_err("no answer here leaves a token to retry with");

            assert_eq!(reads_terminated(&ctx), err.terminates_session(), "{err:?}");
        }
    }

    #[test]
    fn should_mark_the_session_terminated_exactly_when_a_renewal_refusal_says_so() {
        let refusals = [
            refresh_failed_with(snowflake::SESSION_GONE),
            refresh_failed_with(snowflake::SESSION_CLOSED),
            refresh_failed_with(390104),
            master_token_terminal(),
        ];

        for source in refusals {
            let terminated = terminated_after(|ctx| ctx.record_failed_renewal(&source));
            let err = renewal_failure(source);

            assert_eq!(terminated, err.terminates_session(), "{err:?}");
        }
    }

    #[tokio::test]
    async fn should_record_a_renewal_the_server_refuses() {
        let server = wiremock::MockServer::start().await;
        wiremock::Mock::given(wiremock::matchers::method("POST"))
            .and(wiremock::matchers::path("/session/token-request"))
            .respond_with(
                wiremock::ResponseTemplate::new(200).set_body_json(serde_json::json!({
                    "success": false,
                    "code": "390111",
                    "message": "Session no longer exists."
                })),
            )
            .mount(&server)
            .await;

        let mut ctx = session_gone_context(&server.uri());
        ctx.refresh_token(None).await.unwrap();

        ctx.refresh_token(Some(RestError::SessionExpired {
            location: snafu::Location::default(),
        }))
        .await
        .expect_err("a refused renewal must not yield a token");

        assert!(
            ctx.renewal.session_terminated.load(Ordering::SeqCst),
            "a renewal the server answers and refuses must mark the session terminated"
        );
    }

    #[tokio::test]
    async fn should_record_a_refused_renewal_on_the_retrying_path() {
        use crate::refresh::Refresher;

        let server = wiremock::MockServer::start().await;
        wiremock::Mock::given(wiremock::matchers::method("POST"))
            .and(wiremock::matchers::path("/session/token-request"))
            .respond_with(
                wiremock::ResponseTemplate::new(200).set_body_json(serde_json::json!({
                    "success": false,
                    "code": "390111",
                    "message": "Session no longer exists."
                })),
            )
            .mount(&server)
            .await;

        let mut ctx = session_gone_context(&server.uri());
        Refresher::<SensitiveString, ApiError>::current(&mut ctx)
            .await
            .unwrap();

        Refresher::<SensitiveString, ApiError>::refresh(&mut ctx)
            .await
            .expect_err("a refused renewal must not report a rotation");

        assert!(
            ctx.renewal.session_terminated.load(Ordering::SeqCst),
            "the retrying path must record the refusal the same way"
        );
    }

    fn expire_master_token_locally(ctx: &RefreshContext) {
        let mut tokens_guard = ctx.session.tokens().write();
        tokens_guard
            .as_mut()
            .expect("tokens are set")
            .master_expires_at = Some(TokenExpiry {
            monotonic: std::time::Instant::now() - std::time::Duration::from_secs(1),
            epoch_ms: 0,
        });
    }

    fn assert_predicted_master_expiry(err: &ApiError, ctx: &RefreshContext) {
        assert!(
            matches!(
                err,
                ApiError::MasterTokenTerminal {
                    master_token_gs_code: None,
                    ..
                }
            ),
            "expected MasterTokenTerminal without a GS code, got {err:?}"
        );
        assert!(ctx.renewal.is_master_token_expired.load(Ordering::SeqCst));
    }

    #[tokio::test]
    async fn should_refuse_automatic_refresh_without_http_when_the_master_token_looks_expired() {
        use crate::refresh::Refresher;

        let server = wiremock::MockServer::start().await;
        wiremock::Mock::given(wiremock::matchers::method("POST"))
            .and(wiremock::matchers::path("/session/token-request"))
            .respond_with(wiremock::ResponseTemplate::new(500))
            .expect(0)
            .mount(&server)
            .await;

        let mut ctx = session_gone_context(&server.uri());
        expire_master_token_locally(&ctx);
        ctx.refresh_token(None).await.unwrap();
        let err = ctx
            .refresh_token(Some(RestError::SessionExpired {
                location: snafu::Location::default(),
            }))
            .await
            .expect_err("a locally expired master token must not be renewed");
        assert_predicted_master_expiry(&err, &ctx);

        let mut ctx = session_gone_context(&server.uri());
        expire_master_token_locally(&ctx);
        Refresher::<SensitiveString, ApiError>::current(&mut ctx)
            .await
            .unwrap();
        let err = Refresher::<SensitiveString, ApiError>::refresh(&mut ctx)
            .await
            .expect_err("the retrying path must refuse the same way");
        assert_predicted_master_expiry(&err, &ctx);
    }

    fn two_contexts(server_url: &str) -> (RefreshContext, RefreshContext) {
        let session = http_session(server_url);
        let renewal = Arc::new(SessionRenewal::new());
        (
            RefreshContext::from_parts(session.clone(), renewal.clone()),
            RefreshContext::from_parts(session, renewal),
        )
    }

    fn session_expired() -> RestError {
        RestError::SessionExpired {
            location: snafu::Location::default(),
        }
    }

    async fn mount_refused_renewal(server: &wiremock::MockServer, code: &str, message: &str) {
        wiremock::Mock::given(wiremock::matchers::method("POST"))
            .and(wiremock::matchers::path("/session/token-request"))
            .respond_with(
                wiremock::ResponseTemplate::new(200).set_body_json(serde_json::json!({
                    "success": false,
                    "code": code,
                    "message": message
                })),
            )
            .mount(server)
            .await;
    }

    fn token_request_count(requests: &[wiremock::Request]) -> usize {
        requests
            .iter()
            .filter(|request| request.url.path() == "/session/token-request")
            .count()
    }

    async fn mount_counting_renewal(server: &wiremock::MockServer) {
        let renewals = std::sync::atomic::AtomicUsize::new(0);
        wiremock::Mock::given(wiremock::matchers::method("POST"))
            .and(wiremock::matchers::path("/session/token-request"))
            .respond_with(move |_: &wiremock::Request| {
                let n = renewals.fetch_add(1, Ordering::SeqCst) + 1;
                wiremock::ResponseTemplate::new(200).set_body_json(serde_json::json!({
                    "success": true,
                    "data": {
                        "sessionToken": format!("renewed-session-{n}"),
                        "masterToken": format!("renewed-master-{n}"),
                        "sessionId": 1
                    }
                }))
            })
            .mount(server)
            .await;
    }

    #[tokio::test]
    async fn should_renew_again_once_a_call_succeeded_with_the_renewed_token() {
        let server = wiremock::MockServer::start().await;
        mount_counting_renewal(&server).await;

        let (mut ctx, _) = two_contexts(&server.uri());
        ctx.refresh_token(None).await.unwrap();
        ctx.refresh_token(Some(session_expired())).await.unwrap();
        ctx.reset_refresh_budget();
        ctx.refresh_token(None).await.unwrap();
        ctx.refresh_token(Some(session_expired()))
            .await
            .expect("an accepted token that expires is renewed again");

        let requests = server.received_requests().await.unwrap();
        assert_eq!(token_request_count(&requests), 2);
    }

    #[tokio::test]
    async fn should_not_renew_again_until_a_call_succeeded_with_the_renewed_token() {
        let server = wiremock::MockServer::start().await;
        mount_counting_renewal(&server).await;

        let (mut ctx, _) = two_contexts(&server.uri());
        ctx.refresh_token(None).await.unwrap();
        ctx.refresh_token(Some(session_expired())).await.unwrap();
        ctx.refresh_token(Some(session_expired()))
            .await
            .expect_err("a renewed token rejected before it succeeded is not renewed again");
        ctx.refresh_token(Some(session_expired()))
            .await
            .expect_err("the refusal persists until a call succeeds");

        let requests = server.received_requests().await.unwrap();
        assert_eq!(token_request_count(&requests), 1);
    }

    #[tokio::test]
    async fn should_still_refresh_after_a_cancelled_renewal() {
        use crate::refresh::Refresher;
        use std::time::Duration;

        let server = wiremock::MockServer::start().await;
        wiremock::Mock::given(wiremock::matchers::method("POST"))
            .and(wiremock::matchers::path("/session/token-request"))
            .respond_with(
                wiremock::ResponseTemplate::new(200)
                    .set_delay(Duration::from_secs(60))
                    .set_body_json(serde_json::json!({
                        "success": true,
                        "data": {
                            "sessionToken": "too-late",
                            "masterToken": "too-late",
                            "sessionId": 1
                        }
                    })),
            )
            .mount(&server)
            .await;

        let (mut ctx, _) = two_contexts(&server.uri());
        Refresher::<SensitiveString, ApiError>::current(&mut ctx)
            .await
            .unwrap();

        let cancelled = tokio::time::timeout(
            Duration::from_millis(50),
            Refresher::<SensitiveString, ApiError>::refresh(&mut ctx),
        )
        .await;
        assert!(
            cancelled.is_err(),
            "the hung renewal must be cancelled before it stores a token"
        );

        server.reset().await;
        mount_counting_renewal(&server).await;

        let rotated = Refresher::<SensitiveString, ApiError>::refresh(&mut ctx)
            .await
            .expect("cancelling before the new token is stored must not spend the streak budget");
        assert!(rotated, "the retry after cancel must rotate");

        let requests = server.received_requests().await.unwrap();
        assert_eq!(token_request_count(&requests), 1);
    }

    #[tokio::test]
    async fn should_renew_at_every_expiry_across_calls_through_execute_with_refresh() {
        let server = wiremock::MockServer::start().await;
        mount_counting_renewal(&server).await;

        let (mut ctx, _) = two_contexts(&server.uri());
        for _ in 0..3 {
            let attempts = std::sync::atomic::AtomicUsize::new(0);
            ctx.execute_with_refresh(|_| {
                let first_attempt = attempts.fetch_add(1, Ordering::SeqCst) == 0;
                async move {
                    if first_attempt {
                        Err(session_expired())
                    } else {
                        Ok(())
                    }
                }
            })
            .await
            .expect("each expiry is renewed");
        }

        let requests = server.received_requests().await.unwrap();
        assert_eq!(token_request_count(&requests), 3);
    }

    #[tokio::test]
    async fn should_stop_after_one_renewal_when_no_call_succeeds_through_execute_with_refresh() {
        let server = wiremock::MockServer::start().await;
        mount_counting_renewal(&server).await;

        let (mut ctx, _) = two_contexts(&server.uri());
        let attempts = std::sync::atomic::AtomicUsize::new(0);
        ctx.execute_with_refresh(|_| {
            attempts.fetch_add(1, Ordering::SeqCst);
            async { Err::<(), _>(session_expired()) }
        })
        .await
        .expect_err("a renewed token that is rejected again ends the call");

        assert_eq!(attempts.load(Ordering::SeqCst), 2);
        let requests = server.received_requests().await.unwrap();
        assert_eq!(token_request_count(&requests), 1);
    }

    #[tokio::test]
    async fn should_renew_for_real_when_another_request_rotated_the_token_after_a_success() {
        let server = wiremock::MockServer::start().await;
        mount_counting_renewal(&server).await;

        let (mut first, mut second) = two_contexts(&server.uri());
        let fail_once = || {
            let attempts = std::sync::atomic::AtomicUsize::new(0);
            move |_token: SensitiveString| {
                let first_attempt = attempts.fetch_add(1, Ordering::SeqCst) == 0;
                async move {
                    if first_attempt {
                        Err(session_expired())
                    } else {
                        Ok(())
                    }
                }
            }
        };

        first.execute_with_refresh(fail_once()).await.unwrap();
        second.execute_with_refresh(fail_once()).await.unwrap();
        first.execute_with_refresh(fail_once()).await.unwrap();

        let requests = server.received_requests().await.unwrap();
        assert_eq!(
            token_request_count(&requests),
            3,
            "the token the second context installed must not be mistaken for a refresh the first context already did"
        );
    }

    #[tokio::test]
    async fn should_not_renew_again_after_the_master_token_is_refused() {
        let server = wiremock::MockServer::start().await;
        mount_refused_renewal(
            &server,
            "390114",
            "Authentication token has expired. The user must authenticate again.",
        )
        .await;

        let (mut first, mut second) = two_contexts(&server.uri());
        first.refresh_token(None).await.unwrap();
        second.refresh_token(None).await.unwrap();

        let first_err = first
            .refresh_token(Some(session_expired()))
            .await
            .expect_err("the server refusal must not yield a token");
        let second_err = second
            .refresh_token(Some(session_expired()))
            .await
            .expect_err("a later expiry must not start another renewal");

        assert_eq!(
            first_err.snowflake_context().vendor_code,
            Some(snowflake::MASTER_TOKEN_EXPIRED),
            "{first_err:?}"
        );
        assert_eq!(
            second_err.snowflake_context().vendor_code,
            Some(snowflake::MASTER_TOKEN_EXPIRED),
            "{second_err:?}"
        );
        assert!(second_err.terminates_session(), "{second_err:?}");
        assert!(first.renewal.is_master_token_expired.load(Ordering::SeqCst));
        let requests = server.received_requests().await.unwrap();
        assert_eq!(token_request_count(&requests), 1);
    }

    #[tokio::test]
    async fn should_not_renew_again_after_the_server_refuses_the_session() {
        use crate::refresh::Refresher;

        let server = wiremock::MockServer::start().await;
        mount_refused_renewal(&server, "390111", "Session no longer exists.").await;

        let (mut first, mut second) = two_contexts(&server.uri());
        Refresher::<SensitiveString, ApiError>::current(&mut first)
            .await
            .unwrap();
        Refresher::<SensitiveString, ApiError>::current(&mut second)
            .await
            .unwrap();

        Refresher::<SensitiveString, ApiError>::refresh(&mut first)
            .await
            .expect_err("the server refusal must not report a rotation");
        let second_err = Refresher::<SensitiveString, ApiError>::refresh(&mut second)
            .await
            .expect_err("a later expiry must not start another renewal");

        assert_eq!(
            second_err.snowflake_context().vendor_code,
            Some(snowflake::SESSION_GONE),
            "{second_err:?}"
        );
        assert!(second_err.terminates_session(), "{second_err:?}");
        assert!(first.renewal.session_terminated.load(Ordering::SeqCst));
        let requests = server.received_requests().await.unwrap();
        assert_eq!(token_request_count(&requests), 1);
    }

    #[tokio::test]
    async fn should_leave_the_session_alone_when_a_renewal_cannot_reach_the_server() {
        let single_attempt = crate::config::retry::RetryPolicy {
            max_attempts: 1,
            ..Default::default()
        };
        let mut ctx = RefreshContext::from_parts(
            http_session_with_retry_policy("http://127.0.0.1:1", single_attempt),
            Arc::new(SessionRenewal::new()),
        );
        ctx.refresh_token(None).await.unwrap();

        ctx.refresh_token(Some(RestError::SessionExpired {
            location: snafu::Location::default(),
        }))
        .await
        .expect_err("an unreachable server must not yield a token");

        assert!(
            !ctx.renewal.session_terminated.load(Ordering::SeqCst),
            "a transport failure says nothing about the session"
        );
    }

    #[test]
    fn should_mark_terminated_only_when_renew_cannot_recover_the_session() {
        for code in [snowflake::SESSION_GONE, snowflake::SESSION_CLOSED] {
            let ctx = session_gone_context("http://127.0.0.1:1");
            ctx.record_failed_renewal(&refresh_failed_with(code));
            assert!(
                ctx.renewal.session_terminated.load(Ordering::SeqCst),
                "GS {code} on RENEW must mark the session terminated"
            );
        }

        for code in [390104, 390110, 390142, 390204, 390261, 390400] {
            let ctx = session_gone_context("http://127.0.0.1:1");
            ctx.record_failed_renewal(&refresh_failed_with(code));
            assert!(
                !ctx.renewal.session_terminated.load(Ordering::SeqCst),
                "GS {code} on RENEW must not mark the session terminated"
            );
        }
    }

    #[tokio::test]
    async fn should_record_a_closed_session_the_same_way_as_a_gone_one() {
        let mut ctx = session_gone_context("http://127.0.0.1:1");
        ctx.refresh_token(None).await.unwrap();

        let err = ctx
            .refresh_token(Some(query_failed_with(snowflake::SESSION_CLOSED)))
            .await
            .expect_err("a closed session leaves nothing to refresh");

        assert!(
            matches!(&err, ApiError::Query { source, .. } if snowflake::reports_session_gone(source)),
            "the server's own error must propagate, got {err:?}"
        );
        assert!(ctx.renewal.session_terminated.load(Ordering::SeqCst));
    }

    struct GatedSession {
        tokens: Arc<parking_lot::RwLock<Option<SessionTokens>>>,
        started: Arc<tokio::sync::Notify>,
        release: Arc<tokio::sync::Notify>,
    }

    impl GatedSession {
        fn new() -> (
            Arc<Self>,
            Arc<tokio::sync::Notify>,
            Arc<tokio::sync::Notify>,
        ) {
            let started = Arc::new(tokio::sync::Notify::new());
            let release = Arc::new(tokio::sync::Notify::new());
            let session = Arc::new(Self {
                tokens: Arc::new(parking_lot::RwLock::new(Some(SessionTokens {
                    session_token: SensitiveString::from("session"),
                    master_token: SensitiveString::from("master"),
                    session_id: Some(1),
                    session_expires_at: None,
                    master_expires_at: None,
                    master_validity: None,
                }))),
                started: Arc::clone(&started),
                release: Arc::clone(&release),
            });
            (session, started, release)
        }
    }

    #[async_trait::async_trait]
    impl Session for GatedSession {
        fn tokens(&self) -> &Arc<parking_lot::RwLock<Option<SessionTokens>>> {
            &self.tokens
        }

        fn dpop_key(&self) -> Option<&crate::http::dpop::DPoPSessionKey> {
            None
        }

        async fn heartbeat(
            &self,
            _token: &SensitiveString,
            _timeout: Option<std::time::Duration>,
        ) -> Result<(), RestError> {
            Ok(())
        }

        async fn request_token(
            &self,
            _tokens: &SessionTokens,
        ) -> Result<snowflake::TokenRequestResult, RestError> {
            unreachable!("not used by renewal tests")
        }

        async fn renew(
            &self,
            _tokens: &SessionTokens,
        ) -> Result<snowflake::RenewedSession, RestError> {
            self.started.notify_one();
            self.release.notified().await;
            Ok(snowflake::RenewedSession {
                tokens: SessionTokens {
                    session_token: SensitiveString::from("renewed-session"),
                    master_token: SensitiveString::from("renewed-master"),
                    session_id: Some(1),
                    session_expires_at: None,
                    master_expires_at: None,
                    master_validity: None,
                },
                session_validity: None,
            })
        }

        async fn close(
            &self,
            _token: &SensitiveString,
            _retry_policy: &crate::config::retry::RetryPolicy,
        ) -> Result<(), RestError> {
            Ok(())
        }

        fn start_keep_alive(
            &self,
            _renewal: Arc<SessionRenewal>,
            _interval: std::time::Duration,
        ) -> Option<super::super::heartbeat::HeartbeatHandle> {
            None
        }
    }

    #[tokio::test]
    async fn should_allow_reading_tokens_while_a_renewal_is_in_flight() {
        let (session, started, release) = GatedSession::new();
        let mut ctx = RefreshContext::from_parts(session.clone(), Arc::new(SessionRenewal::new()));
        ctx.refresh_token(None).await.unwrap();

        let renewal = tokio::spawn(async move { ctx.refresh_token(Some(session_expired())).await });

        started.notified().await;

        {
            let guard = session
                .tokens()
                .try_read()
                .expect("tokens lock must not be held across renewal I/O");
            let stored = guard.as_ref().expect("tokens are set");
            assert_eq!(stored.session_token.reveal(), "session");
            assert_eq!(stored.master_token.reveal(), "master");
        }

        release.notify_one();
        renewal
            .await
            .expect("renewal task must not panic")
            .expect("renewal succeeded");
    }

    #[tokio::test]
    async fn should_not_resurrect_cleared_tokens_when_a_renewal_finishes_after_close() {
        let (session, started, release) = GatedSession::new();
        let mut ctx = RefreshContext::from_parts(session.clone(), Arc::new(SessionRenewal::new()));
        ctx.refresh_token(None).await.unwrap();

        let renewal = tokio::spawn(async move { ctx.refresh_token(Some(session_expired())).await });

        started.notified().await;
        *session.tokens().write() = None;
        release.notify_one();

        renewal
            .await
            .expect("renewal task must not panic")
            .expect("renewal itself succeeded");
        assert!(
            session.tokens().read().is_none(),
            "cleared tokens must stay None after an in-flight renewal completes"
        );
    }

    #[tokio::test]
    async fn should_wait_for_in_flight_renewal_when_reading_token_for_a_query() {
        use crate::refresh::Refresher;

        let (session, started, release) = GatedSession::new();
        let renewal_state = Arc::new(SessionRenewal::new());
        let mut renewing = RefreshContext::from_parts(session.clone(), Arc::clone(&renewal_state));
        let mut concurrent_query = RefreshContext::from_parts(session, renewal_state);
        renewing.refresh_token(None).await.unwrap();

        let renewal =
            tokio::spawn(async move { renewing.refresh_token(Some(session_expired())).await });

        started.notified().await;

        let query_read = tokio::spawn(async move {
            Refresher::<SensitiveString, ApiError>::current(&mut concurrent_query).await
        });
        tokio::task::yield_now().await;
        assert!(
            !query_read.is_finished(),
            "query token read must wait while a renewal holds renew_lock"
        );

        release.notify_one();

        let token = query_read
            .await
            .expect("query task must not panic")
            .expect("concurrent query receives the renewed token");
        assert_eq!(token.reveal(), "renewed-session");

        renewal
            .await
            .expect("renewal task must not panic")
            .expect("renewal succeeded");
    }
}
