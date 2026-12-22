use error_trace::ErrorTrace;
use snafu::{Location, Snafu};
use std::time::Duration;

pub use crate::apis::database_driver_v1::query::QueryResponseProcessingError;
pub use crate::apis::database_driver_v1::statement::StatementError;
use crate::chunks::ChunkError;
pub use crate::config::ConfigError;
use crate::config::ConfigErrorContext;
use crate::config::param_registry::param_names;
pub use crate::rest::snowflake::RestError;
use crate::rest::snowflake::master_token_terminal_detail;
pub use crate::rest::snowflake::workload_identity::AttestationError;
use crate::rest::snowflake::{
    SQLSTATE_CONNECTION_WAS_NOT_ESTABLISHED, SQLSTATE_TIMEOUT_EXPIRED, SnowflakeErrorContext,
};
use crate::tls::error::TlsError;
use crate::token_cache::TokenCacheError;

/// What the abort-request an operation fires on its own behalf, when it is
/// cancelled or reaches its client-side query deadline, achieved.
///
/// "No abort was issued" is `Option::None`, not a variant here.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CancellationAbortResult {
    /// The server acknowledged the abort. The request was *processed* — not a
    /// guarantee the query had stopped by the time this was recorded.
    Aborted,
    /// The server reported the query was not running, so there was nothing to
    /// abort.
    NotRunning,
    /// The abort was issued but its result is unknown: it failed, or it had not
    /// finished when the cancelled or timed-out caller was released (see
    /// `cleanup_wait`).
    NotConfirmed,
}

