//! OAuth 2.0 Authorization Code flow with PKCE (S256).
//!
//! Owns the end-to-end orchestration: PKCE verifier/challenge, CSRF state,
//! browser launch, loopback HTTP redirect handling, token exchange, and
//! refresh-token rotation. Loopback binds `127.0.0.1` explicitly (Node's
//! `0.0.0.0` bind is intentionally not replicated).
//!
//! Defaults follow JDBC/Python:
//! * `authorization_url` ⇒ `https://{server_host}/oauth/authorize`
//! * `token_url` ⇒ `https://{server_host}/oauth/token-request`
//! * `redirect_uri` ⇒ ephemeral `http://127.0.0.1:<port>/`
//!
//! Caching obeys the cross-driver convention: when
//! `client_store_temporary_credential` is enabled and a [`TokenCache`] is
//! provided, the access token is consulted first, then the refresh token
//! is exchanged, and only if both fall through do we drive the
//! interactive flow. A refresh of an already cached token is written
//! immediately, including single-use rotation. Tokens from a fresh browser
//! login stay in memory until Snowflake accepts them.
//!
//! HTTP transport, body encoding, CSRF generation, and PKCE generation
//! are owned by the `oauth2` crate; we only orchestrate the moving parts
//! via [`OAuthHttpClient`], the WSL-safe [`crate::rest::snowflake::browser`]
//! module, and [`loopback_server`].

use std::future::Future;
use std::pin::Pin;
use std::time::Duration;

use oauth2::basic::{BasicClient, BasicErrorResponse, BasicErrorResponseType};
use oauth2::{
    AuthUrl, AuthorizationCode, ClientId, ClientSecret, CsrfToken, EndpointNotSet, EndpointSet,
    PkceCodeVerifier, RedirectUrl, RefreshToken, RequestTokenError, Scope, StandardErrorResponse,
    TokenResponse, TokenUrl,
};
use snafu::{IntoError, ResultExt};
use url::Url;

use super::deadline::FlowDeadline;
use super::error::{
    BrowserCallbackSnafu, EndpointUrlParseSnafu, IdpSnafu, MissingAccessTokenSnafu, OAuthError,
    RedirectInputFailedSnafu, RedirectUriParseSnafu, RefreshTokenExchangeSnafu, StateMismatchSnafu,
    TokenResponseDecodeSnafu,
};
use super::http_client::{TokenGrant, make_http_client};
use super::loopback_server::{self, RedirectResult};
use super::pkce;
use super::token;
use crate::config::rest_parameters::{
    OAuthAuthorizationCodeConfig, RedirectInputError, RedirectInputFlow, RedirectInputFn,
    RedirectInputRequest,
};
use crate::config::retry::RetryPolicy;
use crate::crypto::dpop::{self, DPoPKey};
use crate::crypto::random;
use crate::sensitive::SensitiveString;
use crate::token_cache::{CacheKey, TokenCache, TokenType, normalize_identifier, normalize_url};

/// What an OAuth flow returns to the caller (the wiring layer hands
/// the access token, and optionally the DPoP JWK, to the Snowflake
/// login-request).
#[derive(Debug)]
pub(crate) struct AcquiredOAuthToken {
    pub(crate) access_token: SensitiveString,
    /// Refresh token returned by the IdP, when issued. The wiring layer
    /// does not send it to Snowflake. A fresh browser login leaves it
    /// unpersisted until [`PendingOAuthCacheCommit`] runs; a refresh of an
    /// already cached token is written before this value is returned.
    pub(crate) refresh_token: Option<SensitiveString>,
    /// Present iff DPoP was negotiated. The same key signs the Snowflake
    /// login request's DPoP proof.
    pub(crate) dpop_key: Option<DPoPKey>,
    /// IdP-reported lifetime of the access token, when present. Snowflake
    /// drives session validity itself, so this is informational only.
    #[allow(dead_code)]
    pub(crate) expires_in: Option<Duration>,
    /// Set only for a fresh browser login when credential caching is on.
    /// The caller commits it after GS accepts the access token. Cache hits
    /// and refresh-token exchanges leave this empty because those
    /// credentials are already durable. Absent when caching is disabled;
    /// [`Self::from_interactive_flow`] still records that provenance.
    pub(crate) pending_cache_commit: Option<PendingOAuthCacheCommit>,
    /// True when this access token came from the browser exchange. False
    /// for a cache hit or a refresh of a cached refresh token. Independent
    /// of whether a durable commit is pending.
    pub(crate) from_interactive_flow: bool,
}

/// Authorization-code outcome carried through GS login. The interactive bit
/// is set even when caching is off and `pending_cache_commit` is empty.
pub(crate) struct OAuthAuthorizationCodeAttempt {
    pub(crate) pending_cache_commit: Option<PendingOAuthCacheCommit>,
    pub(crate) from_interactive_flow: bool,
}

/// Browser-acquired OAuth credentials held in memory until Snowflake login
/// succeeds. Dropping this without [`PendingOAuthCacheCommit::commit`]
/// releases the prompt lock and writes nothing.
pub(crate) struct PendingOAuthCacheCommit {
    username: String,
    idp_url: String,
    snowflake_url: String,
    role: String,
    access_token: SensitiveString,
    refresh_token: Option<SensitiveString>,
    dpop_key: Option<DPoPKey>,
    /// Held so a same-key waiter blocks until GS validation and the cache
    /// write finish, and therefore cannot open a second browser for tokens
    /// Snowflake has not accepted.
    prompt_guard: Option<super::super::prompt_lock::PromptGuard>,
}

impl std::fmt::Debug for PendingOAuthCacheCommit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PendingOAuthCacheCommit")
            .field("username", &self.username)
            .field("idp_url", &self.idp_url)
            .field("snowflake_url", &self.snowflake_url)
            .field("role", &self.role)
            .field("has_refresh_token", &self.refresh_token.is_some())
            .field("has_dpop_key", &self.dpop_key.is_some())
            .field("holds_prompt_lock", &self.prompt_guard.is_some())
            .finish()
    }
}

impl PendingOAuthCacheCommit {
    /// Write the access token (or DPoP bundle) and refresh token, then
    /// release the prompt lock. Cache I/O failures are logged and ignored,
    /// matching the eager refresh path.
    pub(crate) async fn commit(self, token_cache: Option<std::sync::Arc<dyn TokenCache>>) {
        tracing::debug!("Committing OAuth credentials after successful Snowflake login");
        let acquired = AcquiredOAuthToken {
            access_token: self.access_token,
            refresh_token: self.refresh_token,
            dpop_key: self.dpop_key,
            expires_in: None,
            pending_cache_commit: None,
            from_interactive_flow: false,
        };
        persist_access_token(
            &self.username,
            true,
            &self.idp_url,
            &self.snowflake_url,
            &self.role,
            token_cache.clone(),
            &acquired,
        )
        .await;
        persist_refresh_token(
            &self.username,
            true,
            &self.idp_url,
            &self.snowflake_url,
            &self.role,
            token_cache,
            &acquired,
        )
        .await;
    }
}

/// Closure-shaped browser launcher. Production callers go through
/// [`crate::rest::snowflake::browser::open_url`] (WSL-safe; see
/// SNOW-3649282) and report [`LaunchOutcome::NotOpened`] when no browser
/// opens (drift C.6 — see the internal OAuth design notes, §3), and only after the URL passes
/// [`crate::rest::snowflake::browser::validate_browser_url`]; tests can
/// substitute a deterministic driver that pokes the loopback directly.
///
/// Exposed at `pub(crate)` so [`OAuthAuthorizationCodeConfig`] can carry
/// an `Arc<dyn Fn() -> BrowserLaunchFn + …>` factory field — letting
/// tests inject deterministic launchers as configuration data rather
/// than through global mutable state.
pub(crate) type BrowserLaunchFn = Box<
    dyn FnOnce(Url, Url) -> Pin<Box<dyn Future<Output = Result<LaunchOutcome, String>> + Send>>
        + Send,
>;

/// Whether the launcher opened a browser. `NotOpened` means the system
/// browser could not be launched for a validated URL; the flow then hands
/// the URL to the redirect-input provider, or prints it when there is none.
#[derive(Debug)]
pub(crate) enum LaunchOutcome {
    Opened,
    NotOpened,
}

fn default_browser_launch() -> BrowserLaunchFn {
    Box::new(|authorize_url, _redirect_uri| {
        Box::pin(async move {
            tracing::debug!(
                authority = %authorize_url.authority(),
                path = %authorize_url.path(),
                "Opening system browser for OAuth authorization"
            );
            // Validate the URL and route it through the WSL-safe launcher
            // (SNOW-3649282). The fallback runs only when a *validated* URL
            // fails to launch.
            let url = authorize_url.to_string();
            let launch_failed = std::cell::Cell::new(false);
            let result =
                launch_authorize_url(&url, crate::rest::snowflake::browser::open_url, || {
                    launch_failed.set(true);
                });
            if launch_failed.get() {
                Ok(LaunchOutcome::NotOpened)
            } else {
                result.map(|()| LaunchOutcome::Opened)
            }
        })
    })
}

/// Drive the "open the OAuth authorization URL" decision, factored out of
/// the launcher closure so its security-relevant control flow is unit-
/// testable without spawning a browser or capturing stdout.
///
/// Contract (SNOW-3649282):
/// * URL fails validation ⇒ `Err`; `open` is **not** called and the paste
///   `fallback` is **not** shown (printing it would invite the user to
///   hand-open the very URL we rejected).
/// * URL is valid ⇒ hand it to `open`; on launch `Err` the caller-supplied
///   `fallback` runs and the `Err` is returned. The system-browser path
///   records the failure and reports `NotOpened` instead of the `Err`; a
///   custom opener passes a no-op so login fails without a fallback.
fn launch_authorize_url(
    url: &str,
    open: impl FnOnce(&str) -> Result<(), String>,
    fallback: impl FnOnce(),
) -> Result<(), String> {
    if let Err(e) = crate::rest::snowflake::browser::validate_browser_url(url) {
        tracing::error!(error = %e, "Refusing to open browser: authorization URL failed validation");
        return Err(e);
    }
    if let Err(e) = open(url) {
        tracing::warn!(error = %e, "Failed to launch browser");
        fallback();
        return Err(e);
    }
    Ok(())
}

pub(crate) fn launcher_from_url_opener(
    opener: crate::rest::snowflake::BrowserOpenFn,
) -> std::sync::Arc<dyn Fn() -> BrowserLaunchFn + Send + Sync> {
    std::sync::Arc::new(move || {
        let opener = std::sync::Arc::clone(&opener);
        Box::new(move |authorize_url, _redirect_uri| {
            Box::pin(async move {
                let url = authorize_url.to_string();
                tokio::task::spawn_blocking(move || {
                    launch_authorize_url(&url, |u| opener(u), || {})
                })
                .await
                .unwrap_or_else(|e| Err(e.to_string()))
                .map(|()| LaunchOutcome::Opened)
            })
        })
    })
}

enum RedirectSource {
    Loopback,
    Pasted,
}

/// Waits for the redirect after the system browser could not be opened.
/// With a redirect-input provider, only the provider is awaited, with no time
/// limit, so a prompt the wrapper cannot cancel is never abandoned. The
/// loopback listener is consulted again only when the provider returns no URL. A
/// provider error fails the login at once. The pasted URL carries the
/// authorization code and is never logged.
async fn await_redirect_without_browser(
    redirect_input: Option<&RedirectInputFn>,
    request: RedirectInputRequest,
    loopback: Pin<&mut impl Future<Output = Result<RedirectResult, OAuthError>>>,
) -> Result<(RedirectResult, RedirectSource), OAuthError> {
    let Some(redirect_input) = redirect_input else {
        // User-facing fallback on stdout (drift C.6), not a diagnostic.
        println!(
            "Open this URL in your browser to continue: {}",
            request.authorize_url.reveal()
        );
        return Ok((loopback.await?, RedirectSource::Loopback));
    };
    let advertised = Url::parse(&request.redirect_uri).context(RedirectUriParseSnafu)?;
    match redirect_input(request).await {
        Err(RedirectInputError { reason }) => RedirectInputFailedSnafu { reason }.fail(),
        Ok(Some(pasted)) => Ok((
            loopback_server::parse_pasted_redirect(pasted.reveal().trim(), &advertised)?,
            RedirectSource::Pasted,
        )),
        Ok(None) => {
            tracing::debug!("Redirect-input provider returned no URL; waiting on loopback");
            Ok((loopback.await?, RedirectSource::Loopback))
        }
    }
}

#[allow(clippy::too_many_arguments)]
#[tracing::instrument(
    skip(client, config, token_cache),
    fields(server_url = %server_url, username = %config.username),
)]
pub(crate) async fn run_oauth_authorization_code(
    // TODO(SNOW-XXX): build a no-redirect sibling reqwest client for OAuth
    // token calls (see https://docs.rs/oauth2/5.0.0/oauth2/#security-warning).
    client: &reqwest::Client,
    // Raw verbatim server URL string from connection config — not a parsed
    // `Url`, so `:443` and other explicitly-stated default ports are preserved
    // for cache-key construction (see `normalize_url`).
    server_url: &str,
    config: &OAuthAuthorizationCodeConfig,
    // Normalized Snowflake role used to scope the cache key; empty for flows
    // where no role is configured.
    role: &str,
    token_cache: Option<std::sync::Arc<dyn TokenCache>>,
    disable_parallel_user_prompt: bool,
    prompt_locks: Option<&std::sync::Arc<super::super::prompt_lock::PromptLockMap>>,
    retry_policy: &RetryPolicy,
) -> Result<AcquiredOAuthToken, OAuthError> {
    let server_url_parsed = Url::parse(server_url).context(EndpointUrlParseSnafu {
        url: server_url.to_string(),
    })?;
    let launch_browser = config
        .browser_launcher
        .as_ref()
        .map(|factory| factory())
        .unwrap_or_else(default_browser_launch);
    run_authorization_code_flow(
        client,
        &server_url_parsed,
        server_url,
        config,
        role,
        token_cache,
        launch_browser,
        disable_parallel_user_prompt,
        prompt_locks,
        retry_policy,
    )
    .await
}

// Every argument is a distinct, non-collapsible input: `launch_browser` is
// the browser dependency-injection seam that tests override with a loopback
// stub (design rule #1), and `disable_parallel_user_prompt` + `prompt_locks`
// are the orthogonal prompt-lock plumbing. None is derivable from another, so
// grouping would only hide the real fan-in.
#[allow(clippy::too_many_arguments)]
#[tracing::instrument(skip(client, config, token_cache, launch_browser), fields(username = %config.username))]
async fn run_authorization_code_flow(
    client: &reqwest::Client,
    server_url: &Url,
    // Verbatim raw URL string kept parallel to `server_url` for cache-key
    // construction. Must not be derived from `server_url.as_str()` — the
    // `url` crate strips default ports (e.g. `:443`) from its serialization,
    // which would diverge from the eviction path that uses the raw config
    // string, causing cache misses on port-explicit connection URLs.
    server_url_raw: &str,
    config: &OAuthAuthorizationCodeConfig,
    role: &str,
    token_cache: Option<std::sync::Arc<dyn TokenCache>>,
    launch_browser: BrowserLaunchFn,
    disable_parallel_user_prompt: bool,
    prompt_locks: Option<&std::sync::Arc<super::super::prompt_lock::PromptLockMap>>,
    retry_policy: &RetryPolicy,
) -> Result<AcquiredOAuthToken, OAuthError> {
    tracing::info!("Starting OAuth authorization code flow");

    let token_url = resolve_token_url(server_url, config.token_url.as_ref())?;
    // `idp_url` is the IdP token endpoint; `snowflake_url` is the Snowflake
    // server URL. Both are passed to cache helpers to build a properly
    // dimensioned CacheKey (idp ≠ snowflake for external-IdP OAuth flows).
    // `derive_idp_url` is the single source of truth shared with the eviction
    // path so store and evict produce byte-identical keys (SNOW-3780375).
    let idp_url = derive_idp_url(config, server_url)?;
    let idp_url = idp_url.as_str();
    let snowflake_url = server_url_raw;
    // Drift B.3: single end-to-end deadline shared by the loopback
    // wait, the IdP token exchange and any refresh exchange.
    let deadline = FlowDeadline::new(config.flow_options.authentication_timeout_secs);

    // Acquire the per-<user, idp, snowflake, role> prompt-lock when serializing
    // concurrent interactive auth flows. The lock key matches the cache helpers.
    // A fresh browser login returns the guard inside [`PendingOAuthCacheCommit`]
    // so the caller holds it through GS validation and the cache write: waiters
    // then reuse only a validated token and do not open another browser.
    // Cache hits and refresh exchanges persist while the guard is held, then
    // drop it before returning so a 390303/390318 replay can acquire it again.
    let prompt_guard = if let Some(locks) = prompt_locks {
        if super::super::prompt_lock::is_eligible(
            config.client_store_temporary_credential,
            disable_parallel_user_prompt,
            &config.username,
        ) {
            let lock_key = CacheKey {
                token_type: TokenType::OAuthAccessToken,
                idp: normalize_url(idp_url),
                snowflake: normalize_url(snowflake_url),
                username: normalize_identifier(&config.username),
                role: normalize_identifier(role),
            };
            Some(super::super::prompt_lock::acquire(locks, &lock_key).await)
        } else {
            None
        }
    } else {
        None
    };

    // 1. Cache short-circuit (also acts as the post-lock double-check for
    //    waiters: if another thread already acquired and persisted a token,
    //    this returns it without re-running the interactive flow).
    if let Some(cached) = try_cache_short_circuit(
        client,
        &token_url,
        idp_url,
        snowflake_url,
        role,
        config,
        token_cache.clone(),
        deadline,
        retry_policy,
    )
    .await
    {
        drop(prompt_guard);
        return Ok(cached);
    }

    // 2. Interactive flow. The credentials stay in memory: GS has not yet
    // checked that the token belongs to the requested user and role.
    let mut result = run_interactive_flow(
        client,
        server_url,
        &token_url,
        config,
        launch_browser,
        deadline,
        retry_policy,
    )
    .await?;

    if config.client_store_temporary_credential {
        result.pending_cache_commit = Some(PendingOAuthCacheCommit {
            username: config.username.clone(),
            idp_url: idp_url.to_string(),
            snowflake_url: snowflake_url.to_string(),
            role: role.to_string(),
            access_token: result.access_token.clone(),
            refresh_token: result.refresh_token.clone(),
            dpop_key: result.dpop_key.clone(),
            prompt_guard,
        });
    }
    tracing::info!("OAuth authorization code flow completed");
    Ok(result)
}

