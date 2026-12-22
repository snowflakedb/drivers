//! Wrapper-facing classification of [`ApiError`].

use super::error::{ApiError, CancellationAbortResult, QueryResponseProcessingError};
use crate::compression_types::CompressionTypeError;
use crate::config::ConfigErrorClass;
use crate::config::connection_config::ValidationCode;
use crate::file_manager::FileManagerError;
use crate::rest::snowflake::{self, RestError};
use std::fmt;

/// Classification of an [`ApiError`] for wrapper exception mapping.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorKind {
    Unspecified,
    AuthenticationError,
    NotImplemented,
    InvalidArgument,
    Io,
    Cancelled,
    InternalError,
    MissingParameter,
    InvalidParameterValue,
    LoginError,
    LocalFileNotFound,
    RemoteFileNotFound,
    AmbiguousRemoteFile,
    UnsupportedCompression,
    QueryFailed,
    Timeout,
    StageBinding,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HttpStatus(reqwest::StatusCode);

impl HttpStatus {
    pub fn code(&self) -> u16 {
        self.0.as_u16()
    }

    pub fn reason(&self) -> Option<&'static str> {
        self.0.canonical_reason()
    }
}

impl From<reqwest::StatusCode> for HttpStatus {
    fn from(status: reqwest::StatusCode) -> Self {
        Self(status)
    }
}

impl fmt::Display for HttpStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.code())?;
        if let Some(reason) = self.reason() {
            write!(f, " {reason}")?;
        }
        Ok(())
    }
}

impl ApiError {
    pub fn kind(&self) -> ErrorKind {
        kind_of(self)
    }

    pub fn vendor_code(&self) -> Option<i32> {
        self.snowflake_context().vendor_code
    }

    pub fn sql_state(&self) -> Option<String> {
        self.snowflake_context().sql_state
    }

    pub fn query_id(&self) -> Option<String> {
        self.snowflake_context().query_id
    }

    pub fn request_id(&self) -> Option<String> {
        self.snowflake_context().request_id
    }

    pub fn http_status(&self) -> Option<HttpStatus> {
        self.snowflake_context().http_status.map(HttpStatus::from)
    }

    pub fn parameter(&self) -> Option<String> {
        self.parameter_context().parameter
    }

    pub fn parameter_value(&self) -> Option<String> {
        self.parameter_context().parameter_value
    }

    pub fn validation_code(&self) -> Option<ValidationCode> {
        self.parameter_context().validation_code
    }

    pub fn reauthentication_required(&self) -> bool {
        reauthentication_required(self)
    }

    pub fn terminates_session(&self) -> bool {
        terminates_session(self)
    }

    pub fn root_cause(&self) -> Option<String> {
        extract_root_cause(self)
    }

    pub fn cancellation_abort_outcome(&self) -> Option<CancellationAbortResult> {
        match self {
            ApiError::Cancelled { abort, .. } => *abort,
            ApiError::QueryTimeout { abort, .. } => Some(*abort),
            _ => None,
        }
    }
}

fn kind_from_config_class(value: ConfigErrorClass) -> ErrorKind {
    match value {
        ConfigErrorClass::MissingParameter => ErrorKind::MissingParameter,
        ConfigErrorClass::InvalidParameterValue => ErrorKind::InvalidParameterValue,
        ConfigErrorClass::InternalError => ErrorKind::InternalError,
    }
}

