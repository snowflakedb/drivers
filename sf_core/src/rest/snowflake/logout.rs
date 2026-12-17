//! Session logout functionality
//!
//! Handles HTTP requests to `/session?delete=true` to terminate server sessions.
//! Returns `RestError` like other Snowflake REST operations (login, query),
//! enabling `RefreshContext` to handle 390112 token refresh automatically.

use crate::config::rest_parameters::ClientInfo;
use crate::config::retry::RetryPolicy;
use crate::http::dpop::{DPoPBinding, DPoPSessionKey};
use crate::http::retry::{HttpContext, execute_with_retry};
use crate::rest::snowflake::{
    HttpRetrySnafu, LogoutSnafu, QueryIds, RestError, SESSION_GONE, SESSION_TOKEN_EXPIRED,
    SessionExpiredSnafu, SnowflakeResponseError, UrlJoinSnafu, apply_service_name_header,
    parse_gs_code_or_unavailable, parse_service_name_header, user_agent,
};
use crate::sensitive::SensitiveString;
use reqwest::{Method, header};
use snafu::ResultExt;
use url::Url;

/// Response from the logout endpoint
#[derive(Debug, serde::Deserialize)]
struct LogoutResponse {
    success: bool,
    message: Option<String>,
    code: Option<String>,
}

/// Send a logout request to terminate the Snowflake session.
///
/// This is a pure HTTP function that sends `POST /session?delete=true` to the
/// Snowflake server. Returns `RestError` to enable `RefreshContext` token refresh.
///
/// # Error handling
///
/// - SESSION_GONE (390111) → `Ok(())` (session already terminated, true success)
/// - SESSION_TOKEN_EXPIRED (390112) → `Err(RestError::SessionExpired)`
///   (signals `RefreshContext` to refresh master token and retry)
/// - Other Snowflake codes → `Err(RestError::Logout { code, message })`
/// - Non-2xx with non-JSON body → `Err(RestError::InvalidSnowflakeResponse { ResponseStatus })`
/// - HTTP transport/retry errors → `Err(RestError::HttpRetry)`
#[tracing::instrument(skip(client, session_token, service_name, dpop_key))]
pub async fn logout_session(
    client: &reqwest::Client,
    server_url: &str,
    session_token: &SensitiveString,
    client_info: &ClientInfo,
    retry_policy: &RetryPolicy,
    service_name: Option<&str>,
    dpop_key: Option<&DPoPSessionKey>,
) -> Result<(), RestError> {
    tracing::info!("Initiating session logout");

    // Construct logout URL
    let logout_url = Url::parse(server_url)
        .and_then(|base| base.join("/session"))
        .context(UrlJoinSnafu { path: "/session" })?;

    // Generate request ID (static across retries for idempotency)
    let request_id = uuid::Uuid::new_v4();

    tracing::debug!(
        %request_id,
        %logout_url,
        "Logout request parameters"
    );

    let user_agent = user_agent(client_info);
    let service_name_header = parse_service_name_header(service_name)?;

    // Logout is POST but idempotent server-side (safe to retry)
    let http_ctx = HttpContext::new(Method::POST, "/session")
        .with_idempotent(true)
        .allow_post_retry()
        .with_dpop(dpop_key.map(|key| DPoPBinding::new(key, session_token.reveal())));

    let build_request = || {
        // request_guid is regenerated on each retry, requestId stays the same
        let retry_request_guid = uuid::Uuid::new_v4();

        let request = client
            .post(logout_url.clone())
            .query(&[
                ("delete", "true"),
                ("requestId", &request_id.to_string()),
                ("request_guid", &retry_request_guid.to_string()),
            ])
            .header(
                header::AUTHORIZATION,
                format!("Snowflake Token=\"{}\"", session_token.reveal()),
            )
            .header(header::CONTENT_TYPE, "application/json")
            .header(header::ACCEPT, "application/snowflake")
            .header(header::USER_AGENT, &user_agent);
        apply_service_name_header(request, service_name_header.as_ref())
            .json(&serde_json::json!({}))
        // NO .timeout() - execute_with_retry applies it dynamically
    };

    let response = execute_with_retry(&build_request, &http_ctx, retry_policy, |resp| async move {
        Ok(resp)
    })
    .await
    .context(HttpRetrySnafu {
        context: "logout",
        ids: QueryIds::default(),
    })?;

    // Read response body as text first (avoids crash on non-JSON responses)
    let status = response.status();
    let body_text = response.text().await.ok().unwrap_or_default();

    // Try to parse as JSON
    let parsed: Option<LogoutResponse> = serde_json::from_str(&body_text).ok();

    match parsed {
        Some(logout_response) => {
            tracing::debug!(
                success = logout_response.success,
                status = %status,
                "Logout response received"
            );
            handle_logout_response(logout_response)
        }
        None => {
            // Non-JSON response (e.g. proxy HTML page)
            if status.is_success() {
                // 2xx but non-JSON is unexpected — treat as success with warning
                tracing::warn!(
                    status = %status,
                    body_len = body_text.len(),
                    "Logout returned 2xx with non-JSON body, treating as success"
                );
                Ok(())
            } else {
                // Non-2xx with non-JSON body (e.g. proxy error page)
                // Log only body length — do not log the body content to avoid
                // leaking proxy HTML, WAF block pages, or internal server details.
                tracing::warn!(
                    status = %status,
                    body_len = body_text.len(),
                    "Logout returned non-2xx with non-JSON body"
                );
                Err(RestError::InvalidSnowflakeResponse {
                    source: SnowflakeResponseError::ResponseStatus {
                        status,
                        message: "Unexpected server response during logout".to_string(),
                        location: snafu::Location::default(),
                    },
                    location: snafu::Location::default(),
                })
            }
        }
    }
}