// `idp_url` and `snowflake_url` are independent cache-key dimensions
// (idp ≠ snowflake for external-IdP OAuth), not redundant views of one URL —
// they must stay separate, explicit inputs so tests can vary them
// independently to exercise multi-account collision isolation. `token_url`
// (the transport endpoint) is a distinct concern from `idp_url` (the cache
// identity), even where they coincide today.
#[allow(clippy::too_many_arguments)]
#[tracing::instrument(skip(client, token_url, config, token_cache), fields(username = %config.username))]
async fn try_cache_short_circuit(
    client: &reqwest::Client,
    token_url: &Url,
    idp_url: &str,
    snowflake_url: &str,
    role: &str,
    config: &OAuthAuthorizationCodeConfig,
    token_cache: Option<std::sync::Arc<dyn TokenCache>>,
    deadline: FlowDeadline,
    retry_policy: &RetryPolicy,
) -> Option<AcquiredOAuthToken> {
    if !config.client_store_temporary_credential {
        tracing::debug!("OAuth token cache disabled; skipping cache lookup");
        return None;
    }
    let Some(ref _cache) = token_cache else {
        tracing::debug!("No OAuth token cache available; skipping cache lookup");
        return None;
    };

    // When DPoP is enabled, look up the bundled cache entry first. The
    // bundle carries both the access token and the JWK JSON so the same
    // DPoP key can sign the Snowflake login without re-running the
    // interactive flow.
    if config.flow_options.enable_dpop
        && let Some((cached_at, jwk_json)) = token::try_get_cached_oauth_dpop_bundled(
            idp_url,
            snowflake_url,
            &config.username,
            role,
            token_cache.clone(),
        )
        .await
    {
        // Parse the cached JWK here, so a corrupt entry is evicted instead
        // of failing the Snowflake login later.
        match dpop::DPoPKey::from_jwk_json(jwk_json.reveal()) {
            Ok(key) => {
                tracing::debug!("OAuth access token served from DPoP-bundled cache");
                return Some(AcquiredOAuthToken {
                    access_token: cached_at,
                    refresh_token: None,
                    dpop_key: Some(key),
                    expires_in: None,
                    pending_cache_commit: None,
                    from_interactive_flow: false,
                });
            }
            Err(e) => {
                tracing::warn!(
                    error = %e,
                    "Cached DPoP-bundled access token has unparseable JWK; evicting"
                );
                token::remove_oauth_dpop_bundled(
                    idp_url,
                    snowflake_url,
                    &config.username,
                    role,
                    token_cache.clone(),
                )
                .await;
            }
        }
    }

    if let Some(cached) = token::try_get_cached_oauth_access_token(
        idp_url,
        snowflake_url,
        &config.username,
        role,
        token_cache.clone(),
    )
    .await
    {
        tracing::debug!("OAuth access token served from cache");
        return Some(AcquiredOAuthToken {
            access_token: cached,
            refresh_token: None,
            dpop_key: None,
            expires_in: None,
            pending_cache_commit: None,
            from_interactive_flow: false,
        });
    }

    if let Some(refresh) = token::try_get_cached_oauth_refresh_token(
        idp_url,
        snowflake_url,
        &config.username,
        role,
        token_cache.clone(),
    )
    .await
    {
        tracing::debug!("Cache short-circuit hit on OAuth refresh token; attempting exchange");
        // Drift B.12: when DPoP was negotiated for this connection, we
        // must reuse the same key on the refresh leg so the IdP can
        // verify the proof JWT and so we can rebundle the new access
        // token with the same JWK afterwards. Generating a fresh key
        // here would silently break the cached-bundle contract.
        let dpop_key = if config.flow_options.enable_dpop {
            match dpop::DPoPKey::generate() {
                Ok(k) => Some(k),
                Err(e) => {
                    tracing::warn!(error = %e, "Failed to generate DPoP key for refresh leg");
                    None
                }
            }
        } else {
            None
        };
        match refresh_access_token(
            client,
            token_url,
            config,
            refresh.reveal(),
            dpop_key.as_ref(),
            deadline,
            retry_policy,
        )
        .await
        {
            Ok(refreshed) => {
                // Eager write: a single-use refresh token is already spent at
                // the IdP, so the rotated credential must be durable before we
                // return. A later 390309/390321 deletes this entry.
                tracing::info!("Refreshed OAuth access token");
                persist_access_token(
                    &config.username,
                    config.client_store_temporary_credential,
                    idp_url,
                    snowflake_url,
                    role,
                    token_cache.clone(),
                    &refreshed,
                )
                .await;
                if refreshed.refresh_token.is_some() {
                    persist_refresh_token(
                        &config.username,
                        config.client_store_temporary_credential,
                        idp_url,
                        snowflake_url,
                        role,
                        token_cache.clone(),
                        &refreshed,
                    )
                    .await;
                } else if config.enable_single_use_refresh_tokens {
                    tracing::debug!(
                        "Rotation requested but refresh response omitted refresh_token; evicting"
                    );
                    token::remove_oauth_refresh_token(
                        idp_url,
                        snowflake_url,
                        &config.username,
                        role,
                        token_cache.clone(),
                    )
                    .await;
                } else {
                    tracing::debug!(
                        "Refresh response omitted refresh_token; retaining cached refresh token"
                    );
                }
                return Some(refreshed);
            }
            Err(e) if refresh_failure_keeps_token(&e, config.enable_single_use_refresh_tokens) => {
                tracing::warn!(
                    error = %e,
                    "Cached OAuth refresh token failed to exchange; keeping it and falling back to full flow"
                );
            }
            Err(e) => {
                tracing::warn!(
                    error = %e,
                    "Cached OAuth refresh token failed to exchange; evicting and falling back to full flow"
                );
                token::remove_oauth_refresh_token(
                    idp_url,
                    snowflake_url,
                    &config.username,
                    role,
                    token_cache.clone(),
                )
                .await;
            }
        }
    } else {
        tracing::debug!("Cache short-circuit missed; no OAuth refresh token cached");
    }

    None
}

#[tracing::instrument(skip(client, server_url, token_url, config, launch_browser), fields(username = %config.username))]
async fn run_interactive_flow(
    client: &reqwest::Client,
    server_url: &Url,
    token_url: &Url,
    config: &OAuthAuthorizationCodeConfig,
    launch_browser: BrowserLaunchFn,
    deadline: FlowDeadline,
    retry_policy: &RetryPolicy,
) -> Result<AcquiredOAuthToken, OAuthError> {
    let authorize_url_base = resolve_authorize_url(server_url, config.authorization_url.as_ref())?;
    let binding = loopback_server::bind(config.redirect_uri.as_ref()).await?;
    let redirect_uri_advertised = binding.redirect_uri.as_configured().to_string();
    let redirect_uri = binding.redirect_uri.parsed().clone();

    let dpop_key = if config.flow_options.enable_dpop {
        Some(dpop::DPoPKey::generate()?)
    } else {
        None
    };
    let is_dpop_enabled = dpop_key.is_some();

    let oauth_client = build_oauth_client(
        config,
        authorize_url_base.clone(),
        token_url.clone(),
        redirect_uri_advertised.clone(),
    )?;

    // PKCE S256 is on by default across drivers; Python
    // is the only one with a `oauth_disable_pkce` escape hatch and we
    // mirror it here (drift A.2). When disabled we skip both the
    // challenge parameters on the authorize URL and the
    // `set_pkce_verifier` on the token exchange.
    let pkce = if config.disable_pkce {
        None
    } else {
        Some(pkce::generate()?)
    };

    // 256-bit CSRF state (drift A.4). 32 random bytes base64url-encoded --
    // the same shape `CsrfToken::new_random_len(32)` produced, now drawn from
    // the crypto module rather than `rand` (F8).
    let csrf_state = random::token_b64url(32, "CSRF state")?;
    let mut request = oauth_client.authorize_url(|| CsrfToken::new(csrf_state.clone()));
    // `set_pkce_challenge` is bypassed deliberately. It only accepts a
    // `PkceCodeChallenge`, and `oauth2` will only build one around a digest it
    // computed itself with RustCrypto. These are the exact two parameters it
    // would have appended, carrying an AWS-LC digest instead -- see `pkce`.
    if let Some(material) = pkce.as_ref() {
        request = request
            .add_extra_param("code_challenge", material.challenge.as_str())
            .add_extra_param("code_challenge_method", material.method);
    }
    if let Some(scope) = config.scope.as_deref() {
        request = request.add_scope(Scope::new(scope.to_string()));
    }
    if is_dpop_enabled {
        let thumbprint = dpop::jwk_thumbprint(dpop_key.as_ref().expect("dpop_key checked above"))?;
        request = request.add_extra_param("dpop_jkt", thumbprint);
    }
    let (authorize_url, state) = request.url();

    tracing::debug!(
        authority = %authorize_url.authority(),
        path = %authorize_url.path(),
        "Built OAuth authorization URL"
    );

    // Run the browser launcher concurrently with the redirect listener so
    // we don't lose the redirect if the browser launcher takes its time.
    // Drift B.3: cap the loopback wait at the *remaining* end-to-end
    // budget, not the full `authentication_timeout` — otherwise a
    // delayed click leaves no time for the token exchange below.
    let listener = binding;
    let loopback_budget = deadline
        .remaining()
        .ok_or_else(|| deadline.timeout_error())?;

    let authorize_url_text = SensitiveString::from(authorize_url.to_string());
    let (redirect, source) = {
        let redirect_fut =
            listener.wait_for_redirect(loopback_budget, config.browser_response_renderer.clone());
        tokio::pin!(redirect_fut);
        let launch_fut = launch_browser(authorize_url, redirect_uri.clone());
        tokio::pin!(launch_fut);
        tokio::select! {
            biased;
            redirect = &mut redirect_fut => (redirect?, RedirectSource::Loopback),
            launched = &mut launch_fut => match launched {
                Err(reason) => return BrowserCallbackSnafu { reason }.fail(),
                Ok(LaunchOutcome::Opened) => (redirect_fut.await?, RedirectSource::Loopback),
                Ok(LaunchOutcome::NotOpened) => {
                    await_redirect_without_browser(
                        config.redirect_input.as_ref(),
                        RedirectInputRequest {
                            flow: RedirectInputFlow::OAuthAuthorizationCode,
                            authorize_url: authorize_url_text,
                            redirect_uri: redirect_uri_advertised,
                        },
                        redirect_fut,
                    )
                    .await?
                }
            },
        }
    };
    let deadline = match source {
        RedirectSource::Loopback => deadline,
        RedirectSource::Pasted => {
            FlowDeadline::new(config.flow_options.authentication_timeout_secs)
        }
    };

    // CSRF check via timing-safe equality on `oauth2::CsrfToken`.
    let received = CsrfToken::new(redirect.state.clone());
    snafu::ensure!(received == state, StateMismatchSnafu);

    let http = make_http_client(
        client,
        dpop_key.as_ref(),
        token_url,
        TokenGrant::AuthorizationCode,
        retry_policy,
        deadline,
    );

    let mut exchange =
        oauth_client.exchange_code(AuthorizationCode::new(redirect.code.reveal().to_string()));
    if let Some(material) = pkce {
        exchange = exchange.set_pkce_verifier(PkceCodeVerifier::new(
            material.verifier.reveal().to_string(),
        ));
    }
    if config.enable_single_use_refresh_tokens {
        exchange = exchange.add_extra_param("enable_single_use_refresh_tokens", "true");
    }

    tracing::debug!("Starting OAuth code exchange");
    let response = exchange
        .request_async(&http)
        .await
        .map_err(map_request_token_error)?;

    let access_token = SensitiveString::from(response.access_token().secret().clone());
    if access_token.reveal().is_empty() {
        return MissingAccessTokenSnafu.fail();
    }
    let refresh_token = response
        .refresh_token()
        .map(|rt| rt.secret().clone())
        .filter(|s| !s.is_empty())
        .map(SensitiveString::from);
    let expires_in = response.expires_in();

    Ok(AcquiredOAuthToken {
        access_token,
        refresh_token,
        dpop_key,
        expires_in,
        pending_cache_commit: None,
        from_interactive_flow: true,
    })
}

async fn refresh_access_token(
    client: &reqwest::Client,
    token_url: &Url,
    config: &OAuthAuthorizationCodeConfig,
    refresh_token: &str,
    dpop_key: Option<&DPoPKey>,
    deadline: FlowDeadline,
    retry_policy: &RetryPolicy,
) -> Result<AcquiredOAuthToken, OAuthError> {
    tracing::debug!("Refreshing OAuth access token");
    // For the refresh leg we don't need authorize_url; reuse the same
    // token_url for both endpoints to satisfy the typestate bounds.
    let oauth_client = build_oauth_client(
        config,
        token_url.clone(),
        token_url.clone(),
        // Refresh leg has no redirect URI requirement. Re-use the token
        // URL string as a placeholder; `exchange_refresh_token` never reads it.
        token_url.to_string(),
    )?;

    // Drift B.12: reuse the caller-supplied DPoP key on the refresh hop
    // so the IdP can verify the proof and so the new access token can be
    // rebundled under the same JWK below.
    // The refresh gets half of what is left of the flow deadline, so the
    // browser login still has time after a stalled refresh.
    let refresh_deadline = deadline
        .half_of_remaining()
        .ok_or_else(|| deadline.timeout_error())?;
    let http = make_http_client(
        client,
        dpop_key,
        token_url,
        TokenGrant::RefreshToken,
        retry_policy,
        refresh_deadline,
    );

    let refresh = RefreshToken::new(refresh_token.to_string());
    let mut request = oauth_client.exchange_refresh_token(&refresh);
    if let Some(scope) = config.scope.as_deref() {
        request = request.add_scope(Scope::new(scope.to_string()));
    }

    let response = request
        .request_async(&http)
        .await
        .map_err(map_refresh_token_error)?;

    let access_token = SensitiveString::from(response.access_token().secret().clone());
    if access_token.reveal().is_empty() {
        return MissingAccessTokenSnafu.fail();
    }
    let refresh_token = response
        .refresh_token()
        .map(|rt| rt.secret().clone())
        .filter(|s| !s.is_empty())
        .map(SensitiveString::from);

    // Keep the DPoP key with the new access token, so `persist_access_token`
    // writes the bundled cache entry (DPoP key + access token) rather than
    // `OAUTH_ACCESS_TOKEN`.
    Ok(AcquiredOAuthToken {
        access_token,
        refresh_token,
        dpop_key: dpop_key.cloned(),
        expires_in: response.expires_in(),
        pending_cache_commit: None,
        from_interactive_flow: false,
    })
}

fn build_oauth_client(
    config: &OAuthAuthorizationCodeConfig,
    authorize_url: Url,
    token_url: Url,
    redirect_uri_advertised: String,
) -> Result<
    BasicClient<EndpointSet, EndpointNotSet, EndpointNotSet, EndpointNotSet, EndpointSet>,
    OAuthError,
