//! The operations on a logged-in session whose implementation depends on who owns it.
//!
//! A session is owned either by this process, which talks to Snowflake over HTTP
//! ([`HttpSession`]), or by a host that embeds the driver and manages the session
//! itself ([`HostSession`]). Heartbeat, token request, session renewal, logout and
//! the keep-alive task are the five operations that used to branch on "does a host
//! own the session". They are now the methods of [`Session`].
//!
//! Policy that applies to every session stays above this trait: whether to send a
//! logout, the refresh budget, the `ApiError` mapping and the close state.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use snafu::OptionExt;
use tokio::sync::RwLock as AsyncRwLock;

use super::Setting;
use super::connection::Connection;
use super::error::*;
use super::heartbeat::{HeartbeatHandle, spawn_session_heartbeat_task};
use super::session_refresh::SessionRenewal;
use crate::config::rest_parameters::ClientInfo;
use crate::config::retry::RetryPolicy;
use crate::http::dpop::DPoPSessionKey;
use crate::rest::snowflake::logout::logout_session;
use crate::rest::snowflake::query_response::current_service_name;
use crate::rest::snowflake::{
    self, RenewedSession, RestError, SessionTokens, TokenRequestResult, heartbeat,
};
use crate::sensitive::SensitiveString;

/// A logged-in session, as seen by the code that keeps it alive and ends it.
#[async_trait]
pub(crate) trait Session: Send + Sync {
    /// Tells the server the session is still in use. `Err(SessionExpired)` asks
    /// the caller to renew the session token and retry.
    async fn heartbeat(
        &self,
        token: &SensitiveString,
        timeout: Option<Duration>,
    ) -> Result<(), RestError>;

    /// Issues a new session token with the master token in `tokens`.
    async fn request_token(&self, tokens: &SessionTokens) -> Result<TokenRequestResult, RestError>;

    /// Exchanges the master token in `tokens` for a fresh pair of tokens.
    async fn renew(&self, tokens: &SessionTokens) -> Result<RenewedSession, RestError>;

    /// Ends the session on the server. `Err(SessionExpired)` asks the caller to
    /// renew the session token and retry.
    async fn close(
        &self,
        token: &SensitiveString,
        retry_policy: &RetryPolicy,
    ) -> Result<(), RestError>;

    /// Starts the background task that sends a heartbeat every `interval`, or
    /// returns `None` when nothing has to send them.
    fn start_keep_alive(
        &self,
        tokens: Arc<AsyncRwLock<Option<SessionTokens>>>,
        renewal: Arc<SessionRenewal>,
        interval: Duration,
    ) -> Option<HeartbeatHandle>;
}

/// A session this process owns and talks to over HTTP.
#[derive(Clone)]
pub(crate) struct HttpSession {
    http_client: reqwest::Client,
    server_url: String,
    client_info: ClientInfo,
    dpop_key: Option<DPoPSessionKey>,
    /// Set for `PAT_WITH_EXTERNAL_SESSION`: the heartbeat then sends this id.
    external_session_id: Option<SensitiveString>,
    retry_policy: RetryPolicy,
    /// The connection's session parameters, read on every request for the
    /// `SERVICE_NAME` the server last returned.
    session_parameters: Arc<AsyncRwLock<HashMap<String, Setting>>>,
}

impl HttpSession {
    pub(crate) fn new(
        http_client: reqwest::Client,
        server_url: String,
        client_info: ClientInfo,
        dpop_key: Option<DPoPSessionKey>,
        external_session_id: Option<SensitiveString>,
        retry_policy: RetryPolicy,
        session_parameters: Arc<AsyncRwLock<HashMap<String, Setting>>>,
    ) -> Self {
        Self {
            http_client,
            server_url,
            client_info,
            dpop_key,
            external_session_id,
            retry_policy,
            session_parameters,
        }
    }

    /// The session `conn` logged in. Fails until login has set up the transport.
    pub(crate) fn from_connection(conn: &Connection) -> Result<Self, ApiError> {
        Ok(Self::new(
            conn.http_client
                .clone()
                .context(ConnectionNotInitializedSnafu)?,
            conn.server_url
                .clone()
                .context(ConnectionNotInitializedSnafu)?,
            conn.client_info
                .clone()
                .context(ConnectionNotInitializedSnafu)?,
            conn.dpop_key.clone(),
            conn.external_session_id.clone(),
            conn.retry_policy.clone(),
            conn.session_parameters.clone(),
        ))
    }

    pub(super) fn server_url(&self) -> &str {
        &self.server_url
    }

    async fn service_name(&self) -> Option<String> {
        current_service_name(&self.session_parameters).await
    }

    #[cfg(test)]
    pub(crate) fn dpop_key(&self) -> Option<&DPoPSessionKey> {
        self.dpop_key.as_ref()
    }
}

#[async_trait]
impl Session for HttpSession {
    async fn heartbeat(
        &self,
        token: &SensitiveString,
        timeout: Option<Duration>,
    ) -> Result<(), RestError> {
        let server_url =
            url::Url::parse(&self.server_url).map_err(|source| RestError::UrlJoin {
                path: "/session/heartbeat",
                source,
                location: snafu::Location::default(),
            })?;
        let service_name = self.service_name().await;
        heartbeat::send_heartbeat_with_timeout(
            &self.http_client,
            &server_url,
            &self.client_info,
            token.reveal(),
            timeout,
            heartbeat::HeartbeatHeaders {
                external_session_id: self
                    .external_session_id
                    .as_ref()
                    .map(|id| id.reveal().as_str()),
                service_name: service_name.as_deref(),
            },
            self.dpop_key.as_ref(),
        )
        .await
    }