fn kind_from_query_response(value: &QueryResponseProcessingError) -> ErrorKind {
    match value {
        QueryResponseProcessingError::FileUpload { source, .. }
        | QueryResponseProcessingError::FileDownload { source, .. } => match source {
            FileManagerError::NoFilesMatched { .. } => ErrorKind::LocalFileNotFound,
            FileManagerError::CompressionType {
                source: CompressionTypeError::UnsupportedCompressionType { .. },
                ..
            } => ErrorKind::UnsupportedCompression,
            // A too-large source file / stage object is an input
            // error, not a driver fault — surface it as
            // `InvalidArgument` rather than `InternalError`.
            s if s.is_file_too_large() => ErrorKind::InvalidArgument,
            FileManagerError::XpBackendTransfer { source, .. } => kind_from_backend_error(source),
            // Everything else here (Io, UploadBatch, cloud
            // transport errors, ...) is an environmental/transfer
            // failure, not an internal driver bug — `Io` maps to
            // `OperationalError` on the Python side, matching the
            // reference connector's own classification for the
            // same class of failure.
            _ => ErrorKind::Io,
        },
        QueryResponseProcessingError::RemoteFileNotFound { .. } => ErrorKind::RemoteFileNotFound,
        QueryResponseProcessingError::AmbiguousRemoteFile { .. } => ErrorKind::AmbiguousRemoteFile,
        QueryResponseProcessingError::BatchRead {
            source: super::query::ReadBatchesError::Backend { source, .. },
            ..
        } => kind_from_backend_error(source),
        // no wildcard - explicit empty arms
        QueryResponseProcessingError::UploadResultsConversion { .. }
        | QueryResponseProcessingError::DownloadResultsConversion { .. }
        | QueryResponseProcessingError::BatchRead { .. }
        | QueryResponseProcessingError::UnsupportedCommand { .. }
        | QueryResponseProcessingError::FileTransferPreparation { .. } => ErrorKind::InternalError,
    }
}

/// Classify a REST failure that escaped through `ApiError::Query`.
fn kind_from_backend_error(source: &crate::xp_backend::XpHostError) -> ErrorKind {
    match source.code {
        crate::xp_backend::error_codes::UNSUPPORTED => ErrorKind::NotImplemented,
        crate::xp_backend::error_codes::INVALID_ARGUMENT => ErrorKind::InvalidArgument,
        crate::xp_backend::error_codes::SOURCE_READ => ErrorKind::Io,
        code if code > 0 => ErrorKind::QueryFailed,
        _ => ErrorKind::InternalError,
    }
}

fn kind_from_query_rest_error(err: &RestError) -> ErrorKind {
    match err {
        RestError::QueryFailed { .. } => ErrorKind::QueryFailed,
        RestError::Backend { source, .. } => kind_from_backend_error(source),
        RestError::OperationTimeout { .. } => ErrorKind::Timeout,
        RestError::Communication { .. } | RestError::HttpRetry { .. } => ErrorKind::Io,
        RestError::InvalidHeaderValue { .. } => ErrorKind::InvalidArgument,
        RestError::DPoPBindingUnsupported { .. } => ErrorKind::InvalidArgument,
        RestError::Authentication { .. }
        | RestError::NativeOkta { .. }
        | RestError::ExternalBrowser { .. }
        | RestError::OAuthFlow { .. }
        | RestError::DPoPBinding { .. }
        | RestError::DPoPSessionNotBound { .. }
        | RestError::WorkloadIdentityAttestation { .. }
        | RestError::WifSdkHttpClient { .. }
        | RestError::LoginError { .. }
        | RestError::SessionRefresh { .. }
        | RestError::SessionRefreshFailed { .. }
        | RestError::SessionExpired { .. }
        | RestError::MasterTokenTerminal { .. }
        | RestError::MissingMasterToken { .. }
        | RestError::TokenRequestHttp { .. }
        | RestError::TokenRequestFailed { .. } => ErrorKind::AuthenticationError,
        RestError::InvalidSnowflakeResponse { .. }
        | RestError::RequestConstruction { .. }
        | RestError::CrlValidation { .. }
        | RestError::UrlJoin { .. }
        | RestError::Heartbeat { .. }
        | RestError::MissingResponseField { .. }
        | RestError::Logout { .. }
        | RestError::InvalidUrl { .. }
        | RestError::PayloadEncode { .. }
        | RestError::AsyncPollResultNotFound { .. }
        | RestError::MissingResultUrl { .. }
        | RestError::MissingQueryId { .. } => ErrorKind::InternalError,
    }
}

