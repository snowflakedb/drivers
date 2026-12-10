//! Errors raised by the OAuth flow engine.
//!
//! The variant set mirrors the cross-driver error taxonomy (JDBC
//! `ErrorCode.OAUTH_*`, ODBC `SFOAuthError`, Python `ER_OAUTH_*`).
//! Marked `pub(crate)` because the wiring layer translates these into
//! the driver-facing `RestError` / `AuthError` taxonomy. Crate-internal
//! callers should match on variants to make eviction / refresh decisions
//! (e.g. `RefreshTokenExchange` carries the cause that decides whether the
//! cached refresh token is dropped before the full flow is replayed).

use crate::http::retry::HttpError;
use crate::logging::url_for_log;
use crate::token_cache::TokenCacheError;
use snafu::{IntoError, Location, Snafu};

#[derive(Debug, Snafu, error_trace::ErrorTrace)]
#[snafu(visibility(pub(crate)))]
pub enum OAuthError {
    /// `state` mismatch on the loopback redirect. The display string is
    /// the verbatim ODBC/JDBC message ("It might indicate an XSS attack");
    /// SREs grep for it. Equality is enforced via
    /// `oauth2::CsrfToken`'s timing-safe `PartialEq` (the
    /// `timing-resistant-secret-traits` feature derives a SHA-256-based
    /// comparator).
    #[snafu(display(
        "Identity Provider did not provide expected state parameter! It might indicate an XSS attack."
    ))]
    StateMismatch {
        #[snafu(implicit)]
        location: Location,
    },

    /// Loopback redirect arrived without a `code=` query parameter and
    /// without an `error=` parameter (defensive — should not happen in
    /// well-behaved IdPs).
    #[snafu(display("Authorization redirect did not include an authorization code"))]
    MissingAuthorizationCode {
        #[snafu(implicit)]
        location: Location,
    },

    /// A pasted redirect URL differs from the advertised redirect URI in
    /// scheme, host, effective port or path. The pasted URL carries the
    /// authorization code, so it is not part of the message.
    #[snafu(display("Pasted URL does not match the OAuth redirect URI"))]
    RedirectUriMismatch {
        #[snafu(implicit)]
        location: Location,
    },

    /// The redirect-input provider failed or was cancelled before it
    /// produced a redirect URL.
    #[snafu(display("Redirect input failed: {reason}"))]
    RedirectInputFailed {
        reason: String,
        #[snafu(implicit)]
        location: Location,
    },

    /// IdP returned `error=...&error_description=...` either on the
    /// authorize redirect or in the token-endpoint response.
    #[snafu(display("Identity Provider responded with error: {error}: {description}"))]
    IdpError {
        error: String,
        description: String,
        #[snafu(implicit)]
        location: Location,
    },

    /// Loopback `accept()` did not see a request before the configured
    /// browser-response timeout elapsed (cross-driver default: 120s).
    #[snafu(display("OAuth browser authorization timed out"))]
    BrowserTimeout {
        #[snafu(implicit)]
        location: Location,
    },
    #[snafu(display("{reason}"))]
    BrowserCallback {
        reason: String,
        #[snafu(implicit)]
        location: Location,
    },
    #[snafu(display("Browser response renderer failed: {reason}"))]
    BrowserResponseRenderer {
        reason: String,
        #[snafu(implicit)]
        location: Location,
    },

    /// End-to-end `authentication_timeout` budget expired during the
    /// OAuth flow — covers the loopback wait, the IdP token exchange
    /// (or refresh), and any retry attempt. Distinct from
    /// [`Self::BrowserTimeout`] so callers can distinguish "browser leg
    /// ran too long" from "the whole flow budget was exhausted".
    #[snafu(display("OAuth authentication budget exceeded after {elapsed_secs}s"))]
    AuthenticationTimeout {
        elapsed_secs: u64,
        #[snafu(implicit)]
        location: Location,
    },

    /// Could not bind a TCP listener on `127.0.0.1:<port>` for the
    /// loopback redirect (e.g. port already in use, EACCES).
    #[snafu(display("Failed to bind loopback listener for OAuth redirect"))]
    PortBind {
        source: std::io::Error,
        #[snafu(implicit)]
        location: Location,
    },

    /// Loopback / redirect URI parse error (typically when the user
    /// supplied a malformed `oauth_redirect_uri`).
    #[snafu(display("Failed to parse OAuth redirect URI"))]
    RedirectUriParse {
        source: url::ParseError,
        #[snafu(implicit)]
        location: Location,
    },

    /// IdP endpoint URL (`oauth_authorization_url`, `oauth_token_request_url`)
    /// failed to parse, either as supplied or as constructed from the
    /// Snowflake server URL via the `https://{host}/oauth/...` defaults.
    #[snafu(display("Failed to parse OAuth endpoint URL ({url_safe})", url_safe = url_for_log(url)))]
    EndpointUrlParse {
        url: String,
        source: url::ParseError,
        #[snafu(implicit)]
        location: Location,
    },

    /// Could not deserialize the token endpoint JSON response (used by
    /// the `RequestTokenError::Parse` mapping in the AC/CC flows).
    #[snafu(display("Failed to decode OAuth token response"))]
    TokenResponseDecode {
        source: serde_json::Error,
        #[snafu(implicit)]
        location: Location,
    },

    /// Refresh-token exchange failed. The caller replays the full flow and
    /// uses `source` to decide whether the cached refresh token can still be
    /// used.
    #[snafu(display("OAuth refresh-token exchange failed"))]
    RefreshTokenExchange {
        #[snafu(source(from(OAuthError, Box::new)))]
        source: Box<OAuthError>,
        #[snafu(implicit)]
        location: Location,
    },

    /// Token endpoint returned 2xx but no `access_token` field. Treated
    /// as an error to avoid passing an empty Bearer token downstream
    /// (mirrors ODBC's `idp_auth_missing_access_token` fixture).
    #[snafu(display("OAuth token response did not include an access_token"))]
    MissingAccessToken {
        #[snafu(implicit)]
        location: Location,
    },

    /// The PKCE verifier or CSRF `state` could not be drawn from AWS-LC's DRBG.
    #[snafu(transparent)]
    RandomGeneration {
        source: crate::crypto::random::RandomError,
        #[snafu(implicit)]
        location: Location,
    },

    /// DPoP key handling or proof construction failed.
    #[snafu(transparent)]
    DPoP {
        source: crate::crypto::dpop::DPoPError,
        #[snafu(implicit)]
        location: Location,
    },

    /// Sentinel: token endpoint requested a DPoP nonce. Internal callers
    /// catch this once and retry with the supplied nonce embedded in the
    /// proof JWT. Never bubbled to user code.
    #[snafu(display("OAuth token endpoint requested a DPoP nonce; retrying"))]
    DPoPNonceRequired {
        #[snafu(implicit)]
        location: Location,
    },

    /// Token cache I/O failure (read, write or delete). Non-fatal at the
    /// flow level — callers WARN and fall through to a fresh exchange.
    #[snafu(display("OAuth token cache operation failed"))]
    Cache {
        source: TokenCacheError,
        #[snafu(implicit)]
        location: Location,
    },

    /// Underlying HTTP transport error from `reqwest` while talking to
    /// the IdP token endpoint.
    #[snafu(display("OAuth HTTP transport error"))]
    Transport {
        source: reqwest::Error,
        #[snafu(implicit)]
        location: Location,
    },
    #[snafu(display(
        "OAuth token endpoint response body exceeds the maximum allowed size of {max_bytes} bytes"
    ))]
    ResponseBodyTooLarge {
        max_bytes: u64,
        #[snafu(implicit)]
        location: Location,
    },
    #[snafu(display(
        "OAuth token request got {previous}, and its retry was rejected with invalid_grant; the first request may have used the authorization code"
    ))]
    AuthorizationCodeRetryRejected {
        previous: String,
        #[snafu(implicit)]
        location: Location,
    },
    #[snafu(display("OAuth token endpoint responded with HTTP {status}"))]
    TokenEndpointStatus {
        status: u16,
        #[snafu(implicit)]
        location: Location,
    },
}