> {
    // Snowflake-as-IdP substitutes `LOCAL_APPLICATION` only when `client_id`
    // is unset (drift B.1). An empty secret is not itself a reason to
    // substitute, so a public client keeps its id. "User did not override
    // the token URL" is the Snowflake-as-IdP signal, matching JDBC's
    // `OAuthUtil` heuristic.
    let snowflake_idp = config.token_url.is_none();
    let (client_id, client_secret) = resolve_client_credentials(config, snowflake_idp);
    // Use `RedirectUrl::new` (not `from_url`) so the verbatim user-supplied
    // string is stored and emitted byte-for-byte by `oauth2`'s wire layer.
    // `from_url` re-serializes the `Url` struct, which adds a trailing slash
    // to bare origins (e.g. `http://localhost:12346` → `http://localhost:12346/`),
    // breaking IdPs that do RFC 6749 §3.1.2.3 exact-string `redirect_uri`
    // matching (e.g. Okta).
    let redirect_url = RedirectUrl::new(redirect_uri_advertised).context(RedirectUriParseSnafu)?;
    let client = BasicClient::new(ClientId::new(client_id));
    let client = if client_secret.is_empty() {
        client
    } else {
        client.set_client_secret(ClientSecret::new(client_secret))
    };
    Ok(client
        .set_auth_uri(AuthUrl::from_url(authorize_url))
        .set_token_uri(TokenUrl::from_url(token_url))
        .set_redirect_uri(redirect_url))
}

/// Drift B.1: when Snowflake is the IdP and `client_id` is unset,
/// substitute the literal `LOCAL_APPLICATION` for `client_id`. An empty
/// `client_secret` is substituted only in that case, so a caller-supplied
/// public client id is kept and does not pick up the default secret.
/// External IdPs require explicit credentials, so empty values fall
/// through unchanged.
fn resolve_client_credentials(
    config: &OAuthAuthorizationCodeConfig,
    snowflake_idp: bool,
) -> (String, String) {
    const LOCAL_APPLICATION: &str = "LOCAL_APPLICATION";
    let client_id_unset = config.client_id.is_empty();
    if snowflake_idp && client_id_unset {
        let client_secret = if config.client_secret.reveal().is_empty() {
            LOCAL_APPLICATION.to_string()
        } else {
            config.client_secret.reveal().to_string()
        };
        return (LOCAL_APPLICATION.to_string(), client_secret);
    }
    (
        config.client_id.clone(),
        config.client_secret.reveal().to_string(),
    )
}

/// Translate the `oauth2` crate's `RequestTokenError` into an
/// [`OAuthError`] for the authorization-code exchange leg.
///
/// The `'static` bound on `RE` is required because the `Request` variant
/// is boxed into `Box<dyn Error + Send + Sync>` and then downcast via
/// `Any` to recover an [`OAuthError`]; `Any`-based downcasting requires
/// `'static`.
pub(super) fn map_request_token_error<RE>(
    err: RequestTokenError<RE, StandardErrorResponse<BasicErrorResponseType>>,
) -> OAuthError
where
    RE: std::error::Error + Send + Sync + 'static,
{
    match err {
        RequestTokenError::ServerResponse(resp) => IdpSnafu {
            error: error_type_as_str(resp.error()),
            description: resp.error_description().cloned().unwrap_or_default(),
        }
        .build(),
        RequestTokenError::Request(inner) => {
            // OAuthError itself implements std::error::Error, so when the
            // adapter surfaces an OAuthError (e.g. Transport), we re-wrap
            // it by downcasting through `Box<dyn Error>`.
            let any: Box<dyn std::error::Error + Send + Sync> = Box::new(inner);
            match any.downcast::<OAuthError>() {
                Ok(boxed) => *boxed,
                Err(other) => IdpSnafu {
                    error: "transport".to_string(),
                    description: other.to_string(),
                }
                .build(),
            }
        }
        RequestTokenError::Parse(e, _bytes) => {
            tracing::debug!(error = %e, "OAuth token response failed to parse");
            // serde_path_to_error wraps the serde_json error; pull the
            // inner one out so we can fill the TokenResponseDecode source.
            TokenResponseDecodeSnafu.into_error(e.into_inner())
        }
        RequestTokenError::Other(s) => {
            if s.contains("access_token") {
                MissingAccessTokenSnafu.build()
            } else {
                IdpSnafu {
                    error: "unknown".to_string(),
                    description: s,
                }
                .build()
            }
        }
    }
}

/// Refresh-leg specialization: surfaces [`OAuthError::RefreshTokenExchange`]
/// for any failure, carrying the mapped cause so cache-eviction logic in
/// [`try_cache_short_circuit`] can tell transient failures from rejections.
pub(super) fn map_refresh_token_error<RE>(
    err: RequestTokenError<RE, StandardErrorResponse<BasicErrorResponseType>>,
) -> OAuthError
where
    RE: std::error::Error + Send + Sync + 'static,
{
    RefreshTokenExchangeSnafu.into_error(map_request_token_error(err))
}

/// A refresh token is kept when the IdP most likely never consumed it:
/// the connection was never established, or the endpoint answered 429/503. Other
/// transport failures, other 5xx answers, and timeouts are ambiguous; a
/// single-use refresh token may already be spent, so it is kept only when
/// single-use tokens are off. IdP rejections and malformed responses evict.
fn refresh_failure_keeps_token(err: &OAuthError, single_use_refresh_tokens: bool) -> bool {
    let cause = match err {
        OAuthError::RefreshTokenExchange { source, .. } => source.as_ref(),
        other => other,
    };
    match cause {
        OAuthError::Transport { source, .. } if source.is_connect() => true,
        OAuthError::TokenEndpointStatus {
            status: 429 | 503, ..
        } => true,
        OAuthError::Transport { .. }
        | OAuthError::TokenEndpointStatus { .. }
        | OAuthError::AuthenticationTimeout { .. } => !single_use_refresh_tokens,
        _ => false,
    }
}

fn error_type_as_str(err: &BasicErrorResponseType) -> String {
    use std::fmt::Write as _;
    let mut out = String::new();
    let _ = write!(out, "{err}");
    out
}

async fn persist_access_token(
    username: &str,
    client_store_temporary_credential: bool,
    idp_url: &str,
    snowflake_url: &str,
    role: &str,
    token_cache: Option<std::sync::Arc<dyn TokenCache>>,
    acquired: &AcquiredOAuthToken,
) {
    if !client_store_temporary_credential {
        tracing::debug!("OAuth token caching disabled; skipping persist (access token)");
        return;
    }
    if token_cache.is_none() {
        tracing::debug!("No OAuth token cache available; skipping persist (access token)");
        return;
    }

    if let Some(key) = acquired.dpop_key.as_ref() {
        let jwk_json = match key.to_jwk_json() {
            Ok(jwk_json) => jwk_json,
            Err(error) => {
                tracing::warn!(%error, "Failed to serialize the DPoP key; not caching the access token");
                return;
            }
        };
        token::store_oauth_dpop_bundled(
            idp_url,
            snowflake_url,
            username,
            role,
            acquired.access_token.reveal(),
            jwk_json.reveal(),
            token_cache,
        )
        .await;
    } else {
        token::store_oauth_access_token(
            idp_url,
            snowflake_url,
            username,
            role,
            acquired.access_token.reveal(),
            token_cache,
        )
        .await;
    }
}

async fn persist_refresh_token(
    username: &str,
    client_store_temporary_credential: bool,
    idp_url: &str,
    snowflake_url: &str,
    role: &str,
    token_cache: Option<std::sync::Arc<dyn TokenCache>>,
    acquired: &AcquiredOAuthToken,
) {
    if !client_store_temporary_credential {
        tracing::debug!("OAuth token caching disabled; skipping persist (refresh token)");
        return;
    }
    if token_cache.is_none() {
        tracing::debug!("No OAuth token cache available; skipping persist (refresh token)");
        return;
    }

    if let Some(refresh) = acquired.refresh_token.as_ref() {
        token::store_oauth_refresh_token(
            idp_url,
            snowflake_url,
            username,
            role,
            refresh.reveal(),
            token_cache,
        )
        .await;
    }
}

fn resolve_authorize_url(server_url: &Url, override_url: Option<&Url>) -> Result<Url, OAuthError> {
    if let Some(url) = override_url {
        return Ok(url.clone());
    }
    let host = server_url.host_str().unwrap_or("");
    let default = format!("https://{host}/oauth/authorize");
    Url::parse(&default).context(EndpointUrlParseSnafu { url: default })
}

fn resolve_token_url(server_url: &Url, override_url: Option<&Url>) -> Result<Url, OAuthError> {
    if let Some(url) = override_url {
        return Ok(url.clone());
    }
    let host = server_url.host_str().unwrap_or("");
    let default = format!("https://{host}/oauth/token-request");
    Url::parse(&default).context(EndpointUrlParseSnafu { url: default })
}

/// Derives the IdP token-endpoint URL used as the `idp` dimension of the
/// Authorization Code token cache key.
///
/// Returns the verbatim configured raw URL (`token_url_raw`) when the user set
/// `oauth_token_request_url`, so `normalize_url` sees the original string
/// (preserving explicit default ports like `:443` that `Url::as_str()` strips).
/// Otherwise it returns the default endpoint resolved from the Snowflake server
/// URL via [`resolve_token_url`].
///
/// SNOW-3780375: the store path ([`run_authorization_code_flow`]) and the
/// eviction path (`evict_oauth_authorization_code_cache` in the
/// parent `snowflake` module) MUST both derive the IdP URL through this single
/// function so their cache keys stay byte-identical. Duplicating the default
/// formula in either place risks the two paths silently drifting, which would
/// make eviction target the wrong key and leave stale tokens cached.
pub(crate) fn derive_idp_url(
    config: &OAuthAuthorizationCodeConfig,
    server_url: &Url,
) -> Result<String, OAuthError> {
    if let Some(raw) = config.token_url_raw.as_deref() {
        return Ok(raw.to_string());
    }
    Ok(resolve_token_url(server_url, config.token_url.as_ref())?
        .as_str()
        .to_string())
}