/// Handle a parsed JSON logout response from Snowflake.
fn handle_logout_response(response: LogoutResponse) -> Result<(), RestError> {
    if response.success {
        tracing::info!("Session logout completed successfully");
        return Ok(());
    }

    let message = response
        .message
        .unwrap_or_else(|| "Unknown error".to_string());
    let code = parse_gs_code_or_unavailable(response.code.as_deref());

    // SESSION_GONE (390111) means session already terminated — this is success
    if code == SESSION_GONE {
        tracing::info!(
            code = SESSION_GONE,
            "Session already gone (390111) - treating as successful logout"
        );
        return Ok(());
    }

    // SESSION_TOKEN_EXPIRED (390112) — signal RefreshContext to refresh token and retry
    if code == SESSION_TOKEN_EXPIRED {
        tracing::info!(
            code = SESSION_TOKEN_EXPIRED,
            "Session token expired (390112) - signaling token refresh"
        );
        return SessionExpiredSnafu.fail();
    }

    // Other Snowflake errors
    tracing::warn!(code, %message, "Logout failed with error");
    LogoutSnafu { message, code }.fail()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_session_gone_error_code() {
        assert_eq!(SESSION_GONE, 390111);
    }

    #[test]
    fn test_session_token_expired_error_code() {
        assert_eq!(SESSION_TOKEN_EXPIRED, 390112);
    }

    #[test]
    fn test_handle_success_response() {
        let response = LogoutResponse {
            success: true,
            message: None,
            code: None,
        };
        assert!(handle_logout_response(response).is_ok());
    }

    #[test]
    fn test_handle_session_gone_390111() {
        let response = LogoutResponse {
            success: false,
            message: Some("Session gone".to_string()),
            code: Some("390111".to_string()),
        };
        assert!(handle_logout_response(response).is_ok());
    }

    #[test]
    fn test_handle_session_token_expired_390112() {
        let response = LogoutResponse {
            success: false,
            message: Some("Token expired".to_string()),
            code: Some("390112".to_string()),
        };
        let err = handle_logout_response(response).unwrap_err();
        // Should be RestError::SessionExpired so RefreshContext can retry
        assert!(
            matches!(err, RestError::SessionExpired { .. }),
            "Expected SessionExpired, got: {err:?}"
        );
    }

    #[test]
    fn test_handle_other_error_code() {
        let response = LogoutResponse {
            success: false,
            message: Some("Bad request".to_string()),
            code: Some("400".to_string()),
        };
        let err = handle_logout_response(response).unwrap_err();
        assert!(
            matches!(err, RestError::Logout { code: 400, .. }),
            "Expected Logout with code 400, got: {:?}",
            err
        );
    }

    #[tokio::test]
    async fn logout_on_a_bound_session_carries_a_proof_for_the_session_token() {
        use crate::config::rest_parameters::test_fixtures::test_client_info;
        use crate::crypto::dpop::test_fixtures::{decode_jwt, token_hash};
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/session"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(serde_json::json!({ "success": true })),
            )
            .mount(&server)
            .await;
        let key = crate::http::dpop::test_fixtures::session_key();

        logout_session(
            &reqwest::Client::new(),
            &server.uri(),
            &SensitiveString::from("session-token".to_owned()),
            &test_client_info(),
            &RetryPolicy::default(),
            None,
            Some(&key),
        )
        .await
        .expect("logout");

        let requests = server.received_requests().await.unwrap();
        let (_, claims) = decode_jwt(requests[0].headers["DPoP"].to_str().unwrap());
        assert_eq!(claims["htu"], format!("{}/session", server.uri()));
        assert_eq!(claims["ath"], token_hash("session-token"));
    }
}