    async fn request_token(&self, tokens: &SessionTokens) -> Result<TokenRequestResult, RestError> {
        snowflake::issue_token(
            &self.http_client,
            &self.server_url,
            &self.client_info,
            tokens,
            self.service_name().await.as_deref(),
            self.dpop_key.as_ref(),
            &self.retry_policy,
        )
        .await
    }

    async fn renew(&self, tokens: &SessionTokens) -> Result<RenewedSession, RestError> {
        snowflake::renew_session(
            &self.http_client,
            &self.server_url,
            &self.client_info,
            tokens,
            self.service_name().await.as_deref(),
            self.dpop_key.as_ref(),
            &self.retry_policy,
        )
        .await
    }

    async fn close(
        &self,
        token: &SensitiveString,
        retry_policy: &RetryPolicy,
    ) -> Result<(), RestError> {
        logout_session(
            &self.http_client,
            &self.server_url,
            token,
            &self.client_info,
            retry_policy,
            self.service_name().await.as_deref(),
            self.dpop_key.as_ref(),
        )
        .await
    }

    fn start_keep_alive(
        &self,
        tokens: Arc<AsyncRwLock<Option<SessionTokens>>>,
        renewal: Arc<SessionRenewal>,
        interval: Duration,
    ) -> Option<HeartbeatHandle> {
        // The background task never sent the external session id.
        let session = Self {
            external_session_id: None,
            ..self.clone()
        };
        Some(spawn_session_heartbeat_task(
            tokens, session, interval, renewal,
        ))
    }
}

/// A session a host owns. The host keeps it alive and ends it, so nothing here
/// touches the network: every operation succeeds with what the caller already has.
pub(crate) struct HostSession;

#[async_trait]
impl Session for HostSession {
    async fn heartbeat(
        &self,
        _token: &SensitiveString,
        _timeout: Option<Duration>,
    ) -> Result<(), RestError> {
        Ok(())
    }

    async fn request_token(&self, tokens: &SessionTokens) -> Result<TokenRequestResult, RestError> {
        tracing::info!("Skipping token request HTTP; host owns the session");
        Ok(TokenRequestResult {
            session_token: tokens.session_token.clone(),
            validity_in_seconds: None,
        })
    }

    async fn renew(&self, tokens: &SessionTokens) -> Result<RenewedSession, RestError> {
        tracing::info!("Skipping session refresh HTTP; host owns the session");
        Ok(RenewedSession {
            tokens: tokens.clone(),
            session_validity: None,
        })
    }

    async fn close(
        &self,
        _token: &SensitiveString,
        _retry_policy: &RetryPolicy,
    ) -> Result<(), RestError> {
        tracing::info!("Skipping logout HTTP; host owns the session");
        Ok(())
    }

    fn start_keep_alive(
        &self,
        _tokens: Arc<AsyncRwLock<Option<SessionTokens>>>,
        _renewal: Arc<SessionRenewal>,
        _interval: Duration,
    ) -> Option<HeartbeatHandle> {
        None
    }
}

impl Connection {
    /// Whether a host, rather than this process, owns the connection's session.
    pub(crate) fn host_owns_session(&self) -> Result<bool, RestError> {
        Ok(self.xp_backend_arc()?.is_some())
    }

    /// The session behind this connection. `host_owns_session` is the answer of
    /// [`Self::host_owns_session`], taken by the caller so that it keeps the error
    /// variant it has always reported for a host that is not registered.
    pub(crate) fn session_for(
        &self,
        host_owns_session: bool,
    ) -> Result<Arc<dyn Session>, ApiError> {
        if host_owns_session {
            return Ok(Arc::new(HostSession));
        }
        Ok(Arc::new(HttpSession::from_connection(self)?))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tokens() -> SessionTokens {
        SessionTokens {
            session_token: "session".into(),
            master_token: "master".into(),
            session_id: Some(1),
            session_expires_at: None,
            master_expires_at: None,
            master_validity: None,
        }
    }

    #[tokio::test]
    async fn host_session_hands_back_the_tokens_it_was_given() {
        let session = HostSession;
        let given = tokens();

        let renewed = session.renew(&given).await.unwrap();
        assert_eq!(renewed.tokens.session_token.reveal(), "session");
        assert_eq!(renewed.tokens.master_token.reveal(), "master");
        assert!(renewed.session_validity.is_none());

        let issued = session.request_token(&given).await.unwrap();
        assert_eq!(issued.session_token.reveal(), "session");
        assert!(issued.validity_in_seconds.is_none());
    }

    #[tokio::test]
    async fn host_session_has_nothing_to_send_or_keep_alive() {
        let session = HostSession;
        let token = SensitiveString::from("session".to_string());

        session.heartbeat(&token, None).await.unwrap();
        session
            .close(&token, &RetryPolicy::default())
            .await
            .unwrap();
        let keep_alive = session.start_keep_alive(
            Arc::new(AsyncRwLock::new(Some(tokens()))),
            Arc::new(SessionRenewal::new()),
            Duration::from_secs(60),
        );
        assert!(keep_alive.is_none());
    }

    #[test]
    fn an_http_session_needs_a_logged_in_connection() {
        let conn = Connection::new();
        assert!(matches!(
            conn.session_for(false),
            Err(ApiError::ConnectionNotInitialized { .. })
        ));
        assert!(conn.session_for(true).is_ok());
    }
}