fn kind_of(error: &ApiError) -> ErrorKind {
    match error {
        ApiError::Configuration { .. } => kind_from_config_class(error.parameter_context().class),
        ApiError::QueryResponseProcess { source, .. } => kind_from_query_response(source),

        ApiError::InvalidColumnMetadata { .. } => ErrorKind::InvalidArgument,
        ApiError::InvalidWifProvider { .. } => ErrorKind::InvalidParameterValue,
        ApiError::WorkloadIdentityAttestation { source, .. }
            if source.is_fips_mode_unavailable() =>
        {
            ErrorKind::AuthenticationError
        }
        ApiError::WorkloadIdentityAttestation { .. } => ErrorKind::InvalidParameterValue,

        ApiError::Login { source, .. } => match source.as_ref() {
            RestError::LoginError {
                reauthentication_required: true,
                ..
            } => ErrorKind::AuthenticationError,
            RestError::LoginError { .. } => ErrorKind::LoginError,
            RestError::OperationTimeout { .. } => ErrorKind::Timeout,
            RestError::Backend { source, .. } => kind_from_backend_error(source),
            _ => ErrorKind::AuthenticationError,
        },
        ApiError::TlsClientCreation { .. }
        | ApiError::SessionRefresh { .. }
        | ApiError::MasterTokenTerminal { .. }
        | ApiError::TokenCacheInitialization { .. }
        | ApiError::TokenRequest { .. } => ErrorKind::AuthenticationError,

        ApiError::InvalidArgument { .. } | ApiError::ConnectionClosed { .. } => {
            ErrorKind::InvalidArgument
        }
        ApiError::NotImplemented { .. } => ErrorKind::NotImplemented,

        ApiError::HttpRequest { .. } | ApiError::FileTransfersDisabled { .. } => ErrorKind::Io,
        ApiError::StageBinding { .. } => ErrorKind::StageBinding,
        ApiError::QueryTimeout { .. } | ApiError::CancelTimeout { .. } => ErrorKind::Timeout,
        ApiError::Cancelled { .. } => ErrorKind::Cancelled,

        ApiError::Query { source, .. } => kind_from_query_rest_error(source),
        ApiError::Statement { .. }
        | ApiError::ConnectionLock { .. }
        | ApiError::StatementLocking { .. }
        | ApiError::DatabaseLocking { .. }
        | ApiError::ConnectionNotInitialized { .. }
        | ApiError::InvalidRefreshState { .. }
        | ApiError::Logout { .. }
        | ApiError::RuntimeCreation { .. }
        | ApiError::ChunkFetch { .. }
        | ApiError::ArrowParse { .. }
        | ApiError::JsonChunkDecode { .. }
        | ApiError::BlockingTaskJoin { .. }
        | ApiError::InlineJsonEncode { .. }
        | ApiError::BindingEncode { .. }
        | ApiError::Base64Decode { .. }
        | ApiError::UnsupportedQueryResultFormat { .. }
        // Local temp-file / in-memory spool I/O failure while buffering a
        // chunked upload-stream chunk — a driver-side fault, not caller input.
        | ApiError::SpoolBufferWrite { .. } => ErrorKind::InternalError,
    }
}

fn reauthentication_required(error: &ApiError) -> bool {
    match error {
        ApiError::MasterTokenTerminal { .. } => true,
        ApiError::Login { source, .. } => matches!(
            source.as_ref(),
            RestError::LoginError {
                reauthentication_required: true,
                ..
            }
        ),
        _ => false,
    }
}

fn terminates_session(error: &ApiError) -> bool {
    match error {
        ApiError::MasterTokenTerminal { .. } => true,
        ApiError::Query { source, .. } => {
            matches!(source.as_ref(), RestError::MasterTokenTerminal { .. })
                || snowflake::reports_session_gone(source)
        }
        ApiError::SessionRefresh { source, .. } => match source.as_ref() {
            RestError::SessionRefreshFailed { code, .. } => {
                snowflake::is_unrecoverable_session(*code)
            }
            _ => false,
        },
        _ => false,
    }
}