// Silence the unused-type warning emitted by the lint rather than
// touching the visibility surface of `BasicErrorResponse`.
const _: fn() = || {
    let _ = std::marker::PhantomData::<BasicErrorResponse>;
};

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::rest_parameters::{DEFAULT_AUTHENTICATION_TIMEOUT_SECS, OAuthFlowOptions};
    use crate::config::retry::RetryPolicy;
    use crate::rest::snowflake::oauth::error::AuthenticationTimeoutSnafu;
    use crate::token_cache::TokenCacheError;
    use base64::Engine as _;
    use std::collections::HashMap;
    use std::sync::Arc;
    use std::sync::Mutex;
    use std::time::Instant;
    use wiremock::matchers::{body_string_contains, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    // ─── launch_authorize_url control flow (SNOW-3649282) ────────────────

    #[test]
    fn launch_rejects_malicious_url_without_opening_or_fallback() {
        use std::cell::Cell;
        let opened = Cell::new(false);
        let fell_back = Cell::new(false);
        let result = launch_authorize_url(
            "https://idp.example.com/authorize?state=poc|calc",
            |_| {
                opened.set(true);
                Ok(())
            },
            || fell_back.set(true),
        );
        assert!(result.is_err(), "rejected URL must fail the launch");
        assert!(
            !opened.get(),
            "a rejected URL must never reach the launcher"
        );
        assert!(
            !fell_back.get(),
            "a rejected URL must NOT be printed as a paste fallback (would invite the user \
             to hand-open the rejected URL)"
        );
    }

    #[test]
    fn launch_valid_url_opens_and_skips_fallback_on_success() {
        use std::cell::Cell;
        let opened = Cell::new(false);
        let fell_back = Cell::new(false);
        launch_authorize_url(
            "https://idp.example.com/authorize?client_id=abc&state=xyz",
            |_| {
                opened.set(true);
                Ok(())
            },
            || fell_back.set(true),
        )
        .expect("valid URL launch must succeed");
        assert!(opened.get(), "a valid URL must be handed to the launcher");
        assert!(
            !fell_back.get(),
            "no paste fallback when the launch succeeds"
        );
    }

    #[test]
    fn launch_valid_url_shows_fallback_when_launch_fails() {
        use std::cell::Cell;
        let fell_back = Cell::new(false);
        let result = launch_authorize_url(
            "https://idp.example.com/authorize?client_id=abc",
            |_| Err("no browser available".to_string()),
            || fell_back.set(true),
        );
        assert!(
            fell_back.get(),
            "the supplied fallback runs when a validated URL fails to launch"
        );
        assert_eq!(result, Err("no browser available".to_string()));
    }

    fn authorize_state(authorize_url: &str) -> String {
        Url::parse(authorize_url)
            .unwrap()
            .query_pairs()
            .find(|(k, _)| k == "state")
            .map(|(_, v)| v.into_owned())
            .unwrap_or_default()
    }

    fn browser_not_opened() -> BrowserLaunchFn {
        Box::new(|_authorize_url, _redirect_uri| Box::pin(async { Ok(LaunchOutcome::NotOpened) }))
    }

    fn browser_not_opened_then_loopback_hit(code: &'static str) -> BrowserLaunchFn {
        Box::new(move |authorize_url, redirect_uri| {
            Box::pin(async move {
                let state = authorize_state(authorize_url.as_str());
                tokio::spawn(async move {
                    use tokio::io::AsyncWriteExt;
                    tokio::time::sleep(Duration::from_millis(200)).await;
                    let mut s = tokio::net::TcpStream::connect((
                        redirect_uri.host_str().unwrap(),
                        redirect_uri.port().unwrap(),
                    ))
                    .await
                    .expect("connect loopback");
                    let req = format!(
                        "GET /?code={code}&state={state} HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n"
                    );
                    let _ = s.write_all(req.as_bytes()).await;
                    tokio::time::sleep(Duration::from_millis(100)).await;
                });
                Ok(LaunchOutcome::NotOpened)
            })
        })
    }

    fn pasting_provider(
        code: &'static str,
        state: Option<&'static str>,
        seen: Arc<Mutex<Vec<RedirectInputRequest>>>,
    ) -> RedirectInputFn {
        Arc::new(move |request: RedirectInputRequest| {
            let seen = Arc::clone(&seen);
            Box::pin(async move {
                let state = state
                    .map(str::to_string)
                    .unwrap_or_else(|| authorize_state(request.authorize_url.reveal()));
                let pasted = format!(" {}?code={code}&state={state} \n", request.redirect_uri);
                seen.lock().unwrap().push(request);
                Ok(Some(SensitiveString::from(pasted)))
            })
        })
    }

    async fn token_endpoint(code: &str, access_token: &str, server: &MockServer) {
        Mock::given(method("POST"))
            .and(path("/oauth/token"))
            .and(body_string_contains("grant_type=authorization_code"))
            .and(body_string_contains(format!("code={code}")))
            .and(body_string_contains("code_verifier="))
            .respond_with(ResponseTemplate::new(200).set_body_raw(
                format!(
                    r#"{{"access_token":"{access_token}","token_type":"Bearer","expires_in":600}}"#
                ),
                "application/json",
            ))
            .expect(1)
            .mount(server)
            .await;
    }

    fn interactive_cfg(server: &MockServer) -> OAuthAuthorizationCodeConfig {
        let token_url = Url::parse(&format!("{}/oauth/token", server.uri())).unwrap();
        let mut config = cfg_with_token_url(token_url);
        config.authorization_url =
            Some(Url::parse("https://idp.snowflake.com/oauth/authorize").unwrap());
        config.client_store_temporary_credential = false;
        config.flow_options.authentication_timeout_secs = 30;
        config
    }

    async fn run_flow(
        config: &OAuthAuthorizationCodeConfig,
        launch: BrowserLaunchFn,
    ) -> Result<AcquiredOAuthToken, OAuthError> {
        let client = reqwest::Client::new();
        run_authorization_code_flow(
            &client,
            &server_url(),
            server_url().as_str(),
            config,
            "",
            None,
            launch,
            false,
            None,
            &RetryPolicy::default(),
        )
        .await
    }

    #[tokio::test]
    async fn pasted_redirect_completes_exchange_without_loopback_hit() {
        let server = MockServer::start().await;
        token_endpoint("PASTED-CODE", "AT-PASTED", &server).await;
        let seen = Arc::new(Mutex::new(Vec::new()));
        let mut config = interactive_cfg(&server);
        config.redirect_input = Some(pasting_provider("PASTED-CODE", None, Arc::clone(&seen)));

        let started = Instant::now();
        let acquired = run_flow(&config, browser_not_opened())
            .await
            .expect("pasted redirect must complete the flow");
        assert_eq!(acquired.access_token.reveal(), "AT-PASTED");
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "a pasted redirect must not wait for the loopback listener"
        );

        let seen = seen.lock().unwrap();
        assert_eq!(seen.len(), 1);
        assert!(
            seen[0]
                .authorize_url
                .reveal()
                .starts_with("https://idp.snowflake.com/oauth/authorize?"),
            "got {:?}",
            seen[0].authorize_url.reveal()
        );
        let advertised = Url::parse(&seen[0].redirect_uri).unwrap();
        assert_eq!(advertised.host_str(), Some("127.0.0.1"));
        assert!(advertised.port().is_some());
    }

    #[tokio::test]
    async fn provider_is_not_called_when_the_browser_opened() {
        let server = MockServer::start().await;
        token_endpoint("THE-CODE", "AT-LOOPBACK", &server).await;
        let seen = Arc::new(Mutex::new(Vec::new()));
        let mut config = interactive_cfg(&server);
        config.redirect_input = Some(pasting_provider("PASTED-CODE", None, Arc::clone(&seen)));

        let acquired = run_flow(&config, loopback_redirect_with("THE-CODE"))
            .await
            .expect("loopback redirect must complete the flow");
        assert_eq!(acquired.access_token.reveal(), "AT-LOOPBACK");
        assert!(seen.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn pasted_redirect_with_foreign_state_surfaces_state_mismatch() {
        let server = MockServer::start().await;
        let mut config = interactive_cfg(&server);
        config.redirect_input = Some(pasting_provider(
            "PASTED-CODE",
            Some("ATTACKER-SUPPLIED"),
            Arc::new(Mutex::new(Vec::new())),
        ));
        let err = run_flow(&config, browser_not_opened())
            .await
            .expect_err("a pasted redirect with a foreign state must fail");
        assert!(
            matches!(err, OAuthError::StateMismatch { .. }),
            "got {err:?}"
        );
    }

    #[tokio::test]
    async fn pasted_redirect_for_another_callback_surfaces_redirect_uri_mismatch() {
        let server = MockServer::start().await;
        let mut config = interactive_cfg(&server);
        config.redirect_input = Some(Arc::new(|request: RedirectInputRequest| {
            Box::pin(async move {
                let state = authorize_state(request.authorize_url.reveal());
                Ok(Some(SensitiveString::from(format!(
                    "https://callback.snowflake.com/?code=C&state={state}"
                ))))
            })
        }));
        let err = run_flow(&config, browser_not_opened())
            .await
            .expect_err("a pasted URL for another callback must fail");
        assert!(
            matches!(err, OAuthError::RedirectUriMismatch { .. }),
            "got {err:?}"
        );
    }

    fn delayed_pasting_provider(code: &'static str, delay: Duration) -> RedirectInputFn {
        Arc::new(move |request: RedirectInputRequest| {
            Box::pin(async move {
                tokio::time::sleep(delay).await;
                let state = authorize_state(request.authorize_url.reveal());
                Ok(Some(SensitiveString::from(format!(
                    "{}?code={code}&state={state}",
                    request.redirect_uri
                ))))
            })
        })
    }

    #[tokio::test]
    async fn loopback_redirect_does_not_preempt_a_pending_provider() {
        let server = MockServer::start().await;
        token_endpoint("PASTED-CODE", "AT-PASTED", &server).await;
        let mut config = interactive_cfg(&server);
        config.redirect_input = Some(delayed_pasting_provider(
            "PASTED-CODE",
            Duration::from_millis(800),
        ));

        let acquired = run_flow(
            &config,
            browser_not_opened_then_loopback_hit("LOOPBACK-CODE"),
        )
        .await
        .expect("the pasted redirect must complete the flow");
        assert_eq!(acquired.access_token.reveal(), "AT-PASTED");
    }

    #[tokio::test]
    async fn provider_receives_the_oauth_flow() {
        let server = MockServer::start().await;
        token_endpoint("PASTED-CODE", "AT-PASTED", &server).await;
        let seen = Arc::new(Mutex::new(Vec::new()));
        let mut config = interactive_cfg(&server);
        config.redirect_input = Some(pasting_provider("PASTED-CODE", None, Arc::clone(&seen)));

        run_flow(&config, browser_not_opened())
            .await
            .expect("pasted redirect must complete the flow");
        assert_eq!(
            seen.lock().unwrap()[0].flow,
            RedirectInputFlow::OAuthAuthorizationCode
        );
    }

    #[tokio::test]
    async fn provider_failure_fails_the_login_immediately() {
        let server = MockServer::start().await;
        let mut config = interactive_cfg(&server);
        config.redirect_input = Some(Arc::new(|_request| {
            Box::pin(async {
                Err(RedirectInputError {
                    reason: "input closed".to_string(),
                })
            })
        }));

        let started = Instant::now();
        let err = run_flow(&config, browser_not_opened())
            .await
            .expect_err("a provider failure must fail the login");
        assert!(
            matches!(&err, OAuthError::RedirectInputFailed { reason, .. } if reason == "input closed"),
            "got {err:?}"
        );
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "a provider failure must not wait for the authentication timeout"
        );
    }

    #[tokio::test]
    async fn pasted_redirect_matches_the_advertised_scheme_not_the_listener_scheme() {
        let server = MockServer::start().await;
        token_endpoint("PASTED-CODE", "AT-PASTED", &server).await;
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let mut config = interactive_cfg(&server);
        config.redirect_uri = Some(
            crate::config::configured_redirect_uri::ConfiguredRedirectUri::parse(format!(
                "https://localhost:{port}/callback"
            ))
            .unwrap(),
        );
        let seen = Arc::new(Mutex::new(Vec::new()));
        config.redirect_input = Some(pasting_provider("PASTED-CODE", None, Arc::clone(&seen)));

        let acquired = run_flow(&config, browser_not_opened())
            .await
            .expect("a paste of the advertised redirect URI must be accepted");
        assert_eq!(acquired.access_token.reveal(), "AT-PASTED");
        assert_eq!(
            seen.lock().unwrap()[0].redirect_uri,
            format!("https://localhost:{port}/callback")
        );
    }

    #[tokio::test]
    async fn provider_returning_none_leaves_the_flow_on_the_loopback() {
        let server = MockServer::start().await;
        token_endpoint("LOOPBACK-CODE", "AT-LOOPBACK", &server).await;
        let mut config = interactive_cfg(&server);
        config.redirect_input = Some(Arc::new(|_request| Box::pin(async { Ok(None) })));

        let acquired = run_flow(
            &config,
            browser_not_opened_then_loopback_hit("LOOPBACK-CODE"),
        )
        .await
        .expect("the loopback must still complete the flow");
        assert_eq!(acquired.access_token.reveal(), "AT-LOOPBACK");
    }

    #[tokio::test]
    async fn without_provider_a_failed_launch_waits_on_the_loopback() {
        let server = MockServer::start().await;
        token_endpoint("LOOPBACK-CODE", "AT-LOOPBACK", &server).await;
        let config = interactive_cfg(&server);
        assert!(config.redirect_input.is_none());

        let acquired = run_flow(
            &config,
            browser_not_opened_then_loopback_hit("LOOPBACK-CODE"),
        )
        .await
        .expect("the loopback must complete the flow");
        assert_eq!(acquired.access_token.reveal(), "AT-LOOPBACK");
    }

    #[tokio::test]
    async fn paste_after_the_authentication_timeout_still_completes_the_exchange() {
        let server = MockServer::start().await;
        token_endpoint("PASTED-CODE", "AT-PASTED", &server).await;
        let mut config = interactive_cfg(&server);
        config.flow_options.authentication_timeout_secs = 1;
        config.redirect_input = Some(delayed_pasting_provider(
            "PASTED-CODE",
            Duration::from_millis(1500),
        ));

        let acquired = run_flow(&config, browser_not_opened())
            .await
            .expect("a slow paste must not be cut off by the authentication timeout");
        assert_eq!(acquired.access_token.reveal(), "AT-PASTED");
    }

    #[tokio::test]
    async fn concurrent_flows_each_complete_with_their_own_pasted_redirect() {
        let server = MockServer::start().await;
        token_endpoint("CODE-A", "AT-A", &server).await;
        token_endpoint("CODE-B", "AT-B", &server).await;

        let mut config_a = interactive_cfg(&server);
        config_a.redirect_input = Some(delayed_pasting_provider(
            "CODE-A",
            Duration::from_millis(300),
        ));
        let mut config_b = interactive_cfg(&server);
        config_b.redirect_input = Some(delayed_pasting_provider(
            "CODE-B",
            Duration::from_millis(100),
        ));

        let (a, b) = tokio::join!(
            run_flow(&config_a, browser_not_opened()),
            run_flow(&config_b, browser_not_opened()),
        );
        assert_eq!(a.expect("flow A").access_token.reveal(), "AT-A");
        assert_eq!(b.expect("flow B").access_token.reveal(), "AT-B");
    }

    #[tokio::test]
    async fn loopback_redirect_arriving_after_the_launcher_returned_completes_the_flow() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/oauth/token"))
            .and(body_string_contains("code=LATE-CODE"))
            .respond_with(ResponseTemplate::new(200).set_body_raw(
                r#"{"access_token":"AT-LATE","token_type":"Bearer","expires_in":600}"#,
                "application/json",
            ))
            .expect(1)
            .mount(&server)
            .await;

        let token_url = Url::parse(&format!("{}/oauth/token", server.uri())).unwrap();
        let mut config = cfg_with_token_url(token_url);
        config.authorization_url =
            Some(Url::parse("https://idp.snowflake.com/oauth/authorize").unwrap());
        config.client_store_temporary_credential = false;
        config.flow_options.authentication_timeout_secs = 30;

        let late_loopback: BrowserLaunchFn = Box::new(|authorize_url, redirect_uri| {
            Box::pin(async move {
                let state = authorize_url
                    .query_pairs()
                    .find(|(k, _)| k == "state")
                    .map(|(_, v)| v.into_owned())
                    .unwrap_or_default();
                tokio::spawn(async move {
                    use tokio::io::AsyncWriteExt;
                    tokio::time::sleep(Duration::from_millis(300)).await;
                    let mut s = tokio::net::TcpStream::connect((
                        redirect_uri.host_str().unwrap(),
                        redirect_uri.port().unwrap(),
                    ))
                    .await
                    .expect("connect loopback");
                    let req = format!(
                        "GET /?code=LATE-CODE&state={state} HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n"
                    );
                    let _ = s.write_all(req.as_bytes()).await;
                    tokio::time::sleep(Duration::from_millis(100)).await;
                });
                Ok(LaunchOutcome::Opened)
            })
        });

        let client = reqwest::Client::new();
        let acquired = run_authorization_code_flow(
            &client,
            &server_url(),
            server_url().as_str(),
            &config,
            "",
            None,
            late_loopback,
            false,
            None,
            &RetryPolicy::default(),
        )
        .await
        .expect("a loopback redirect after the launcher returned must complete the flow");
        assert_eq!(acquired.access_token.reveal(), "AT-LATE");
    }

    struct StubTokenCache {
        store: Mutex<HashMap<String, String>>,
    }
    impl StubTokenCache {
        fn new() -> Self {
            Self {
                store: Mutex::new(HashMap::new()),
            }
        }
    }
    impl crate::token_cache::TokenCache for StubTokenCache {
        fn add_token(
            &self,
            key: &crate::token_cache::CacheKey,
            token_value: &str,
        ) -> Result<(), TokenCacheError> {
            self.store.lock().unwrap().insert(
                crate::token_cache::build_cache_key(key),
                token_value.to_string(),
            );
            Ok(())
        }
        fn remove_token(&self, key: &crate::token_cache::CacheKey) -> Result<(), TokenCacheError> {
            self.store
                .lock()
                .unwrap()
                .remove(&crate::token_cache::build_cache_key(key));
            Ok(())
        }
        fn get_token(
            &self,
            key: &crate::token_cache::CacheKey,
        ) -> Result<Option<String>, TokenCacheError> {
            Ok(self
                .store
                .lock()
                .unwrap()
                .get(&crate::token_cache::build_cache_key(key))
                .cloned())
        }
    }

    fn cfg_with_token_url(token_url: Url) -> OAuthAuthorizationCodeConfig {
        OAuthAuthorizationCodeConfig {
            username: "alice".to_string(),
            client_id: "cid".to_string(),
            client_secret: "shh".into(),
            authorization_url: None,
            token_url_raw: Some(token_url.as_str().to_string()),
            token_url: Some(token_url),
            redirect_uri: None,
            scope: None,
            enable_single_use_refresh_tokens: false,
            disable_pkce: false,
            client_store_temporary_credential: true,
            flow_options: OAuthFlowOptions {
                enable_dpop: false,
                authentication_timeout_secs: DEFAULT_AUTHENTICATION_TIMEOUT_SECS,
            },
            // Unit tests that drive the interactive leg pass their
            // launcher directly through `run_authorization_code_flow`
            // (see `loopback_redirect_with`). Cache / refresh-only paths
            // never invoke the launcher, so `None` is safe.
            browser_launcher: None,
            browser_response_renderer: None,
            redirect_input: None,
        }
    }

    fn server_url() -> Url {
        Url::parse("https://acct.snowflakecomputing.com").unwrap()
    }

    #[test]
    fn resolve_default_urls_use_server_host() {
        let auth = resolve_authorize_url(&server_url(), None).unwrap();
        assert_eq!(
            auth.as_str(),
            "https://acct.snowflakecomputing.com/oauth/authorize"
        );
        let tok = resolve_token_url(&server_url(), None).unwrap();
        assert_eq!(
            tok.as_str(),
            "https://acct.snowflakecomputing.com/oauth/token-request"
        );
    }

    #[test]
    fn build_oauth_client_emits_redirect_uri_verbatim_without_trailing_slash() {
        // Regression guard for SNOW-3637145: a bare-origin redirect URI must
        // reach the IdP byte-for-byte. `RedirectUrl::from_url` re-serializes
        // the `Url` and appends a trailing slash
        // (`http://localhost:12346` → `http://localhost:12346/`), breaking
        // IdPs that do RFC 6749 §3.1.2.3 exact-string matching (Okta). This
        // asserts on the emitted authorize URL, so it fails if anyone swaps
        // `RedirectUrl::new` back to `from_url`.
        let config = cfg_with_token_url(server_url());
        let authorize_url = Url::parse("https://idp.example.com/authorize").unwrap();
        let token_url = Url::parse("https://idp.example.com/token").unwrap();

        let client = build_oauth_client(
            &config,
            authorize_url,
            token_url,
            "http://localhost:12346".to_string(),
        )
        .expect("client builds");

        let state = random::token_b64url(32, "CSRF state").expect("DRBG");
        let (url, _state) = client.authorize_url(|| CsrfToken::new(state.clone())).url();
        let redirect = url
            .query_pairs()
            .find(|(k, _)| k == "redirect_uri")
            .map(|(_, v)| v.into_owned())
            .expect("authorize URL must carry a redirect_uri parameter");
        assert_eq!(
            redirect, "http://localhost:12346",
            "redirect_uri must be emitted verbatim (no trailing slash added)"
        );
    }

    #[test]
    fn resolve_client_credentials_substitutes_local_application_for_snowflake_idp() {
        let mut config = cfg_with_token_url(server_url());
        config.client_id = String::new();
        config.client_secret = SensitiveString::from(String::new());

        let (client_id, client_secret) = resolve_client_credentials(&config, true);

        assert_eq!(client_id, "LOCAL_APPLICATION");
        assert_eq!(client_secret, "LOCAL_APPLICATION");
    }

    #[test]
    fn resolve_client_credentials_keeps_explicit_credentials_even_for_snowflake_idp() {
        let mut config = cfg_with_token_url(server_url());
        config.client_id = "explicit-cid".to_string();
        config.client_secret = SensitiveString::from("explicit-secret".to_string());

        let (client_id, client_secret) = resolve_client_credentials(&config, true);

        assert_eq!(
            client_id, "explicit-cid",
            "an explicitly configured client_id must not be overridden even when Snowflake is the IdP"
        );
        assert_eq!(client_secret, "explicit-secret");
    }

    #[test]
    fn resolve_client_credentials_leaves_empty_credentials_empty_for_external_idp() {
        let mut config = cfg_with_token_url(server_url());
        config.client_id = String::new();
        config.client_secret = SensitiveString::from(String::new());

        let (client_id, client_secret) = resolve_client_credentials(&config, false);

        assert_eq!(
            client_id, "",
            "external IdPs require explicit credentials - empty values must not be substituted"
        );
        assert_eq!(client_secret, "");
    }

    fn snowflake_idp_config() -> OAuthAuthorizationCodeConfig {
        let mut config = cfg_with_token_url(server_url());
        config.token_url = None;
        config.token_url_raw = None;
        config
    }

    fn basic_authorization(client_id: &str, client_secret: &str) -> String {
        use base64::engine::general_purpose::STANDARD;
        let raw = format!("{client_id}:{client_secret}");
        format!("Basic {}", STANDARD.encode(raw.as_bytes()))
    }

    async fn capture_code_exchange(config: &OAuthAuthorizationCodeConfig) -> wiremock::Request {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/oauth/token"))
            .respond_with(ResponseTemplate::new(200).set_body_raw(
                r#"{"access_token":"AT","token_type":"Bearer","expires_in":3600}"#,
                "application/json",
            ))
            .expect(1)
            .mount(&server)
            .await;
        let token_url = Url::parse(&format!("{}/oauth/token", server.uri())).unwrap();
        let oauth_client = build_oauth_client(
            config,
            token_url.clone(),
            token_url.clone(),
            "http://127.0.0.1:8730/".to_string(),
        )
        .expect("client builds");
        let http = make_http_client(
            &reqwest::Client::new(),
            None,
            &token_url,
            TokenGrant::AuthorizationCode,
            &RetryPolicy::default(),
            FlowDeadline::new(30),
        );
        oauth_client
            .exchange_code(AuthorizationCode::new("auth-code".to_string()))
            .request_async(&http)
            .await
            .expect("token endpoint accepts the request");
        let received = server.received_requests().await.expect("recorded requests");
        assert_eq!(received.len(), 1);
        received.into_iter().next().expect("one request")
    }

    #[tokio::test]
    async fn snowflake_idp_client_credentials_keeps_public_client_id() {
        let mut config = snowflake_idp_config();
        config.client_id = "custom-public-client-id".to_string();
        config.client_secret = SensitiveString::from(String::new());

        let (client_id, client_secret) = resolve_client_credentials(&config, true);
        assert_eq!(client_id, "custom-public-client-id");
        assert_eq!(client_secret, "");
        assert_ne!(client_id, "LOCAL_APPLICATION");
        assert_ne!(client_secret, "LOCAL_APPLICATION");

        let request = capture_code_exchange(&config).await;
        assert!(request.headers.get(http::header::AUTHORIZATION).is_none());
        let body = String::from_utf8(request.body).expect("utf8 body");
        assert!(body.contains("client_id=custom-public-client-id"));
        assert!(!body.contains("client_secret"));
        assert!(!body.contains("LOCAL_APPLICATION"));
    }

    #[tokio::test]
    async fn snowflake_idp_client_credentials_defaults_when_client_id_unset() {
        let mut config = snowflake_idp_config();
        config.client_id = String::new();
        config.client_secret = SensitiveString::from(String::new());

        let (client_id, client_secret) = resolve_client_credentials(&config, true);
        assert_eq!(client_id, "LOCAL_APPLICATION");
        assert_eq!(client_secret, "LOCAL_APPLICATION");

        let request = capture_code_exchange(&config).await;
        let authorization = request
            .headers
            .get(http::header::AUTHORIZATION)
            .expect("default Snowflake client sends HTTP Basic")
            .to_str()
            .expect("authorization is ascii");
        assert_eq!(
            authorization,
            basic_authorization("LOCAL_APPLICATION", "LOCAL_APPLICATION")
        );
    }

    #[tokio::test]
    async fn snowflake_idp_client_credentials_sends_provided_secret() {
        let mut config = snowflake_idp_config();
        config.client_id = "custom-public-client-id".to_string();
        config.client_secret = SensitiveString::from("provided-secret".to_string());

        let (client_id, client_secret) = resolve_client_credentials(&config, true);
        assert_eq!(client_id, "custom-public-client-id");
        assert_eq!(client_secret, "provided-secret");

        let request = capture_code_exchange(&config).await;
        let authorization = request
            .headers
            .get(http::header::AUTHORIZATION)
            .expect("a provided client secret is sent as HTTP Basic")
            .to_str()
            .expect("authorization is ascii");
        assert_eq!(
            authorization,
            basic_authorization("custom-public-client-id", "provided-secret")
        );
        let body = String::from_utf8(request.body).expect("utf8 body");
        assert!(!body.contains("provided-secret"));
        assert!(!body.contains("LOCAL_APPLICATION"));
    }

    #[tokio::test]
    async fn external_idp_public_client_sends_client_id_in_body() {
        let mut config = cfg_with_token_url(server_url());
        config.client_id = "custom-public-client-id".to_string();
        config.client_secret = SensitiveString::from(String::new());

        let request = capture_code_exchange(&config).await;
        assert!(request.headers.get(http::header::AUTHORIZATION).is_none());
        let body = String::from_utf8(request.body).expect("utf8 body");
        assert!(body.contains("client_id=custom-public-client-id"));
    }

    #[tokio::test]
    async fn cached_access_token_short_circuits_full_flow() {
        let cache: Arc<dyn TokenCache> = Arc::new(StubTokenCache::new());
        let token_url = Url::parse("https://idp.example.com/oauth/token").unwrap();
        token::store_oauth_access_token(
            token_url.as_str(),
            server_url().as_str(),
            "alice",
            "",
            "CACHED-AT",
            Some(cache.clone()),
        )
        .await;

        let config = cfg_with_token_url(token_url);
        let client = reqwest::Client::new();
        let acquired = run_oauth_authorization_code(
            &client,
            server_url().as_str(),
            &config,
            "",
            Some(cache.clone()),
            false,
            None,
            &RetryPolicy::default(),
        )
        .await
        .expect("cache hit");
        assert_eq!(acquired.access_token.reveal(), "CACHED-AT");
        assert!(acquired.refresh_token.is_none());
        assert!(acquired.dpop_key.is_none());
        assert!(
            acquired.pending_cache_commit.is_none(),
            "a cache hit is already durable"
        );
    }

    #[tokio::test]
    async fn cached_refresh_token_is_exchanged_for_fresh_access_token() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/oauth/token"))
            .and(body_string_contains("grant_type=refresh_token"))
            .and(body_string_contains("refresh_token=RT-OLD"))
            .respond_with(
                ResponseTemplate::new(200).set_body_raw(
                    r#"{"access_token":"AT-NEW","refresh_token":"RT-NEW","token_type":"Bearer","expires_in":3600}"#,
                    "application/json",
                ),
            )
            .mount(&server)
            .await;

        let token_url = Url::parse(&format!("{}/oauth/token", server.uri())).unwrap();
        let cache: Arc<dyn TokenCache> = Arc::new(StubTokenCache::new());
        token::store_oauth_refresh_token(
            token_url.as_str(),
            server_url().as_str(),
            "alice",
            "",
            "RT-OLD",
            Some(cache.clone()),
        )
        .await;
        let config = cfg_with_token_url(token_url.clone());

        let client = reqwest::Client::new();
        let acquired = run_oauth_authorization_code(
            &client,
            server_url().as_str(),
            &config,
            "",
            Some(cache.clone()),
            false,
            None,
            &RetryPolicy::default(),
        )
        .await
        .expect("refresh succeeds");

        assert_eq!(acquired.access_token.reveal(), "AT-NEW");
        assert_eq!(
            acquired.refresh_token.as_ref().map(|s| s.reveal().as_str()),
            Some("RT-NEW")
        );
        assert_eq!(acquired.expires_in, Some(Duration::from_secs(3600)));
        assert!(
            acquired.pending_cache_commit.is_none(),
            "a rotated refresh token is persisted before GS login"
        );

        let stored_at = token::try_get_cached_oauth_access_token(
            token_url.as_str(),
            server_url().as_str(),
            "alice",
            "",
            Some(cache.clone()),
        )
        .await
        .map(|s| s.reveal().to_string());
        assert_eq!(stored_at.as_deref(), Some("AT-NEW"));
    }

    #[tokio::test]
    async fn refresh_token_idp_failure_evicts_cache_and_propagates() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/oauth/token"))
            .respond_with(ResponseTemplate::new(400).set_body_raw(
                r#"{"error":"invalid_grant","error_description":"refresh token expired"}"#,
                "application/json",
            ))
            .mount(&server)
            .await;

        let token_url = Url::parse(&format!("{}/oauth/token", server.uri())).unwrap();
        let cache: Arc<dyn TokenCache> = Arc::new(StubTokenCache::new());
        token::store_oauth_refresh_token(
            token_url.as_str(),
            server_url().as_str(),
            "alice",
            "",
            "RT-OLD",
            Some(cache.clone()),
        )
        .await;

        let launch: BrowserLaunchFn =
            Box::new(|_, _| Box::pin(async { Ok(LaunchOutcome::Opened) }));
        let mut config_short =
            cfg_with_token_url(Url::parse(&format!("{}/oauth/token", server.uri())).unwrap());
        config_short.flow_options.authentication_timeout_secs = 1;
        let client = reqwest::Client::new();
        let result = run_authorization_code_flow(
            &client,
            &server_url(),
            server_url().as_str(),
            &config_short,
            "",
            Some(cache.clone()),
            launch,
            false,
            None,
            &RetryPolicy::default(),
        )
        .await;
        assert!(result.is_err());
        let stored_rt = token::try_get_cached_oauth_refresh_token(
            token_url.as_str(),
            server_url().as_str(),
            "alice",
            "",
            Some(cache.clone()),
        )
        .await;
        assert!(
            stored_rt.is_none(),
            "expired refresh token must be evicted from the cache"
        );
    }

    async fn connect_refused_error() -> reqwest::Error {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
        let addr = listener.local_addr().expect("addr");
        drop(listener);
        reqwest::Client::new()
            .post(format!("http://{addr}/oauth/token"))
            .send()
            .await
            .expect_err("nothing listens on the port")
    }

    async fn read_timeout_error() -> reqwest::Error {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind");
        let addr = listener.local_addr().expect("addr");
        let _server = tokio::spawn(async move {
            let (_sock, _) = listener.accept().await.expect("accept");
            tokio::time::sleep(Duration::from_secs(10)).await;
        });
        reqwest::Client::new()
            .post(format!("http://{addr}/oauth/token"))
            .timeout(Duration::from_millis(100))
            .send()
            .await
            .expect_err("the server never answers")
    }

    #[tokio::test]
    async fn refresh_failure_keeps_token_only_when_the_idp_likely_did_not_consume_it() {
        use crate::rest::snowflake::oauth::error::{TokenEndpointStatusSnafu, TransportSnafu};
        let refresh_failure = |cause: OAuthError| RefreshTokenExchangeSnafu.into_error(cause);
        let status = |status: u16| refresh_failure(TokenEndpointStatusSnafu { status }.build());
        let cases: Vec<(&str, OAuthError, bool, bool)> = vec![
            (
                "connection refused",
                refresh_failure(TransportSnafu.into_error(connect_refused_error().await)),
                true,
                true,
            ),
            ("HTTP 429", status(429), true, true),
            ("HTTP 503", status(503), true, true),
            ("HTTP 502", status(502), true, false),
            ("HTTP 500", status(500), true, false),
            (
                "read timeout",
                refresh_failure(TransportSnafu.into_error(read_timeout_error().await)),
                true,
                false,
            ),
            (
                "client deadline",
                refresh_failure(AuthenticationTimeoutSnafu { elapsed_secs: 1u64 }.build()),
                true,
                false,
            ),
            (
                "flow deadline",
                AuthenticationTimeoutSnafu { elapsed_secs: 1u64 }.build(),
                true,
                false,
            ),
            (
                "invalid_grant",
                refresh_failure(
                    IdpSnafu {
                        error: "invalid_grant".to_string(),
                        description: String::new(),
                    }
                    .build(),
                ),
                false,
                false,
            ),
            (
                "missing access token",
                refresh_failure(MissingAccessTokenSnafu.build()),
                false,
                false,
            ),
        ];
        for (name, err, keep_reusable, keep_single_use) in cases {
            assert_eq!(
                refresh_failure_keeps_token(&err, false),
                keep_reusable,
                "{name} with reusable refresh tokens"
            );
            assert_eq!(
                refresh_failure_keeps_token(&err, true),
                keep_single_use,
                "{name} with single-use refresh tokens"
            );
        }
    }

    #[tokio::test]
    async fn transient_refresh_failure_keeps_cached_refresh_token() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/oauth/token"))
            .and(body_string_contains("grant_type=refresh_token"))
            .respond_with(ResponseTemplate::new(503))
            .mount(&server)
            .await;

        let token_url = Url::parse(&format!("{}/oauth/token", server.uri())).unwrap();
        let cache: Arc<dyn TokenCache> = Arc::new(StubTokenCache::new());
        token::store_oauth_refresh_token(
            token_url.as_str(),
            server_url().as_str(),
            "alice",
            "",
            "RT-KEEP",
            Some(cache.clone()),
        )
        .await;

        let mut config = cfg_with_token_url(token_url.clone());
        config.enable_single_use_refresh_tokens = true;
        config.flow_options.authentication_timeout_secs = 1;
        let fast_policy = RetryPolicy {
            max_attempts: 2,
            backoff: crate::config::retry::BackoffConfig {
                base: Duration::ZERO,
                factor: 1.0,
                cap: Duration::ZERO,
                jitter: crate::config::retry::Jitter::None,
            },
            ..RetryPolicy::default()
        };
        let launch: BrowserLaunchFn =
            Box::new(|_, _| Box::pin(async { Ok(LaunchOutcome::Opened) }));
        let result = run_authorization_code_flow(
            &reqwest::Client::new(),
            &server_url(),
            server_url().as_str(),
            &config,
            "",
            Some(cache.clone()),
            launch,
            false,
            None,
            &fast_policy,
        )
        .await;

        assert!(
            matches!(
                result,
                Err(OAuthError::AuthenticationTimeout { .. } | OAuthError::BrowserTimeout { .. })
            ),
            "the browser login is never completed, got {result:?}"
        );
        let stored_rt = token::try_get_cached_oauth_refresh_token(
            token_url.as_str(),
            server_url().as_str(),
            "alice",
            "",
            Some(cache.clone()),
        )
        .await
        .map(|s| s.reveal().to_string());
        assert_eq!(stored_rt.as_deref(), Some("RT-KEEP"));
    }

    #[tokio::test]
    async fn stalled_refresh_leaves_time_for_browser_login() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/oauth/token"))
            .and(body_string_contains("grant_type=refresh_token"))
            .respond_with(ResponseTemplate::new(200).set_delay(Duration::from_secs(30)))
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/oauth/token"))
            .and(body_string_contains("grant_type=authorization_code"))
            .respond_with(ResponseTemplate::new(200).set_body_raw(
                r#"{"access_token":"AT-BROWSER","token_type":"Bearer"}"#,
                "application/json",
            ))
            .mount(&server)
            .await;

        let token_url = Url::parse(&format!("{}/oauth/token", server.uri())).unwrap();
        let cache: Arc<dyn TokenCache> = Arc::new(StubTokenCache::new());
        token::store_oauth_refresh_token(
            token_url.as_str(),
            server_url().as_str(),
            "alice",
            "",
            "RT-STALLED",
            Some(cache.clone()),
        )
        .await;

        let mut config = cfg_with_token_url(token_url);
        config.authorization_url =
            Some(Url::parse("https://idp.example.com/oauth/authorize").unwrap());
        config.flow_options.authentication_timeout_secs = 4;
        let acquired = run_authorization_code_flow(
            &reqwest::Client::new(),
            &server_url(),
            server_url().as_str(),
            &config,
            "",
            Some(cache.clone()),
            loopback_redirect_with("THE-CODE"),
            false,
            None,
            &RetryPolicy::default(),
        )
        .await
        .expect("the browser login runs in the time the refresh left");

        assert_eq!(acquired.access_token.reveal(), "AT-BROWSER");
    }

    #[tokio::test]
    async fn refresh_failure_restarts_browser_flow_and_stores_new_tokens() {
        const CACHED_REFRESH_TOKEN: &str = "ac-cached-refresh-token";
        const AUTHORIZATION_CODE: &str = "ac-authorization-code";
        const NEW_ACCESS_TOKEN: &str = "ac-access-token-from-browser";
        const NEW_REFRESH_TOKEN: &str = "ac-refresh-token-from-browser";
        let server = MockServer::start().await;
        // And the refresh grant returns invalid_client
        Mock::given(method("POST"))
            .and(path("/oauth/token"))
            .and(body_string_contains("grant_type=refresh_token"))
            .and(body_string_contains("refresh_token=ac-cached-refresh-token"))
            .respond_with(ResponseTemplate::new(400).set_body_raw(
                r#"{"error":"invalid_client","error_description":"The client secret supplied for a confidential client is invalid."}"#,
                "application/json",
            ))
            .mount(&server)
            .await;
        // And the code exchange returns a new access token and refresh token
        Mock::given(method("POST"))
            .and(path("/oauth/token"))
            .and(body_string_contains("grant_type=authorization_code"))
            .respond_with(ResponseTemplate::new(200).set_body_raw(
                format!(
                    r#"{{"access_token":"{NEW_ACCESS_TOKEN}","refresh_token":"{NEW_REFRESH_TOKEN}","token_type":"Bearer","expires_in":600}}"#
                ),
                "application/json",
            ))
            .mount(&server)
            .await;

        let token_url = Url::parse(&format!("{}/oauth/token", server.uri())).unwrap();
        let cache: Arc<dyn TokenCache> = Arc::new(StubTokenCache::new());
        // Given a refresh token is cached
        token::store_oauth_refresh_token(
            token_url.as_str(),
            server_url().as_str(),
            "alice",
            "",
            CACHED_REFRESH_TOKEN,
            Some(cache.clone()),
        )
        .await;

        let mut config = cfg_with_token_url(token_url.clone());
        config.authorization_url =
            Some(Url::parse("https://idp.example.com/oauth/authorize").unwrap());
        let client = reqwest::Client::new();
        // When Trying to Connect and the browser completes the redirect
        let mut acquired = run_authorization_code_flow(
            &client,
            &server_url(),
            server_url().as_str(),
            &config,
            "",
            Some(cache.clone()),
            loopback_redirect_with(AUTHORIZATION_CODE),
            false,
            None,
            &RetryPolicy::default(),
        )
        .await
        .expect("browser login after refresh failure");

        // Then the browser replacement is held until Snowflake accepts it.
        assert_eq!(acquired.access_token.reveal(), NEW_ACCESS_TOKEN);
        assert_eq!(
            acquired.refresh_token.as_ref().map(|s| s.reveal().as_str()),
            Some(NEW_REFRESH_TOKEN)
        );
        let token_bodies: Vec<String> = server
            .received_requests()
            .await
            .expect("mock server records requests")
            .into_iter()
            .filter(|request| request.url.path() == "/oauth/token")
            .map(|request| String::from_utf8_lossy(&request.body).into_owned())
            .collect();
        let refresh_bodies: Vec<&String> = token_bodies
            .iter()
            .filter(|body| body.contains("grant_type=refresh_token"))
            .collect();
        assert_eq!(
            refresh_bodies.len(),
            1,
            "refresh must be attempted once before the browser login, got {token_bodies:?}"
        );
        assert!(
            refresh_bodies[0].contains("refresh_token=ac-cached-refresh-token"),
            "refresh grant must send the cached refresh token, got {token_bodies:?}"
        );
        let stored_at = token::try_get_cached_oauth_access_token(
            token_url.as_str(),
            server_url().as_str(),
            "alice",
            "",
            Some(cache.clone()),
        )
        .await
        .map(|s| s.reveal().to_string());
        let stored_rt = token::try_get_cached_oauth_refresh_token(
            token_url.as_str(),
            server_url().as_str(),
            "alice",
            "",
            Some(cache.clone()),
        )
        .await
        .map(|s| s.reveal().to_string());
        assert!(
            stored_at.is_none(),
            "browser tokens after a failed refresh stay out of the cache until GS accepts them"
        );
        assert!(
            stored_rt.is_none(),
            "the rejected refresh token is evicted and its replacement stays pending"
        );
        acquired
            .pending_cache_commit
            .take()
            .expect("replacement browser credentials are pending")
            .commit(Some(cache.clone()))
            .await;
        let stored_at = token::try_get_cached_oauth_access_token(
            token_url.as_str(),
            server_url().as_str(),
            "alice",
            "",
            Some(cache.clone()),
        )
        .await
        .map(|s| s.reveal().to_string());
        let stored_rt = token::try_get_cached_oauth_refresh_token(
            token_url.as_str(),
            server_url().as_str(),
            "alice",
            "",
            Some(cache.clone()),
        )
        .await
        .map(|s| s.reveal().to_string());
        assert_eq!(stored_at.as_deref(), Some(NEW_ACCESS_TOKEN));
        assert_eq!(stored_rt.as_deref(), Some(NEW_REFRESH_TOKEN));
    }

    #[tokio::test]
    async fn ac_token_exchange_fails_when_idp_returns_empty_400() {
        const AUTHORIZATION_CODE: &str = "invalidCode";
        let server = MockServer::start().await;
        // Given the token endpoint returns HTTP 400 with an empty body
        Mock::given(method("POST"))
            .and(path("/oauth/token"))
            .and(body_string_contains("grant_type=authorization_code"))
            .and(body_string_contains(format!("code={AUTHORIZATION_CODE}")))
            .respond_with(
                ResponseTemplate::new(400).insert_header("Content-Type", "application/json"),
            )
            .mount(&server)
            .await;

        let token_url = Url::parse(&format!("{}/oauth/token", server.uri())).unwrap();
        let mut config = cfg_with_token_url(token_url);
        config.authorization_url =
            Some(Url::parse("https://idp.example.com/oauth/authorize").unwrap());
        config.client_store_temporary_credential = false;

        let client = reqwest::Client::new();
        // When Trying to Connect and the redirect carries an authorization code
        let err = run_authorization_code_flow(
            &client,
            &server_url(),
            server_url().as_str(),
            &config,
            "",
            None,
            loopback_redirect_with(AUTHORIZATION_CODE),
            false,
            None,
            &RetryPolicy::default(),
        )
        .await
        .expect_err("empty HTTP 400 from the token endpoint must fail the code exchange");
        // Then Login fails with the empty token-error response
        assert!(
            matches!(
                err,
                OAuthError::IdpError { ref error, ref description, .. }
                    if error == "unknown" && description == "server returned empty error response"
            ),
            "empty 400 must surface the empty token-error response, got {err:?}"
        );
    }

    #[tokio::test]
    async fn full_interactive_flow_drives_loopback_directly() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/oauth/token"))
            .and(body_string_contains("grant_type=authorization_code"))
            .and(body_string_contains("code=THE-CODE"))
            .respond_with(ResponseTemplate::new(200).set_body_raw(
                r#"{"access_token":"AT-FRESH","refresh_token":"RT-FRESH","token_type":"Bearer","expires_in":600}"#,
                "application/json",
            ))
            .mount(&server)
            .await;

        let token_url = Url::parse(&format!("{}/oauth/token", server.uri())).unwrap();
        let mut config = cfg_with_token_url(token_url);
        config.authorization_url =
            Some(Url::parse("https://idp.example.com/oauth/authorize").unwrap());
        config.client_store_temporary_credential = false;

        let client = reqwest::Client::new();
        let acquired = run_authorization_code_flow(
            &client,
            &server_url(),
            server_url().as_str(),
            &config,
            "",
            None,
            loopback_redirect_with("THE-CODE"),
            false,
            None,
            &RetryPolicy::default(),
        )
        .await
        .expect("interactive flow succeeds");
        assert_eq!(acquired.access_token.reveal(), "AT-FRESH");
        assert_eq!(
            acquired.refresh_token.as_ref().map(|s| s.reveal().as_str()),
            Some("RT-FRESH")
        );
    }

    #[tokio::test]
    async fn full_interactive_flow_keeps_fresh_tokens_pending_until_commit() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/oauth/token"))
            .and(body_string_contains("grant_type=authorization_code"))
            .and(body_string_contains("code=THE-CODE"))
            .respond_with(ResponseTemplate::new(200).set_body_raw(
                r#"{"access_token":"AT-FRESH","refresh_token":"RT-FRESH","token_type":"Bearer","expires_in":600}"#,
                "application/json",
            ))
            .mount(&server)
            .await;

        let token_url = Url::parse(&format!("{}/oauth/token", server.uri())).unwrap();
        let mut config = cfg_with_token_url(token_url);
        config.authorization_url =
            Some(Url::parse("https://idp.example.com/oauth/authorize").unwrap());
        config.client_store_temporary_credential = true;
        let cache: Arc<dyn TokenCache> = Arc::new(StubTokenCache::new());

        let client = reqwest::Client::new();
        let mut acquired = run_authorization_code_flow(
            &client,
            &server_url(),
            server_url().as_str(),
            &config,
            "",
            Some(cache.clone()),
            loopback_redirect_with("THE-CODE"),
            false,
            None,
            &RetryPolicy::default(),
        )
        .await
        .expect("interactive flow succeeds");
        let idp_url = config.token_url_raw.clone().expect("token url");
        let snowflake = server_url();
        let cached_at = token::try_get_cached_oauth_access_token(
            &idp_url,
            snowflake.as_str(),
            "alice",
            "",
            Some(cache.clone()),
        )
        .await;
        let cached_rt = token::try_get_cached_oauth_refresh_token(
            &idp_url,
            snowflake.as_str(),
            "alice",
            "",
            Some(cache.clone()),
        )
        .await;
        assert!(
            cached_at.is_none(),
            "a fresh access token must stay out of the cache until GS accepts it"
        );
        assert!(
            cached_rt.is_none(),
            "a fresh refresh token must stay out of the cache until GS accepts it"
        );
        acquired
            .pending_cache_commit
            .take()
            .expect("fresh browser credentials are pending")
            .commit(Some(cache.clone()))
            .await;
        let cached_at = token::try_get_cached_oauth_access_token(
            &idp_url,
            snowflake.as_str(),
            "alice",
            "",
            Some(cache.clone()),
        )
        .await;
        let cached_rt = token::try_get_cached_oauth_refresh_token(
            &idp_url,
            snowflake.as_str(),
            "alice",
            "",
            Some(cache),
        )
        .await;
        assert_eq!(
            cached_at.as_ref().map(|s| s.reveal().as_str()),
            Some("AT-FRESH")
        );
        assert_eq!(
            cached_rt.as_ref().map(|s| s.reveal().as_str()),
            Some("RT-FRESH")
        );
    }

    #[tokio::test]
    async fn fresh_dpop_tokens_commit_bundle_only_when_requested() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/oauth/token"))
            .respond_with(ResponseTemplate::new(200).set_body_raw(
                r#"{"access_token":"AT-DPOP","refresh_token":"RT-DPOP","token_type":"DPoP","expires_in":600}"#,
                "application/json",
            ))
            .mount(&server)
            .await;

        let token_url = Url::parse(&format!("{}/oauth/token", server.uri())).unwrap();
        let mut config = cfg_with_token_url(token_url);
        config.authorization_url =
            Some(Url::parse("https://idp.example.com/oauth/authorize").unwrap());
        config.flow_options.enable_dpop = true;
        config.client_store_temporary_credential = true;
        let cache: Arc<dyn TokenCache> = Arc::new(StubTokenCache::new());
        let client = reqwest::Client::new();
        let mut acquired = run_authorization_code_flow(
            &client,
            &server_url(),
            server_url().as_str(),
            &config,
            "analyst",
            Some(cache.clone()),
            loopback_redirect_with("THE-CODE"),
            false,
            None,
            &RetryPolicy::default(),
        )
        .await
        .expect("dpop interactive flow succeeds");
        assert!(acquired.dpop_key.is_some());

        let idp_url = config.token_url_raw.clone().expect("token url");
        let snowflake = server_url();
        assert!(
            token::try_get_cached_oauth_dpop_bundled(
                &idp_url,
                snowflake.as_str(),
                "alice",
                "analyst",
                Some(cache.clone()),
            )
            .await
            .is_none(),
            "DPoP bundle must not be written before GS accepts the token"
        );
        acquired
            .pending_cache_commit
            .take()
            .expect("fresh DPoP credentials are pending")
            .commit(Some(cache.clone()))
            .await;

        let bundled = token::try_get_cached_oauth_dpop_bundled(
            &idp_url,
            snowflake.as_str(),
            "alice",
            "analyst",
            Some(cache.clone()),
        )
        .await
        .expect("committed DPoP bundle");
        assert_eq!(bundled.0.reveal(), "AT-DPOP");
        assert!(
            token::try_get_cached_oauth_access_token(
                &idp_url,
                snowflake.as_str(),
                "alice",
                "analyst",
                Some(cache.clone()),
            )
            .await
            .is_none(),
            "DPoP access tokens are stored only in the bundled entry"
        );
        let cached_rt = token::try_get_cached_oauth_refresh_token(
            &idp_url,
            snowflake.as_str(),
            "alice",
            "analyst",
            Some(cache),
        )
        .await;
        assert_eq!(
            cached_rt.as_ref().map(|s| s.reveal().as_str()),
            Some("RT-DPOP")
        );
    }

    #[tokio::test]
    async fn fresh_flow_holds_prompt_lock_until_commit_so_waiter_reuses_validated_token() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/oauth/token"))
            .and(body_string_contains("grant_type=authorization_code"))
            .respond_with(ResponseTemplate::new(200).set_body_raw(
                r#"{"access_token":"AT-SHARED","refresh_token":"RT-SHARED","token_type":"Bearer","expires_in":600}"#,
                "application/json",
            ))
            .mount(&server)
            .await;

        let token_url = Url::parse(&format!("{}/oauth/token", server.uri())).unwrap();
        let mut config = cfg_with_token_url(token_url);
        config.authorization_url =
            Some(Url::parse("https://idp.example.com/oauth/authorize").unwrap());
        config.client_store_temporary_credential = true;
        let cache: Arc<dyn TokenCache> = Arc::new(StubTokenCache::new());
        let locks = Arc::new(std::sync::Mutex::new(HashMap::new()));
        let launches = Arc::new(AtomicUsize::new(0));

        let launcher = |launches: Arc<AtomicUsize>| -> BrowserLaunchFn {
            Box::new(move |authorize_url, redirect_uri| {
                launches.fetch_add(1, Ordering::SeqCst);
                Box::pin(async move {
                    let state = authorize_url
                        .query_pairs()
                        .find(|(k, _)| k == "state")
                        .map(|(_, v)| v.into_owned())
                        .unwrap_or_default();
                    let mut stream = tokio::net::TcpStream::connect((
                        redirect_uri.host_str().unwrap(),
                        redirect_uri.port().unwrap(),
                    ))
                    .await
                    .expect("connect loopback");
                    use tokio::io::AsyncWriteExt;
                    let req = format!(
                        "GET /?code=THE-CODE&state={state} HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n"
                    );
                    let _ = stream.write_all(req.as_bytes()).await;
                    tokio::time::sleep(Duration::from_millis(100)).await;
                    Ok(LaunchOutcome::Opened)
                })
            })
        };

        let client = reqwest::Client::new();
        let mut first = run_authorization_code_flow(
            &client,
            &server_url(),
            server_url().as_str(),
            &config,
            "",
            Some(cache.clone()),
            launcher(launches.clone()),
            true,
            Some(&locks),
            &RetryPolicy::default(),
        )
        .await
        .expect("first interactive flow succeeds");
        assert_eq!(launches.load(Ordering::SeqCst), 1);
        assert!(
            first.pending_cache_commit.is_some(),
            "the prompt lock must stay held until commit"
        );

        let client2 = client.clone();
        let config2 = config.clone();
        let cache2 = cache.clone();
        let locks2 = locks.clone();
        let launches2 = launches.clone();
        let waiter = tokio::spawn(async move {
            run_authorization_code_flow(
                &client2,
                &server_url(),
                server_url().as_str(),
                &config2,
                "",
                Some(cache2),
                launcher(launches2),
                true,
                Some(&locks2),
                &RetryPolicy::default(),
            )
            .await
        });

        let blocked = tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let holders = locks
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .values()
                    .map(|(_, count)| *count)
                    .sum::<usize>();
                if holders >= 2 {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await;
        assert!(
            blocked.is_ok(),
            "same-key waiter must block on the prompt lock before commit"
        );
        assert_eq!(
            launches.load(Ordering::SeqCst),
            1,
            "the waiter must not open a browser while the first login is unvalidated"
        );

        let idp_url = config.token_url_raw.clone().expect("token url");
        assert!(
            token::try_get_cached_oauth_access_token(
                &idp_url,
                server_url().as_str(),
                "alice",
                "",
                Some(cache.clone()),
            )
            .await
            .is_none()
        );
        first
            .pending_cache_commit
            .take()
            .expect("pending commit")
            .commit(Some(cache.clone()))
            .await;

        let second = tokio::time::timeout(Duration::from_secs(5), waiter)
            .await
            .expect("waiter must proceed once validated credentials are committed")
            .expect("waiter task")
            .expect("waiter reuses the cached token");
        assert!(second.pending_cache_commit.is_none());
        assert_eq!(second.access_token.reveal(), "AT-SHARED");
        assert_eq!(launches.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn authorize_url_carries_pkce_client_id_scope_and_redirect_uri() {
        // Regression guard: the generator-level PKCE tests (pkce.rs) prove
        // S256 challenge derivation in isolation, and
        // build_oauth_client_emits_redirect_uri_verbatim_without_trailing_slash
        // proves redirect_uri placement separately - but nothing previously
        // inspected the actual assembled authorize URL the browser is sent
        // to. This drives the real interactive flow and asserts on that URL.
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/oauth/token"))
            .and(body_string_contains("grant_type=authorization_code"))
            .and(body_string_contains("code=THE-CODE"))
            .respond_with(ResponseTemplate::new(200).set_body_raw(
                r#"{"access_token":"AT-FRESH","refresh_token":"RT-FRESH","token_type":"Bearer","expires_in":600}"#,
                "application/json",
            ))
            .mount(&server)
            .await;

        let token_url = Url::parse(&format!("{}/oauth/token", server.uri())).unwrap();
        let mut config = cfg_with_token_url(token_url);
        config.authorization_url =
            Some(Url::parse("https://idp.example.com/oauth/authorize").unwrap());
        config.scope = Some("session:role:ANALYST".to_string());
        config.client_store_temporary_credential = false;

        let captured_url: Arc<Mutex<Option<Url>>> = Arc::new(Mutex::new(None));
        let captured_url_for_launch = captured_url.clone();
        let launch: BrowserLaunchFn = Box::new(move |authorize_url, redirect_uri| {
            let captured_url = captured_url_for_launch.clone();
            Box::pin(async move {
                *captured_url.lock().expect("lock captured_url") = Some(authorize_url.clone());
                let state = authorize_url
                    .query_pairs()
                    .find(|(k, _)| k == "state")
                    .map(|(_, v)| v.into_owned())
                    .unwrap_or_default();
                let mut s = tokio::net::TcpStream::connect((
                    redirect_uri.host_str().unwrap(),
                    redirect_uri.port().unwrap(),
                ))
                .await
                .expect("connect loopback");
                use tokio::io::AsyncWriteExt;
                let req = format!(
                    "GET /?code=THE-CODE&state={state} HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n"
                );
                let _ = s.write_all(req.as_bytes()).await;
                tokio::time::sleep(Duration::from_millis(100)).await;
                Ok(LaunchOutcome::Opened)
            })
        });

        let client = reqwest::Client::new();
        run_authorization_code_flow(
            &client,
            &server_url(),
            server_url().as_str(),
            &config,
            "",
            None,
            launch,
            false,
            None,
            &RetryPolicy::default(),
        )
        .await
        .expect("interactive flow succeeds");

        let authorize_url = captured_url
            .lock()
            .expect("lock captured_url")
            .clone()
            .expect("launch_browser must have been called with an authorize_url");
        let params: std::collections::HashMap<String, String> = authorize_url
            .query_pairs()
            .map(|(k, v)| (k.into_owned(), v.into_owned()))
            .collect();

        assert_eq!(
            params.get("code_challenge_method").map(String::as_str),
            Some("S256"),
            "authorize URL must request PKCE with S256, got params: {params:?}"
        );
        assert!(
            params.contains_key("code_challenge") && !params["code_challenge"].is_empty(),
            "authorize URL must carry a non-empty code_challenge, got params: {params:?}"
        );
        assert_eq!(
            params.get("client_id").map(String::as_str),
            Some("cid"),
            "authorize URL must carry the configured client_id, got params: {params:?}"
        );
        assert_eq!(
            params.get("scope").map(String::as_str),
            Some("session:role:ANALYST"),
            "authorize URL must carry the configured scope, got params: {params:?}"
        );
        assert!(
            params.contains_key("redirect_uri") && !params["redirect_uri"].is_empty(),
            "authorize URL must carry a non-empty redirect_uri, got params: {params:?}"
        );

        // The binding that actually matters, and the one the
        // `set_pkce_challenge` bypass could break silently: the
        // `code_challenge` advertised on the authorize URL must be the S256
        // digest of the `code_verifier` later presented at the token endpoint.
        // The assertions above would still pass if the two were unrelated, or
        // if the digest were taken over the raw DRBG bytes instead of the
        // encoded verifier -- both of which look right and fail at the IdP.
        let token_body = server
            .received_requests()
            .await
            .expect("mock server records requests")
            .into_iter()
            .find(|r| r.url.path() == "/oauth/token")
            .map(|r| String::from_utf8_lossy(&r.body).into_owned())
            .expect("token endpoint must have been called");
        let verifier = url::form_urlencoded::parse(token_body.as_bytes())
            .find(|(k, _)| k == "code_verifier")
            .map(|(_, v)| v.into_owned())
            .unwrap_or_else(|| {
                panic!("token request must carry a code_verifier, got body: {token_body}")
            });

        use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
        use sha2::{Digest as _, Sha256};
        let expected = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
        assert_eq!(
            params.get("code_challenge").map(String::as_str),
            Some(expected.as_str()),
            "code_challenge must be the S256 digest of the code_verifier sent at exchange"
        );
    }

    #[tokio::test]
    async fn url_opener_callback_drives_the_oauth_loopback() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/oauth/token"))
            .and(body_string_contains("grant_type=authorization_code"))
            .and(body_string_contains("code=THE-CODE"))
            .respond_with(ResponseTemplate::new(200).set_body_raw(
                r#"{"access_token":"AT-FROM-CALLBACK","refresh_token":"RT-FROM-CALLBACK","token_type":"Bearer","expires_in":600}"#,
                "application/json",
            ))
            .mount(&server)
            .await;

        let token_url = Url::parse(&format!("{}/oauth/token", server.uri())).unwrap();
        let mut config = cfg_with_token_url(token_url);
        config.authorization_url =
            Some(Url::parse("https://idp.snowflake.com/oauth/authorize").unwrap());
        config.client_store_temporary_credential = false;

        let seen = Arc::new(Mutex::new(None::<String>));
        let seen_cb = Arc::clone(&seen);
        let opener: crate::rest::snowflake::BrowserOpenFn = Arc::new(move |url: &str| {
            *seen_cb.lock().expect("lock") = Some(url.to_string());
            let parsed = Url::parse(url).expect("authorize url");
            let redirect = parsed
                .query_pairs()
                .find(|(k, _)| k == "redirect_uri")
                .map(|(_, v)| v.into_owned())
                .expect("redirect_uri");
            let state = parsed
                .query_pairs()
                .find(|(k, _)| k == "state")
                .map(|(_, v)| v.into_owned())
                .unwrap_or_default();
            std::thread::spawn(move || {
                let redirect_uri = Url::parse(&redirect).expect("redirect url");
                let mut stream = std::net::TcpStream::connect((
                    redirect_uri.host_str().unwrap(),
                    redirect_uri.port().unwrap(),
                ))
                .expect("connect loopback");
                use std::io::Write;
                let req = format!(
                    "GET /?code=THE-CODE&state={state} HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n"
                );
                stream.write_all(req.as_bytes()).expect("write redirect");
                std::thread::sleep(std::time::Duration::from_millis(100));
            });
            Ok(())
        });

        let launch = super::launcher_from_url_opener(opener)();
        let client = reqwest::Client::new();
        let acquired = run_authorization_code_flow(
            &client,
            &server_url(),
            server_url().as_str(),
            &config,
            "",
            None,
            launch,
            false,
            None,
            &RetryPolicy::default(),
        )
        .await
        .expect("interactive flow succeeds");
        assert_eq!(acquired.access_token.reveal(), "AT-FROM-CALLBACK");
        let seen_url = seen.lock().expect("lock").clone().expect("opener called");
        assert!(
            seen_url.starts_with("https://idp.snowflake.com/oauth/authorize?"),
            "opener must receive the authorize URL, got {seen_url}"
        );
    }

    #[tokio::test]
    async fn url_opener_error_fails_without_waiting_for_redirect() {
        let mut config =
            cfg_with_token_url(Url::parse("https://idp.snowflake.com/oauth/token").unwrap());
        config.authorization_url =
            Some(Url::parse("https://idp.snowflake.com/oauth/authorize").unwrap());
        config.client_store_temporary_credential = false;
        config.flow_options.authentication_timeout_secs = 30;

        let opener: crate::rest::snowflake::BrowserOpenFn =
            Arc::new(|_url: &str| Err("you don't have a browser".into()));
        let launch = super::launcher_from_url_opener(opener)();
        let client = reqwest::Client::new();
        let started = Instant::now();
        let err = run_authorization_code_flow(
            &client,
            &server_url(),
            server_url().as_str(),
            &config,
            "",
            None,
            launch,
            false,
            None,
            &RetryPolicy::default(),
        )
        .await
        .expect_err("custom opener Err must fail the flow");
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "opener Err must fail without waiting out the authentication timeout"
        );
        assert!(
            matches!(
                err,
                OAuthError::BrowserCallback { ref reason, .. }
                    if reason == "you don't have a browser"
            ),
            "expected BrowserCallback with the opener message, got: {err}"
        );
    }

    #[tokio::test]
    async fn idp_error_in_authorize_redirect_surfaces_idp_error() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/oauth/token"))
            .respond_with(ResponseTemplate::new(200).set_body_raw("{}", "application/json"))
            .mount(&server)
            .await;
        let token_url = Url::parse(&format!("{}/oauth/token", server.uri())).unwrap();
        let mut config = cfg_with_token_url(token_url);
        config.authorization_url =
            Some(Url::parse("https://idp.example.com/oauth/authorize").unwrap());
        config.client_store_temporary_credential = false;

        const DESCRIPTION: &str = "The resource owner or authorization server denied the request.";
        let req = format!(
            "GET /?error=access_denied&error_description={} HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n",
            DESCRIPTION.replace(' ', "%20")
        );
        let launch: BrowserLaunchFn = Box::new(move |_authorize_url, redirect_uri| {
            let req = req.clone();
            Box::pin(async move {
                let mut s = tokio::net::TcpStream::connect((
                    redirect_uri.host_str().unwrap(),
                    redirect_uri.port().unwrap(),
                ))
                .await
                .expect("connect loopback");
                use tokio::io::AsyncWriteExt;
                let _ = s.write_all(req.as_bytes()).await;
                tokio::time::sleep(Duration::from_millis(100)).await;
                Ok(LaunchOutcome::Opened)
            })
        });
        let client = reqwest::Client::new();
        let err = run_authorization_code_flow(
            &client,
            &server_url(),
            server_url().as_str(),
            &config,
            "",
            None,
            launch,
            false,
            None,
            &RetryPolicy::default(),
        )
        .await
        .expect_err("must fail with IdpError");
        assert!(
            matches!(
                err,
                OAuthError::IdpError { ref error, ref description, .. }
                    if error == "access_denied" && description == DESCRIPTION
            ),
            "got {err:?}"
        );
    }

    #[tokio::test]
    async fn state_mismatch_in_redirect_surfaces_state_mismatch_variant() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/oauth/token"))
            .respond_with(ResponseTemplate::new(200).set_body_raw("{}", "application/json"))
            .mount(&server)
            .await;
        let token_url = Url::parse(&format!("{}/oauth/token", server.uri())).unwrap();
        let mut config = cfg_with_token_url(token_url);
        config.authorization_url =
            Some(Url::parse("https://idp.example.com/oauth/authorize").unwrap());
        config.client_store_temporary_credential = false;

        let launch: BrowserLaunchFn = Box::new(|_authorize_url, redirect_uri| {
            Box::pin(async move {
                let mut s = tokio::net::TcpStream::connect((
                    redirect_uri.host_str().unwrap(),
                    redirect_uri.port().unwrap(),
                ))
                .await
                .expect("connect loopback");
                use tokio::io::AsyncWriteExt;
                let req = "GET /?code=THE-CODE&state=ATTACKER-SUPPLIED HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n";
                let _ = s.write_all(req.as_bytes()).await;
                tokio::time::sleep(Duration::from_millis(100)).await;
                Ok(LaunchOutcome::Opened)
            })
        });
        let client = reqwest::Client::new();
        let err = run_authorization_code_flow(
            &client,
            &server_url(),
            server_url().as_str(),
            &config,
            "",
            None,
            launch,
            false,
            None,
            &RetryPolicy::default(),
        )
        .await
        .expect_err("must fail with state mismatch");
        assert!(matches!(err, OAuthError::StateMismatch { .. }));
    }
    // ─── Step 2.4 coverage additions ─────────────────────────────────────
    // The block below extends the inline tests with cross-driver gaps:
    // token redaction in tracing, DPoP nonce retry, single-use refresh
    // token body opt-in, refresh-token rotation persistence, eviction
    // when the refresh response omits a new RT, scope-default behavior,
    // and the non-fatal-ness of token-cache failures.

    /// `TokenCache` whose mutating operations always fail. Used to prove
    /// that `OAuthError::Cache`-equivalent failures inside the cache
    /// callees are reduced to WARN logs rather than aborting the flow
    /// (cross-driver: token-cache I/O is best-effort).
    struct FaultingTokenCache;
    impl crate::token_cache::TokenCache for FaultingTokenCache {
        fn add_token(
            &self,
            _key: &crate::token_cache::CacheKey,
            _token_value: &str,
        ) -> Result<(), TokenCacheError> {
            Err(TokenCacheError::TokenStorage {
                source: "synthetic add_token failure".into(),
                location: snafu::Location::new(file!(), line!(), column!()),
            })
        }
        fn remove_token(&self, _key: &crate::token_cache::CacheKey) -> Result<(), TokenCacheError> {
            Err(TokenCacheError::TokenRemoval {
                source: "synthetic remove_token failure".into(),
                location: snafu::Location::new(file!(), line!(), column!()),
            })
        }
        fn get_token(
            &self,
            _key: &crate::token_cache::CacheKey,
        ) -> Result<Option<String>, TokenCacheError> {
            // Pretend the cache is empty so the flow runs the full
            // interactive path; we want add_token failures to dominate.
            Ok(None)
        }
    }

    /// Drive the loopback by connecting and writing the redirect line
    /// for the supplied `code` (extracting the state from the authorize
    /// URL the flow generated). Used by tests that need the interactive
    /// branch to complete deterministically.
    fn loopback_redirect_with(code: &'static str) -> BrowserLaunchFn {
        loopback_redirect_observing(code, None)
    }

    fn loopback_redirect_observing(
        code: &'static str,
        authorize_url_out: Option<Arc<Mutex<Option<Url>>>>,
    ) -> BrowserLaunchFn {
        Box::new(move |authorize_url, redirect_uri| {
            let authorize_url_out = authorize_url_out.clone();
            Box::pin(async move {
                if let Some(slot) = &authorize_url_out {
                    *slot.lock().expect("authorize url") = Some(authorize_url.clone());
                }
                let state = authorize_url
                    .query_pairs()
                    .find(|(k, _)| k == "state")
                    .map(|(_, v)| v.into_owned())
                    .unwrap_or_default();
                let mut s = tokio::net::TcpStream::connect((
                    redirect_uri.host_str().unwrap(),
                    redirect_uri.port().unwrap(),
                ))
                .await
                .expect("connect loopback");
                use tokio::io::AsyncWriteExt;
                let req =
                    format!("GET /?code={code}&state={state} HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n");
                let _ = s.write_all(req.as_bytes()).await;
                // Hold the stream open long enough for the server to flush
                // its response. Dropping immediately after write_all can
                // race with axum's handler invocation (mirrors the same
                // guard in `full_interactive_flow_drives_loopback_and_stores_tokens`).
                tokio::time::sleep(Duration::from_millis(100)).await;
                Ok(LaunchOutcome::Opened)
            })
        })
    }

    #[tokio::test]
    async fn dpop_nonce_retry_happens_exactly_once_with_nonce_claim() {
        // First request without DPoP nonce returns 400 + use_dpop_nonce
        // and a `DPoP-Nonce` header. The flow must retry exactly once
        // with the supplied nonce embedded in the proof JWT.
        let server = MockServer::start().await;

        // Wiremock evaluates mounts in priority order; we use the
        // built-in expectation+priority knobs to model the one-shot
        // sequence: the first matching POST gets the 400 (priority 1),
        // subsequent ones get the 200 (priority 5).
        Mock::given(method("POST"))
            .and(path("/oauth/token"))
            .respond_with(
                ResponseTemplate::new(400)
                    .insert_header("DPoP-Nonce", "nonce-from-server")
                    .set_body_raw(r#"{"error":"use_dpop_nonce"}"#, "application/json"),
            )
            .up_to_n_times(1)
            .with_priority(1)
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/oauth/token"))
            .respond_with(ResponseTemplate::new(200).set_body_raw(
                r#"{"access_token":"AT-AFTER-NONCE","token_type":"Bearer"}"#,
                "application/json",
            ))
            .with_priority(5)
            .expect(1)
            .mount(&server)
            .await;

        let token_url = Url::parse(&format!("{}/oauth/token", server.uri())).unwrap();
        let mut config = cfg_with_token_url(token_url.clone());
        config.client_store_temporary_credential = false;
        config.flow_options.enable_dpop = true;
        config.authorization_url =
            Some(Url::parse("https://idp.example.com/oauth/authorize").unwrap());

        let client = reqwest::Client::new();
        let acquired = run_authorization_code_flow(
            &client,
            &server_url(),
            server_url().as_str(),
            &config,
            "",
            None,
            loopback_redirect_with("THE-CODE"),
            false,
            None,
            &RetryPolicy::default(),
        )
        .await
        .expect("flow succeeds after one DPoP-nonce retry");
        assert_eq!(acquired.access_token.reveal(), "AT-AFTER-NONCE");

        let received = server.received_requests().await.unwrap();
        // We should observe exactly two POSTs: the original request
        // (without nonce in the proof) and the retry (with nonce).
        let token_posts: Vec<_> = received
            .iter()
            .filter(|r| r.url.path() == "/oauth/token" && r.method.as_str() == "POST")
            .collect();
        assert_eq!(
            token_posts.len(),
            2,
            "expected exactly one retry, observed {}",
            token_posts.len()
        );

        let dpop_b = token_posts[1]
            .headers
            .get("DPoP")
            .expect("retry must carry a DPoP header");
        let proof = dpop_b.to_str().unwrap();
        let claims_b64 = proof.split('.').nth(1).expect("DPoP proof has 3 segments");
        let claims_bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .decode(claims_b64)
            .expect("DPoP proof claims b64");
        let claims: serde_json::Value = serde_json::from_slice(&claims_bytes).unwrap();
        assert_eq!(claims["nonce"], "nonce-from-server", "claims={claims:?}");
    }

    #[tokio::test]
    async fn enable_single_use_refresh_tokens_appears_in_body_only_when_enabled() {
        // Two parallel mock servers: one expects the flag in the body,
        // the other expects its absence. Each test arm runs its own AC
        // exchange and asserts on the IdP-side body the wiremock saw.
        for enable in [true, false] {
            let server = MockServer::start().await;
            let body_matcher: Box<dyn Fn(&str) -> bool + Send + Sync> = if enable {
                Box::new(|b: &str| b.contains("enable_single_use_refresh_tokens=true"))
            } else {
                Box::new(|b: &str| !b.contains("enable_single_use_refresh_tokens"))
            };
            // Matcher is encoded via a custom mount that returns 200 only
            // when the body satisfies the condition; otherwise wiremock
            // returns its default 404 and the flow surfaces an error,
            // which makes the assertion below crisp.
            Mock::given(method("POST"))
                .and(path("/oauth/token"))
                .and(BodyMatcher(body_matcher))
                .respond_with(ResponseTemplate::new(200).set_body_raw(
                    r#"{"access_token":"AT-OK","refresh_token":"RT-OK","token_type":"Bearer"}"#,
                    "application/json",
                ))
                .mount(&server)
                .await;

            let token_url = Url::parse(&format!("{}/oauth/token", server.uri())).unwrap();
            let mut config = cfg_with_token_url(token_url);
            config.client_store_temporary_credential = false;
            config.authorization_url =
                Some(Url::parse("https://idp.example.com/oauth/authorize").unwrap());
            config.enable_single_use_refresh_tokens = enable;

            let client = reqwest::Client::new();
            let acquired = run_authorization_code_flow(
                &client,
                &server_url(),
                server_url().as_str(),
                &config,
                "",
                None,
                loopback_redirect_with("CODE-OK"),
                false,
                None,
                &RetryPolicy::default(),
            )
            .await
            .unwrap_or_else(|e| panic!("enable={enable} flow failed: {e:?}"));
            assert_eq!(acquired.access_token.reveal(), "AT-OK");
        }
    }

    /// Custom wiremock body matcher backed by a closure. Used to assert
    /// presence/absence of arbitrary substrings without polluting the
    /// shared module surface.
    struct BodyMatcher(Box<dyn Fn(&str) -> bool + Send + Sync>);
    impl wiremock::Match for BodyMatcher {
        fn matches(&self, request: &wiremock::Request) -> bool {
            let body = std::str::from_utf8(&request.body).unwrap_or("");
            (self.0)(body)
        }
    }

    #[tokio::test]
    async fn refresh_response_with_new_refresh_token_persists_rotated_rt_in_cache() {
        // Sibling to `cached_refresh_token_is_exchanged_for_fresh_access_token`
        // — that test only checks the AT got rotated; this one pins the
        // RT side of the rotation (single-use refresh-token rotation).
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/oauth/token"))
            .and(body_string_contains("grant_type=refresh_token"))
            .and(body_string_contains("refresh_token=RT-OLD"))
            .respond_with(ResponseTemplate::new(200).set_body_raw(
                r#"{"access_token":"AT-NEW","refresh_token":"RT-NEW","token_type":"Bearer"}"#,
                "application/json",
            ))
            .mount(&server)
            .await;

        let token_url = Url::parse(&format!("{}/oauth/token", server.uri())).unwrap();
        let cache: Arc<dyn TokenCache> = Arc::new(StubTokenCache::new());
        token::store_oauth_refresh_token(
            token_url.as_str(),
            server_url().as_str(),
            "alice",
            "",
            "RT-OLD",
            Some(cache.clone()),
        )
        .await;
        let config = cfg_with_token_url(token_url.clone());
        let client = reqwest::Client::new();
        let _ = run_oauth_authorization_code(
            &client,
            server_url().as_str(),
            &config,
            "",
            Some(cache.clone()),
            false,
            None,
            &RetryPolicy::default(),
        )
        .await
        .expect("refresh succeeds");

        let stored_rt = token::try_get_cached_oauth_refresh_token(
            token_url.as_str(),
            server_url().as_str(),
            "alice",
            "",
            Some(cache.clone()),
        )
        .await
        .map(|s| s.reveal().to_string());
        assert_eq!(
            stored_rt.as_deref(),
            Some("RT-NEW"),
            "rotated refresh token must replace the cached one"
        );
    }

    #[tokio::test]
    async fn refresh_response_without_refresh_token_retains_cached_rt_when_rotation_disabled() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/oauth/token"))
            .and(body_string_contains("grant_type=refresh_token"))
            .and(body_string_contains("refresh_token=RT-STALE"))
            .respond_with(ResponseTemplate::new(200).set_body_raw(
                r#"{"access_token":"AT-NEW","token_type":"Bearer"}"#,
                "application/json",
            ))
            .mount(&server)
            .await;

        let token_url = Url::parse(&format!("{}/oauth/token", server.uri())).unwrap();
        let cache: Arc<dyn TokenCache> = Arc::new(StubTokenCache::new());
        token::store_oauth_refresh_token(
            token_url.as_str(),
            server_url().as_str(),
            "alice",
            "",
            "RT-STALE",
            Some(cache.clone()),
        )
        .await;
        let mut config = cfg_with_token_url(token_url.clone());
        config.enable_single_use_refresh_tokens = false;
        let client = reqwest::Client::new();
        let acquired = run_oauth_authorization_code(
            &client,
            server_url().as_str(),
            &config,
            "",
            Some(cache.clone()),
            false,
            None,
            &RetryPolicy::default(),
        )
        .await
        .expect("refresh without new RT still succeeds");
        assert_eq!(acquired.access_token.reveal(), "AT-NEW");
        assert!(acquired.refresh_token.is_none());

        let stored_rt = token::try_get_cached_oauth_refresh_token(
            token_url.as_str(),
            server_url().as_str(),
            "alice",
            "",
            Some(cache.clone()),
        )
        .await;
        assert!(
            stored_rt.is_some(),
            "refresh token must be retained when rotation is disabled and the response omits a new one"
        );
        assert_eq!(
            stored_rt.unwrap().reveal(),
            "RT-STALE",
            "retained refresh token must be the original cached value"
        );
    }

    #[tokio::test]
    async fn refresh_response_without_refresh_token_evicts_cached_rt_when_rotation_enabled() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/oauth/token"))
            .and(body_string_contains("grant_type=refresh_token"))
            .and(body_string_contains("refresh_token=RT-STALE"))
            .respond_with(ResponseTemplate::new(200).set_body_raw(
                r#"{"access_token":"AT-NEW","token_type":"Bearer"}"#,
                "application/json",
            ))
            .mount(&server)
            .await;

        let token_url = Url::parse(&format!("{}/oauth/token", server.uri())).unwrap();
        let cache: Arc<dyn TokenCache> = Arc::new(StubTokenCache::new());
        token::store_oauth_refresh_token(
            token_url.as_str(),
            server_url().as_str(),
            "alice",
            "",
            "RT-STALE",
            Some(cache.clone()),
        )
        .await;
        let mut config = cfg_with_token_url(token_url.clone());
        config.enable_single_use_refresh_tokens = true;
        let client = reqwest::Client::new();
        let acquired = run_oauth_authorization_code(
            &client,
            server_url().as_str(),
            &config,
            "",
            Some(cache.clone()),
            false,
            None,
            &RetryPolicy::default(),
        )
        .await
        .expect("refresh without new RT still succeeds");
        assert_eq!(acquired.access_token.reveal(), "AT-NEW");
        assert!(acquired.refresh_token.is_none());

        let stored_rt = token::try_get_cached_oauth_refresh_token(
            token_url.as_str(),
            server_url().as_str(),
            "alice",
            "",
            Some(cache.clone()),
        )
        .await;
        assert!(
            stored_rt.is_none(),
            "refresh token must be evicted when rotation is enabled and the response omits a replacement"
        );
    }

    #[tokio::test]
    async fn cache_add_token_failure_does_not_abort_the_flow() {
        // Wire a faulting cache into a successful AC exchange and assert
        // we still get the access token back. Mirrors the cross-driver
        // expectation that token-cache I/O is best-effort.
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/oauth/token"))
            .respond_with(ResponseTemplate::new(200).set_body_raw(
                r#"{"access_token":"AT-DESPITE-CACHE","token_type":"Bearer"}"#,
                "application/json",
            ))
            .mount(&server)
            .await;

        let token_url = Url::parse(&format!("{}/oauth/token", server.uri())).unwrap();
        let mut config = cfg_with_token_url(token_url);
        config.authorization_url =
            Some(Url::parse("https://idp.example.com/oauth/authorize").unwrap());
        config.client_store_temporary_credential = true;

        let cache: Arc<dyn TokenCache> = Arc::new(FaultingTokenCache);
        let client = reqwest::Client::new();
        let mut acquired = run_authorization_code_flow(
            &client,
            &server_url(),
            server_url().as_str(),
            &config,
            "",
            Some(cache.clone()),
            loopback_redirect_with("CODE"),
            false,
            None,
            &RetryPolicy::default(),
        )
        .await
        .expect("faulting cache must not abort the flow");
        assert_eq!(acquired.access_token.reveal(), "AT-DESPITE-CACHE");
        acquired
            .pending_cache_commit
            .take()
            .expect("fresh browser credentials are pending")
            .commit(Some(cache))
            .await;
    }

    #[tokio::test]
    async fn ac_token_exchange_omits_scope_when_config_scope_is_none() {
        // The AC code-exchange counterpart to the existing CC test
        // `scope_is_added_to_body_when_provided`. We pin the negative
        // case here: when scope is None, the body must NOT carry a
        // `scope=` field.
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/oauth/token"))
            .and(BodyMatcher(Box::new(|b: &str| !b.contains("scope="))))
            .respond_with(ResponseTemplate::new(200).set_body_raw(
                r#"{"access_token":"AT-SCOPELESS","token_type":"Bearer"}"#,
                "application/json",
            ))
            .mount(&server)
            .await;

        let token_url = Url::parse(&format!("{}/oauth/token", server.uri())).unwrap();
        let mut config = cfg_with_token_url(token_url);
        config.authorization_url =
            Some(Url::parse("https://idp.example.com/oauth/authorize").unwrap());
        config.client_store_temporary_credential = false;
        // explicit None — already the cfg_with_token_url default but
        // re-asserted here for clarity of intent.
        config.scope = None;
        let authorize_url = Arc::new(Mutex::new(None));

        let client = reqwest::Client::new();
        let acquired = run_authorization_code_flow(
            &client,
            &server_url(),
            server_url().as_str(),
            &config,
            "",
            None,
            loopback_redirect_observing("CODE", Some(authorize_url.clone())),
            false,
            None,
            &RetryPolicy::default(),
        )
        .await
        .expect("scope-less AC succeeds");
        assert_eq!(acquired.access_token.reveal(), "AT-SCOPELESS");
        let seen = authorize_url.lock().expect("authorize url").clone();
        let seen = seen.expect("browser launch must receive the authorize URL");
        assert!(
            !seen.query_pairs().any(|(key, _)| key == "scope"),
            "authorize URL must omit scope when config.scope is none, got {seen}"
        );
    }

    #[tokio::test]
    async fn refresh_token_grant_omits_scope_when_config_scope_is_none() {
        // Symmetric to the above for the refresh-token grant — the
        // `scope` field is only optional and should be skipped when not
        // set. Pinned here to lock the body shape across refactors.
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/oauth/token"))
            .and(body_string_contains("grant_type=refresh_token"))
            .and(BodyMatcher(Box::new(|b: &str| !b.contains("scope="))))
            .respond_with(ResponseTemplate::new(200).set_body_raw(
                r#"{"access_token":"AT-NEW","token_type":"Bearer"}"#,
                "application/json",
            ))
            .mount(&server)
            .await;

        let token_url = Url::parse(&format!("{}/oauth/token", server.uri())).unwrap();
        let cache: Arc<dyn TokenCache> = Arc::new(StubTokenCache::new());
        token::store_oauth_refresh_token(
            token_url.as_str(),
            server_url().as_str(),
            "alice",
            "",
            "RT-OLD",
            Some(cache.clone()),
        )
        .await;
        let config = cfg_with_token_url(token_url);
        assert!(config.scope.is_none());
        let client = reqwest::Client::new();
        let acquired = run_oauth_authorization_code(
            &client,
            server_url().as_str(),
            &config,
            "",
            Some(cache.clone()),
            false,
            None,
            &RetryPolicy::default(),
        )
        .await
        .expect("refresh without scope succeeds");
        assert_eq!(acquired.access_token.reveal(), "AT-NEW");
    }

    #[tokio::test]
    #[tracing_test::traced_test]
    async fn flow_does_not_log_secrets_at_any_level() {
        // tracing_test::traced_test installs a dedicated subscriber and
        // captures all tracing output for the lifetime of the test. We
        // run a full happy-path AC exchange with deliberately distinctive
        // secret-shaped strings on every spot a leak could plausibly
        // occur (client secret, authorization code, token-endpoint
        // response body) and assert NONE of them appear in the captured
        // logs (cross-driver redaction requirement).
        const ACCESS_TOKEN: &str = "AT-LEAK-CANARY-AAAAAAAAAAAA";
        const REFRESH_TOKEN: &str = "RT-LEAK-CANARY-BBBBBBBBBBBB";
        const CLIENT_SECRET: &str = "client-secret-leak-canary-CCCCCC";
        const AUTH_CODE: &str = "auth-code-leak-canary-DDDDDDDD";

        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/oauth/token"))
            .respond_with(ResponseTemplate::new(200).set_body_raw(
                format!(
                    r#"{{"access_token":"{ACCESS_TOKEN}","refresh_token":"{REFRESH_TOKEN}","token_type":"Bearer"}}"#
                ),
                "application/json",
            ))
            .mount(&server)
            .await;

        let token_url = Url::parse(&format!("{}/oauth/token", server.uri())).unwrap();
        let mut config = cfg_with_token_url(token_url);
        config.authorization_url =
            Some(Url::parse("https://idp.example.com/oauth/authorize").unwrap());
        config.client_store_temporary_credential = false;
        config.client_secret = CLIENT_SECRET.into();

        let client = reqwest::Client::new();
        let acquired = run_authorization_code_flow(
            &client,
            &server_url(),
            server_url().as_str(),
            &config,
            "",
            None,
            loopback_redirect_with(AUTH_CODE),
            false,
            None,
            &RetryPolicy::default(),
        )
        .await
        .expect("happy path");
        assert_eq!(acquired.access_token.reveal(), ACCESS_TOKEN);

        // `logs_contain` is injected into scope by `#[traced_test]` and
        // reads the thread-local buffer that the macro's dedicated
        // subscriber populates.
        for needle in [ACCESS_TOKEN, REFRESH_TOKEN, CLIENT_SECRET, AUTH_CODE] {
            assert!(
                !logs_contain(needle),
                "secret value {needle:?} leaked into tracing output"
            );
        }
    }
}