/// Variants are `#[non_exhaustive]`: wrappers can match them but cannot construct them.
#[derive(Debug, Snafu, ErrorTrace)]
#[snafu(visibility(pub(crate)))]
pub enum ApiError {
    #[non_exhaustive]
    #[snafu(display("File transfers have been disabled."))]
    FileTransfersDisabled {
        #[snafu(implicit)]
        location: Location,
    },
    #[non_exhaustive]
    #[snafu(display("Failed to create runtime"))]
    RuntimeCreation {
        #[snafu(implicit)]
        location: Location,
        source: std::io::Error,
    },
    #[non_exhaustive]
    #[snafu(display("Configuration error: {source}"))]
    Configuration {
        #[snafu(implicit)]
        location: Location,
        #[snafu(source(from(ConfigError, Box::new)))]
        source: Box<ConfigError>,
    },
    #[non_exhaustive]
    #[snafu(display("Invalid argument: {argument}"))]
    InvalidArgument {
        argument: String,
        #[snafu(implicit)]
        location: Location,
    },
    #[non_exhaustive]
    #[snafu(display("{feature} is not supported"))]
    NotImplemented {
        feature: String,
        #[snafu(implicit)]
        location: Location,
    },
    #[non_exhaustive]
    #[snafu(display("Failed to login: {source}"))]
    Login {
        #[snafu(implicit)]
        location: Location,
        #[snafu(source(from(RestError, Box::new)))]
        source: Box<RestError>,
    },
    #[non_exhaustive]
    #[snafu(display("Failed to lock connection"))]
    ConnectionLock {
        #[snafu(implicit)]
        location: Location,
    },
    #[non_exhaustive]
    #[snafu(display("Connection not initialized"))]
    ConnectionNotInitialized {
        #[snafu(implicit)]
        location: Location,
    },
    #[non_exhaustive]
    #[snafu(display("Connection is closed"))]
    ConnectionClosed {
        #[snafu(implicit)]
        location: Location,
    },
    #[non_exhaustive]
    #[snafu(display("TLS client creation failed: {source}"))]
    TlsClientCreation {
        #[snafu(source(from(TlsError, Box::new)))]
        source: Box<TlsError>,
        #[snafu(implicit)]
        location: Location,
    },
    #[non_exhaustive]
    #[snafu(display("Failed to lock statement"))]
    StatementLocking {
        #[snafu(implicit)]
        location: Location,
    },
    #[non_exhaustive]
    #[snafu(display("Failed to lock database"))]
    DatabaseLocking {
        #[snafu(implicit)]
        location: Location,
    },
    #[non_exhaustive]
    #[snafu(display("Failed to process query response: {source}"))]
    QueryResponseProcess {
        #[snafu(implicit)]
        location: Location,
        #[snafu(source(from(QueryResponseProcessingError, Box::new)))]
        source: Box<QueryResponseProcessingError>,
    },
    #[non_exhaustive]
    #[snafu(display("Failed to refresh session: {source}"))]
    SessionRefresh {
        #[snafu(implicit)]
        location: Location,
        #[snafu(source(from(RestError, Box::new)))]
        source: Box<RestError>,
    },
    #[non_exhaustive]
    #[snafu(display("Statement error: {source}"))]
    Statement {
        #[snafu(implicit)]
        location: Location,
        source: StatementError,
    },
    #[non_exhaustive]
    #[snafu(display("{source}"))]
    Query {
        #[snafu(implicit)]
        location: Location,
        #[snafu(source(from(RestError, Box::new)))]
        source: Box<RestError>,
    },
    #[non_exhaustive]
    #[snafu(display("HTTP request failed: {context}: {source}"))]
    HttpRequest {
        context: String,
        #[snafu(implicit)]
        location: Location,
        source: reqwest::Error,
    },
    #[non_exhaustive]
    #[snafu(display("Token request failed: {source}"))]
    TokenRequest {
        #[snafu(implicit)]
        location: Location,
        #[snafu(source(from(RestError, Box::new)))]
        source: Box<RestError>,
    },
    #[non_exhaustive]
    #[snafu(display("{}", master_token_terminal_detail(*master_token_gs_code)))]
    MasterTokenTerminal {
        /// The GS code the server sent (390113/390114/390115), or `None` when
        /// expiry was predicted from a locally-tracked deadline with no
        /// server round-trip.
        master_token_gs_code: Option<i32>,
        #[snafu(implicit)]
        location: Location,
    },
    #[non_exhaustive]
    #[snafu(display("Logout failed: {message}"))]
    Logout {
        message: String,
        #[snafu(implicit)]
        location: Location,
    },
    #[non_exhaustive]
    #[snafu(display("Invalid refresh state: {message}"))]
    InvalidRefreshState {
        message: String,
        #[snafu(implicit)]
        location: Location,
    },
    #[non_exhaustive]
    #[snafu(display(
        "MFA token caching was requested but the token cache failed to initialize: {source}"
    ))]
    TokenCacheInitialization {
        source: TokenCacheError,
        #[snafu(implicit)]
        location: Location,
    },
    #[non_exhaustive]
    #[snafu(display("Failed to fetch chunk data"))]
    ChunkFetch {
        source: ChunkError,
        #[snafu(implicit)]
        location: Location,
    },
    #[non_exhaustive]
    #[snafu(display("Failed to parse Arrow IPC data"))]
    ArrowParse {
        source: arrow::error::ArrowError,
        #[snafu(implicit)]
        location: Location,
    },
    #[non_exhaustive]
    #[snafu(display("Failed to decode JSON chunk data"))]
    JsonChunkDecode {
        source: arrow::error::ArrowError,
        #[snafu(implicit)]
        location: Location,
    },
    #[non_exhaustive]
    #[snafu(display("Background chunk-decode task failed to join"))]
    BlockingTaskJoin {
        source: tokio::task::JoinError,
        #[snafu(implicit)]
        location: Location,
    },
    #[non_exhaustive]
    #[snafu(display("Failed to encode inline JSON rowset as Arrow IPC"))]
    InlineJsonEncode {
        #[snafu(implicit)]
        location: Location,
        source: ChunkError,
    },
    #[non_exhaustive]
    #[snafu(display("Failed to encode query bindings"))]
    BindingEncode {
        #[snafu(implicit)]
        location: Location,
        source: serde_json::Error,
    },
    #[non_exhaustive]
    #[snafu(display("Invalid column metadata for '{column}'"))]
    InvalidColumnMetadata {
        column: String,
        #[snafu(implicit)]
        location: Location,
        source: crate::rest::snowflake::query_response::QueryResponseError,
    },
    #[non_exhaustive]
    #[snafu(display("Failed to decode base64 chunk data"))]
    Base64Decode {
        source: base64::DecodeError,
        #[snafu(implicit)]
        location: Location,
    },
    #[non_exhaustive]
    #[snafu(display("Unsupported queryResultFormat reported by the server: '{format}'"))]
    UnsupportedQueryResultFormat {
        format: String,
        #[snafu(implicit)]
        location: Location,
    },
    #[non_exhaustive]
    #[snafu(display("Stage binding failed: {source}"))]
    StageBinding {
        #[snafu(source(from(crate::stage_binding::StageBindingError, Box::new)))]
        source: Box<crate::stage_binding::StageBindingError>,
        #[snafu(implicit)]
        location: Location,
    },
    #[non_exhaustive]
    #[snafu(display(
        "Query timed out after {budget:?}{details}",
        details = statement_timeout
            .map(|timeout| format!(" ({timeout:?} statement timeout plus client grace)"))
            .unwrap_or_default()
    ))]
    QueryTimeout {
        budget: Duration,
        statement_timeout: Option<Duration>,
        request_id: String,
        abort: CancellationAbortResult,
        #[snafu(implicit)]
        location: Location,
    },
    #[non_exhaustive]
    #[snafu(display("Query cancel timed out after {timeout:?}"))]
    CancelTimeout {
        timeout: Duration,
        request_id: String,
        #[snafu(implicit)]
        location: Location,
    },
    /// The operation observed its [`OperationCtx`](crate::apis::operation_ctx::OperationCtx)
    /// token being cancelled and unwound cooperatively.
    ///
    /// Raised by the operation itself, not synthesised at the FFI boundary, so
    /// callers below the protobuf layer (Node, in-process Rust) see the same
    /// typed error the protobuf layer maps to `ERROR_KIND_CANCELLED`.
    #[non_exhaustive]
    #[snafu(display("Operation was cancelled"))]
    Cancelled {
        /// What the abort-request fired on cancellation achieved. `None` when no
        /// abort was issued — the operation submitted no query, or was cancelled
        /// before its query reached the server.
        ///
        /// Attached by the operation that owns the abort (`query_submit::AbortReport`),
        /// not by whoever raises the error.
        abort: Option<CancellationAbortResult>,
        #[snafu(implicit)]
        location: Location,
    },
    #[non_exhaustive]
    #[snafu(display("Failed to write upload stream chunk to spool buffer: {source}"))]
    SpoolBufferWrite {
        #[snafu(implicit)]
        location: Location,
        source: std::io::Error,
    },
    #[non_exhaustive]
    #[snafu(display(
        "Invalid workload_identity_provider: '{provider}'. Allowed values: {}",
        crate::config::rest_parameters::WifProvider::allowed_values()
    ))]
    InvalidWifProvider {
        provider: String,
        #[snafu(implicit)]
        location: Location,
    },
    #[non_exhaustive]
    #[snafu(display("Workload Identity Federation attestation failed: {source}"))]
    WorkloadIdentityAttestation {
        #[snafu(implicit)]
        location: Location,
        #[snafu(source(from(AttestationError, Box::new)))]
        source: Box<AttestationError>,
    },
}