/// Walk the `source()` chain to the deepest error and return its message.
/// Returns `None` when the error has no source (i.e. the message itself is
/// already the root cause).
fn extract_root_cause(error: &dyn std::error::Error) -> Option<String> {
    let mut deepest: Option<&dyn std::error::Error> = None;
    let mut current = error.source();
    while let Some(cause) = current {
        deepest = Some(cause);
        current = cause.source();
    }
    deepest.map(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rest::snowflake::{QueryIds, RestError};
    use snafu::location;

    fn loc() -> snafu::Location {
        location!()
    }

    fn query(source: RestError) -> ApiError {
        ApiError::Query {
            location: loc(),
            source: Box::new(source),
        }
    }

    #[test]
    fn invalid_argument_is_the_public_constructor() {
        let err = ApiError::invalid_argument("multi-statement results are not supported yet");
        assert_eq!(err.kind(), ErrorKind::InvalidArgument);
        assert!(err.to_string().contains("multi-statement"));
        let ApiError::InvalidArgument { location, .. } = &err else {
            panic!("expected InvalidArgument");
        };
        assert!(
            location.file.contains("error_kind.rs"),
            "track_caller should record this test, got {}",
            location.file
        );
    }

    #[test]
    fn cancelled_projects_kind() {
        let err = ApiError::Cancelled {
            abort: None,
            location: loc(),
        };
        assert_eq!(err.kind(), ErrorKind::Cancelled);
        assert!(!err.reauthentication_required());
    }

    #[test]
    fn query_failed_projects_query_failed_kind() {
        let err = query(RestError::QueryFailed {
            message: "boom".to_owned(),
            code: Some(1003),
            sql_state: Some("42000".to_owned()),
            ids: QueryIds::default(),
            location: loc(),
            query_context: None,
        });
        assert_eq!(err.kind(), ErrorKind::QueryFailed);
    }

    #[test]
    fn query_operation_timeout_projects_timeout_kind() {
        let err = query(RestError::OperationTimeout {
            operation: "query".to_owned(),
            budget: std::time::Duration::from_secs(1),
            ids: QueryIds::default(),
            location: loc(),
        });
        assert_eq!(err.kind(), ErrorKind::Timeout);
    }

    #[test]
    fn query_http_retry_projects_io_kind() {
        let err = query(RestError::HttpRetry {
            context: "query",
            ids: QueryIds::default(),
            source: crate::http::retry::HttpError::MaxAttempts {
                attempts: 3,
                last_status: reqwest::StatusCode::SERVICE_UNAVAILABLE,
                location: loc(),
            },
            location: loc(),
        });
        assert_eq!(err.kind(), ErrorKind::Io);
    }

    #[test]
    fn batch_read_backend_unsupported_projects_not_implemented() {
        let err = ApiError::QueryResponseProcess {
            location: loc(),
            source: Box::new(QueryResponseProcessingError::BatchRead {
                source: crate::apis::database_driver_v1::query::ReadBatchesError::Backend {
                    source: crate::xp_backend::XpHostError::unsupported("download_query_chunk"),
                    location: loc(),
                },
                location: loc(),
            }),
        };
        assert_eq!(err.kind(), ErrorKind::NotImplemented);
    }

    #[test]
    fn backend_error_kind_preserves_actionable_categories() {
        for (code, expected) in [
            (
                crate::xp_backend::error_codes::UNSUPPORTED,
                ErrorKind::NotImplemented,
            ),
            (
                crate::xp_backend::error_codes::INVALID_ARGUMENT,
                ErrorKind::InvalidArgument,
            ),
            (1003, ErrorKind::QueryFailed),
            (
                crate::xp_backend::error_codes::PROTOCOL,
                ErrorKind::InternalError,
            ),
        ] {
            let err = query(RestError::Backend {
                source: crate::xp_backend::XpHostError::new(code, "backend error"),
                location: loc(),
            });
            assert_eq!(err.kind(), expected);
        }
    }

    #[test]
    fn login_backend_error_kind_preserves_actionable_categories() {
        let err = ApiError::Login {
            source: Box::new(RestError::Backend {
                source: crate::xp_backend::XpHostError::invalid_argument("invalid login input"),
                location: loc(),
            }),
            location: loc(),
        };

        assert_eq!(err.kind(), ErrorKind::InvalidArgument);
    }

    #[test]
    fn query_session_expired_projects_authentication_kind() {
        let err = query(RestError::SessionExpired { location: loc() });
        assert_eq!(err.kind(), ErrorKind::AuthenticationError);
    }

    #[test]
    fn missing_master_token_projects_authentication_kind() {
        let err = query(RestError::MissingMasterToken {
            operation: "token request",
            location: loc(),
        });
        assert_eq!(err.kind(), ErrorKind::AuthenticationError);
        assert_eq!(
            err.root_cause().as_deref(),
            Some("This session has no master token, so token request cannot be performed")
        );
    }

    #[test]
    fn wif_sdk_fips_failure_projects_authentication_kind() {
        let err = query(RestError::WifSdkHttpClient {
            source: Box::new(crate::tls::error::TlsError::FipsModeUnavailable { location: loc() }),
            location: loc(),
        });
        assert_eq!(err.kind(), ErrorKind::AuthenticationError);
    }

    #[test]
    fn attestation_fips_failure_projects_authentication_kind() {
        let err = ApiError::WorkloadIdentityAttestation {
            source: Box::new(
                crate::rest::snowflake::workload_identity::AttestationError::CryptoProvider {
                    source: Box::new(crate::tls::error::TlsError::FipsModeUnavailable {
                        location: loc(),
                    }),
                    location: loc(),
                },
            ),
            location: loc(),
        };
        assert_eq!(err.kind(), ErrorKind::AuthenticationError);
    }

    #[test]
    fn non_fips_attestation_failure_keeps_legacy_kind() {
        let err = ApiError::WorkloadIdentityAttestation {
            source: Box::new(
                crate::rest::snowflake::workload_identity::AttestationError::DisallowedHost {
                    host: "not-snowflake.example".to_owned(),
                    reason: "not allowed",
                    location: loc(),
                },
            ),
            location: loc(),
        };
        assert_eq!(err.kind(), ErrorKind::InvalidParameterValue);
    }

    #[test]
    fn login_without_reauth_projects_login_error_kind() {
        let err = ApiError::Login {
            location: loc(),
            source: Box::new(RestError::LoginError {
                message: "bad password".to_owned(),
                code: 390100,
                reauthentication_required: false,
                location: loc(),
            }),
        };
        assert_eq!(err.kind(), ErrorKind::LoginError);
        assert!(!err.reauthentication_required());
    }

    #[test]
    fn rejected_login_names_no_parameter() {
        let rejected = ApiError::Login {
            location: loc(),
            source: Box::new(RestError::LoginError {
                message: "bad password".to_owned(),
                code: 390100,
                reauthentication_required: false,
                location: loc(),
            }),
        };

        assert_eq!(rejected.parameter(), None);
    }

    #[test]
    fn login_with_reauth_projects_authentication_kind() {
        let err = ApiError::Login {
            location: loc(),
            source: Box::new(RestError::LoginError {
                message: "reauth".to_owned(),
                code: 390195,
                reauthentication_required: true,
                location: loc(),
            }),
        };
        assert_eq!(err.kind(), ErrorKind::AuthenticationError);
        assert!(err.reauthentication_required());
    }

    #[test]
    fn session_refresh_failed_does_not_require_reauthentication() {
        let err = ApiError::SessionRefresh {
            source: Box::new(RestError::SessionRefreshFailed {
                message: "Session no longer exists.".to_owned(),
                code: snowflake::SESSION_GONE,
                location: loc(),
            }),
            location: loc(),
        };
        assert!(!err.reauthentication_required());
    }

    #[test]
    fn error_status_from_snowflake_projects_code_and_standard_reason() {
        let err = query(RestError::InvalidSnowflakeResponse {
            source: snowflake::SnowflakeResponseError::ResponseStatus {
                status: reqwest::StatusCode::INTERNAL_SERVER_ERROR,
                message: "Server Error".to_owned(),
                location: loc(),
            },
            location: loc(),
        });
        let status = err.http_status().expect("status is projected");
        assert_eq!(status.code(), 500);
        assert_eq!(status.reason(), Some("Internal Server Error"));
        assert_eq!(status.to_string(), "500 Internal Server Error");
    }

    #[test]
    fn http_status_without_a_standard_reason_displays_only_the_code() {
        let status = HttpStatus::from(reqwest::StatusCode::from_u16(599).expect("valid code"));
        assert_eq!(status.reason(), None);
        assert_eq!(status.to_string(), "599");
    }

    #[test]
    fn errors_without_an_http_response_have_no_http_status() {
        assert_eq!(ApiError::invalid_argument("row mode").http_status(), None);
    }
}