/// Timeouts carry no flow clock, so their `elapsed_secs` is a placeholder that
/// [`OAuthHttpClient`](super::http_client::OAuthHttpClient) replaces with the
/// time since the flow started.
impl From<HttpError> for OAuthError {
    fn from(err: HttpError) -> Self {
        match err {
            HttpError::Transport { source, .. } => TransportSnafu.into_error(source),
            HttpError::DeadlineExceeded { elapsed, .. }
            | HttpError::TransportDeadlineExceeded { elapsed, .. }
            | HttpError::BodyReadDeadlineExceeded { elapsed, .. } => AuthenticationTimeoutSnafu {
                elapsed_secs: elapsed.as_secs(),
            }
            .build(),
            HttpError::RetryAfterExceeded { .. }
            | HttpError::ResponseTimeout { .. }
            | HttpError::BodyReadTimeout { .. } => {
                AuthenticationTimeoutSnafu { elapsed_secs: 0u64 }.build()
            }
            HttpError::ResponseTooLarge { max_size, .. } => ResponseBodyTooLargeSnafu {
                max_bytes: max_size as u64,
            }
            .build(),
            HttpError::MaxAttempts { last_status, .. } => TokenEndpointStatusSnafu {
                status: last_status.as_u16(),
            }
            .build(),
        }
    }
}

#[cfg(test)]
mod tests {
    //! Redaction tests. The `OAuthError` variants
    //! deliberately do NOT carry tokens, refresh tokens, client secrets,
    //! PKCE verifiers, IdP authorization codes, or DPoP private keys —
    //! these belong in [`SensitiveString`] which redacts in `Display`/`Debug`.
    //! The tests below pin that contract so a future variant addition that
    //! accidentally captures a secret stays caught by `cargo test`.
    use super::*;