impl ApiError {
    /// synthesized argument error - #[track_caller]` records the call site
    #[track_caller]
    pub fn invalid_argument(argument: impl Into<String>) -> Self {
        Self::InvalidArgument {
            argument: argument.into(),
            location: Location::default(),
        }
    }

    pub(crate) fn snowflake_context(&self) -> SnowflakeErrorContext {
        match self {
            ApiError::Query { source, .. }
            | ApiError::Login { source, .. }
            | ApiError::SessionRefresh { source, .. }
            | ApiError::TokenRequest { source, .. } => source.snowflake_context(),
            ApiError::QueryTimeout { request_id, .. }
            | ApiError::CancelTimeout { request_id, .. } => SnowflakeErrorContext {
                vendor_code: None,
                sql_state: Some(SQLSTATE_TIMEOUT_EXPIRED.to_string()),
                query_id: None,
                request_id: Some(request_id.clone()),
                http_status: None,
            },
            ApiError::MasterTokenTerminal {
                master_token_gs_code,
                ..
            } => SnowflakeErrorContext {
                vendor_code: *master_token_gs_code,
                sql_state: Some(SQLSTATE_CONNECTION_WAS_NOT_ESTABLISHED.to_string()),
                query_id: None,
                request_id: None,
                http_status: None,
            },
            // no wildcard - explicit empty arms
            ApiError::FileTransfersDisabled { .. }
            | ApiError::RuntimeCreation { .. }
            | ApiError::Configuration { .. }
            | ApiError::InvalidArgument { .. }
            | ApiError::NotImplemented { .. }
            | ApiError::ConnectionLock { .. }
            | ApiError::ConnectionNotInitialized { .. }
            | ApiError::ConnectionClosed { .. }
            | ApiError::TlsClientCreation { .. }
            | ApiError::StatementLocking { .. }
            | ApiError::DatabaseLocking { .. }
            | ApiError::QueryResponseProcess { .. }
            | ApiError::Statement { .. }
            | ApiError::HttpRequest { .. }
            | ApiError::Logout { .. }
            | ApiError::InvalidRefreshState { .. }
            | ApiError::TokenCacheInitialization { .. }
            | ApiError::ChunkFetch { .. }
            | ApiError::ArrowParse { .. }
            | ApiError::JsonChunkDecode { .. }
            | ApiError::BlockingTaskJoin { .. }
            | ApiError::InlineJsonEncode { .. }
            | ApiError::BindingEncode { .. }
            | ApiError::InvalidColumnMetadata { .. }
            | ApiError::Base64Decode { .. }
            | ApiError::UnsupportedQueryResultFormat { .. }
            | ApiError::StageBinding { .. }
            | ApiError::Cancelled { .. }
            | ApiError::SpoolBufferWrite { .. }
            | ApiError::InvalidWifProvider { .. }
            | ApiError::WorkloadIdentityAttestation { .. } => SnowflakeErrorContext::default(),
        }
    }