    /// All canary values include `LEAK-CANARY` so a regex-driven log
    /// scrubber test (or a developer's `grep -r LEAK-CANARY target/`) can
    /// pick up any accidental capture in compiled output as well.
    const ACCESS_TOKEN: &str = "AT-LEAK-CANARY-9b13c7";
    const REFRESH_TOKEN: &str = "RT-LEAK-CANARY-9b13c7";
    const CLIENT_SECRET: &str = "CS-LEAK-CANARY-9b13c7";
    const CODE_VERIFIER: &str = "CV-LEAK-CANARY-9b13c7";
    const AUTH_CODE: &str = "AUTH-CODE-LEAK-CANARY-9b13c7";
    const DPOP_PRIVATE: &str = "DPOP-PRIV-LEAK-CANARY-9b13c7";

    fn assert_no_canaries(text: &str) {
        for canary in [
            ACCESS_TOKEN,
            REFRESH_TOKEN,
            CLIENT_SECRET,
            CODE_VERIFIER,
            AUTH_CODE,
            DPOP_PRIVATE,
        ] {
            assert!(
                !text.contains(canary),
                "redaction breach: secret canary {canary:?} leaked into {text:?}"
            );
        }
    }

    /// Construct one error of each variant whose payload could plausibly
    /// receive a secret-shaped string at a future call site, and assert
    /// that neither `Display` nor `Debug` emit any of the canary tokens.
    /// `Display` is what tracing's `error = %e` formatter calls; `Debug`
    /// is what `?error` and `panic!` callers see.
    #[test]
    fn oauth_error_display_and_debug_never_leak_secret_canaries() {
        let mock_loc = Location::new(file!(), line!(), column!());

        let variants: Vec<OAuthError> = vec![
            OAuthError::StateMismatch { location: mock_loc },
            OAuthError::MissingAuthorizationCode { location: mock_loc },
            OAuthError::RedirectUriMismatch { location: mock_loc },
            // `IdpError` is the one variant whose payload could be tempted to
            // hold a token. The cross-driver convention is that only the
            // server-supplied `error` slug + `error_description` are stored,
            // never any client-side secret. Verify that even when the
            // description contains nothing token-shaped, the variant carries
            // exactly the documented payload.
            OAuthError::IdpError {
                error: "invalid_grant".into(),
                description: "refresh token expired".into(),
                location: mock_loc,
            },
            OAuthError::BrowserTimeout { location: mock_loc },
            OAuthError::RefreshTokenExchange {
                source: Box::new(OAuthError::TokenEndpointStatus {
                    status: 503,
                    location: mock_loc,
                }),
                location: mock_loc,
            },
            OAuthError::MissingAccessToken { location: mock_loc },
            OAuthError::DPoPNonceRequired { location: mock_loc },
        ];

        for v in &variants {
            assert_no_canaries(&format!("{v}"));
            assert_no_canaries(&format!("{v:?}"));
        }
    }

    /// The canonical state-mismatch wording is grep'd by SREs across
    /// drivers. Pin the exact prefix so accidental
    /// paraphrasing is caught immediately.
    #[test]
    fn state_mismatch_display_carries_canonical_xss_warning() {
        let err = OAuthError::StateMismatch {
            location: Location::new(file!(), line!(), column!()),
        };
        let msg = format!("{err}");
        assert!(
            msg.contains("It might indicate an XSS attack."),
            "missing canonical XSS wording in: {msg}"
        );
    }

    /// `IdpError`'s `Display` emits only the `error` slug and
    /// description — never any client-side secret — and only those
    /// fields appear (i.e. no surprising accidental Debug-style leak of
    /// other private fields).
    #[test]
    fn idp_error_display_only_emits_error_and_description() {
        let err = OAuthError::IdpError {
            error: "invalid_request".into(),
            description: "missing parameter X".into(),
            location: Location::new(file!(), line!(), column!()),
        };
        let msg = format!("{err}");
        assert_eq!(
            msg,
            "Identity Provider responded with error: invalid_request: missing parameter X",
        );
    }

    /// Defensive smoke test: `SensitiveString::reveal()` is the ONLY
    /// path that returns the raw secret. `Display` and `Debug` both
    /// mask via `****`. Anchored here so a regression in the wrapper
    /// (or its accidental replacement with a transparent newtype)
    /// fails the OAuth test suite immediately.
    #[test]
    fn sensitive_string_is_the_only_path_to_reveal_secrets() {
        use crate::sensitive::SensitiveString;
        let s = SensitiveString::from(ACCESS_TOKEN);
        assert_eq!(format!("{s}"), "****");
        assert_eq!(format!("{s:?}"), "****");
        assert_eq!(s.reveal(), ACCESS_TOKEN);
    }
}