    pub(crate) fn parameter_context(&self) -> ConfigErrorContext {
        match self {
            ApiError::Configuration { source, .. } => source.exception_context(),
            ApiError::InvalidColumnMetadata { column, .. } => ConfigErrorContext {
                parameter: Some(format!("column: {column}")),
                ..ConfigErrorContext::default()
            },
            ApiError::InvalidWifProvider { provider, .. } => ConfigErrorContext {
                parameter: Some("provider".to_string()),
                parameter_value: Some(provider.clone()),
                ..ConfigErrorContext::default()
            },
            ApiError::Login { source, .. } if source.is_browser_flow_timeout() => {
                ConfigErrorContext {
                    parameter: Some(param_names::AUTHENTICATION_TIMEOUT.into()),
                    ..ConfigErrorContext::default()
                }
            }
            // no wildcard - explicit empty arms
            ApiError::FileTransfersDisabled { .. }
            | ApiError::RuntimeCreation { .. }
            | ApiError::InvalidArgument { .. }
            | ApiError::NotImplemented { .. }
            | ApiError::Login { .. }
            | ApiError::ConnectionLock { .. }
            | ApiError::ConnectionNotInitialized { .. }
            | ApiError::ConnectionClosed { .. }
            | ApiError::TlsClientCreation { .. }
            | ApiError::StatementLocking { .. }
            | ApiError::DatabaseLocking { .. }
            | ApiError::QueryResponseProcess { .. }
            | ApiError::SessionRefresh { .. }
            | ApiError::Statement { .. }
            | ApiError::Query { .. }
            | ApiError::HttpRequest { .. }
            | ApiError::TokenRequest { .. }
            | ApiError::MasterTokenTerminal { .. }
            | ApiError::Logout { .. }
            | ApiError::InvalidRefreshState { .. }
            | ApiError::TokenCacheInitialization { .. }
            | ApiError::ChunkFetch { .. }
            | ApiError::ArrowParse { .. }
            | ApiError::JsonChunkDecode { .. }
            | ApiError::BlockingTaskJoin { .. }
            | ApiError::InlineJsonEncode { .. }
            | ApiError::BindingEncode { .. }
            | ApiError::Base64Decode { .. }
            | ApiError::UnsupportedQueryResultFormat { .. }
            | ApiError::StageBinding { .. }
            | ApiError::QueryTimeout { .. }
            | ApiError::CancelTimeout { .. }
            | ApiError::Cancelled { .. }
            | ApiError::SpoolBufferWrite { .. }
            | ApiError::WorkloadIdentityAttestation { .. } => ConfigErrorContext::default(),
        }
    }
}

/// Wrapper-neutral structured metadata extracted from an [`ApiError`].
///
/// Fields remain `None` when the underlying error does not carry that
/// diagnostic. Wrappers can translate the values into their native error
/// types without matching sf_core's internal error variants.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct ErrorDiagnostics {
    /// Snowflake's numeric server error code.
    pub vendor_code: Option<i32>,
    /// SQLSTATE supplied by the server (returned verbatim), else one sf_core
    /// assigns for the failure type (`28000` rejected credentials, `08001`
    /// connection not established or re-authentication required, `HYT00`
    /// timeout), else one mapped from the vendor code when sf_core has a
    /// canonical mapping. Token and session-refresh errors with a vendor code
    /// always get `08001`, so the mapping never applies to them.
    pub sql_state: Option<String>,
    /// Server-assigned Snowflake query ID.
    pub query_id: Option<String>,
    /// Client-generated request ID used to submit the query.
    pub request_id: Option<String>,
}

impl ApiError {
    /// Returns structured diagnostics suitable for any language or driver wrapper.
    ///
    /// The server-provided SQLSTATE is authoritative. Otherwise sf_core uses
    /// the SQLSTATE for the failure type (`28000` rejected login credentials,
    /// `08001` connection not established or re-authentication required for
    /// login, session, and token errors, `HYT00` timeouts), and finally falls
    /// back to its vendor-code mapping for any other error that carries a
    /// vendor code, including login errors that are neither a credential
    /// rejection nor re-authentication. No diagnostic is inferred from
    /// human-readable message text.
    #[must_use]
    pub fn diagnostics(&self) -> ErrorDiagnostics {
        let context = self.snowflake_context();

        ErrorDiagnostics {
            vendor_code: context.vendor_code,
            sql_state: context.sql_state,
            query_id: context.query_id,
            request_id: context.request_id,
        }
    }
}
