use super::invalid_argument;
use crate::apis::database_driver_v1::ChunkDataWithDescriptor;
use crate::apis::database_driver_v1::ColumnMetadata as NativeColumnMetadata;
use crate::apis::database_driver_v1::ConnectionInfo;
use crate::apis::database_driver_v1::ExecuteQueryResult as NativeExecuteQueryResult;
use crate::apis::database_driver_v1::Handle;
use crate::apis::database_driver_v1::InlineData;
use crate::apis::database_driver_v1::ResultSetDescriptor as NativeResultSetDescriptor;
use crate::apis::database_driver_v1::ResultSetInfo as NativeResultSetInfo;
use crate::apis::database_driver_v1::Setting;
use crate::apis::database_driver_v1::error::{
    CancellationAbortResult, InlineJsonEncodeSnafu, InvalidColumnMetadataSnafu,
};
use crate::apis::database_driver_v1::{ApiError, BindingType, DataPtr, ErrorKind as CoreErrorKind};
use crate::apis::database_driver_v1::{
    ValidationCode as CoreValidationCode, ValidationIssue as CoreValidationIssue,
    ValidationSeverity as CoreValidationSeverity,
};
use crate::chunks::{
    ArrowIpcEncodeSnafu, ChunkDownloadData, ChunkError, ChunkFormatKind, ChunkReadSnafu,
    FetchChunkInput, convert_string_rowset_to_arrow_reader,
};
use crate::protobuf::generated::database_driver_v1::result_chunk::Data;
use crate::protobuf::generated::database_driver_v1::*;
use crate::query_types::RowType;
use crate::rest::snowflake::AbortOutcome;
use crate::sensitive::SensitiveString;
use crate::telemetry::wrapper_span::{WrapperSpan, WrapperSpanEvent};
use arrow::array::RecordBatchReader;
use arrow::ffi::FFI_ArrowSchema;
use arrow::ffi_stream::FFI_ArrowArrayStream;
use base64::{Engine, engine::general_purpose::STANDARD as BASE64};
use error_trace::ErrorTrace;
use opentelemetry::trace::Status;
use opentelemetry::{KeyValue, Value as OtelValue};
use snafu::ResultExt;
// ---------------------------------------------------------------------------
// Arrow FFI pointer conversions
// ---------------------------------------------------------------------------

impl From<ArrowArrayStreamPtr> for *mut FFI_ArrowArrayStream {
    fn from(ptr: ArrowArrayStreamPtr) -> Self {
        unsafe { std::ptr::read(ptr.value.as_ptr() as *const *mut FFI_ArrowArrayStream) }
    }
}
#[allow(clippy::from_over_into)]
impl Into<*mut FFI_ArrowSchema> for ArrowSchemaPtr {
    fn into(self) -> *mut FFI_ArrowSchema {
        unsafe { std::ptr::read(self.value.as_ptr() as *const *mut FFI_ArrowSchema) }
    }
}

impl From<*mut FFI_ArrowArrayStream> for ArrowArrayStreamPtr {
    fn from(raw: *mut FFI_ArrowArrayStream) -> Self {
        let len = size_of::<*mut FFI_ArrowArrayStream>();
        let buf_ptr = std::ptr::addr_of!(raw) as *const u8;
        let slice = unsafe { std::slice::from_raw_parts(buf_ptr, len) };
        let vec = slice.to_vec();
        ArrowArrayStreamPtr { value: vec }
    }
}

// ---------------------------------------------------------------------------
// Protobuf ↔ native data pointer / binding conversions
// ---------------------------------------------------------------------------

// Convert protobuf BinaryDataPtr to internal DataPtr.
// Both represent a raw pointer + length; this avoids leaking protobuf types into core.
impl<'a> TryFrom<BinaryDataPtr> for DataPtr<'a> {
    type Error = String;

    fn try_from(proto_ptr: BinaryDataPtr) -> Result<Self, Self::Error> {
        let ptr_bytes: [u8; 8] = proto_ptr
            .value
            .as_slice()
            .try_into()
            .map_err(|_| format!("Pointer must be 8 bytes, got {}", proto_ptr.value.len()))?;
        let ptr_value = u64::from_le_bytes(ptr_bytes);
        let ptr = usize::try_from(ptr_value)
            .map_err(|_| format!("Serialized pointer 0x{ptr_value:X} does not fit in usize"))?
            as *const u8;
        Ok(DataPtr::new(ptr, proto_ptr.length))
    }
}

// Convert protobuf QueryBindings variant to internal BindingType.
impl<'a> TryFrom<query_bindings::BindingType> for BindingType<'a> {
    type Error = String;

    fn try_from(proto: query_bindings::BindingType) -> Result<Self, Self::Error> {
        match proto {
            query_bindings::BindingType::Json(ptr) => Ok(BindingType::Json(ptr.try_into()?)),
            query_bindings::BindingType::Csv(ptr) => Ok(BindingType::Csv(ptr.try_into()?)),
        }
    }
}

// ---------------------------------------------------------------------------
// Handle conversions (proto ↔ native)
// ---------------------------------------------------------------------------

impl From<DatabaseHandle> for Handle {
    fn from(handle: DatabaseHandle) -> Self {
        Handle {
            id: handle.id as u64,
            magic: handle.magic as u64,
        }
    }
}

impl From<Handle> for DatabaseHandle {
    fn from(handle: Handle) -> Self {
        DatabaseHandle {
            id: handle.id as i64,
            magic: handle.magic as i64,
        }
    }
}

impl From<ConnectionHandle> for Handle {
    fn from(handle: ConnectionHandle) -> Self {
        Handle {
            id: handle.id as u64,
            magic: handle.magic as u64,
        }
    }
}

impl From<Handle> for ConnectionHandle {
    fn from(handle: Handle) -> Self {
        ConnectionHandle {
            id: handle.id as i64,
            magic: handle.magic as i64,
        }
    }
}

impl From<StatementHandle> for Handle {
    fn from(handle: StatementHandle) -> Self {
        Handle {
            id: handle.id as u64,
            magic: handle.magic as u64,
        }
    }
}

impl From<Handle> for StatementHandle {
    fn from(handle: Handle) -> Self {
        StatementHandle {
            id: handle.id as i64,
            magic: handle.magic as i64,
        }
    }
}

impl From<ResultSetHandle> for Handle {
    fn from(handle: ResultSetHandle) -> Self {
        Handle {
            id: handle.id as u64,
            magic: handle.magic as u64,
        }
    }
}

impl From<Handle> for ResultSetHandle {
    fn from(handle: Handle) -> Self {
        ResultSetHandle {
            id: handle.id as i64,
            magic: handle.magic as i64,
        }
    }
}

impl From<UploadStreamHandle> for Handle {
    fn from(handle: UploadStreamHandle) -> Self {
        Handle {
            id: handle.id as u64,
            magic: handle.magic as u64,
        }
    }
}

impl From<Handle> for UploadStreamHandle {
    fn from(handle: Handle) -> Self {
        UploadStreamHandle {
            id: handle.id as i64,
            magic: handle.magic as i64,
        }
    }
}

impl From<DownloadStreamHandle> for Handle {
    fn from(handle: DownloadStreamHandle) -> Self {
        Handle {
            id: handle.id as u64,
            magic: handle.magic as u64,
        }
    }
}

impl From<Handle> for DownloadStreamHandle {
    fn from(handle: Handle) -> Self {
        DownloadStreamHandle {
            id: handle.id as i64,
            magic: handle.magic as i64,
        }
    }
}

// ---------------------------------------------------------------------------
// Chunk format conversions (native ↔ proto)
// ---------------------------------------------------------------------------

impl From<ChunkFormatKind> for ChunkFormat {
    fn from(value: ChunkFormatKind) -> Self {
        match value {
            ChunkFormatKind::ArrowIpc => ChunkFormat::ArrowIpc,
            ChunkFormatKind::Json => ChunkFormat::Json,
        }
    }
}

/// Proto `ChunkFormat` → `ChunkFormatKind`; returns `None` for unspecified/unknown values.
pub(super) fn proto_chunk_format_to_kind(value: i32) -> Option<ChunkFormatKind> {
    let format = ChunkFormat::try_from(value).unwrap_or(ChunkFormat::Unspecified);
    match format {
        ChunkFormat::ArrowIpc => Some(ChunkFormatKind::ArrowIpc),
        ChunkFormat::Json => Some(ChunkFormatKind::Json),
        ChunkFormat::Unspecified => None,
    }
}

// ---------------------------------------------------------------------------
// Abort-query outcome conversion (native ↔ proto)
// ---------------------------------------------------------------------------

impl From<AbortOutcome> for AbortQueryOutcome {
    fn from(value: AbortOutcome) -> Self {
        match value {
            AbortOutcome::Aborted => AbortQueryOutcome::Aborted,
            AbortOutcome::NotRunning => AbortQueryOutcome::NotRunning,
        }
    }
}

/// Encode a JSON rowset as a base64 Arrow IPC stream so inline chunks ship uniformly over the proto boundary.
pub(super) fn json_rowset_to_arrow_ipc_base64(
    rowset: &[Vec<Option<String>>],
    row_types: &[RowType],
) -> Result<String, ChunkError> {
    let reader = convert_string_rowset_to_arrow_reader(rowset, row_types)?;
    let schema = reader.schema();
    let mut buf: Vec<u8> = Vec::new();
    {
        let mut writer = arrow_ipc::writer::StreamWriter::try_new(&mut buf, schema.as_ref())
            .context(ArrowIpcEncodeSnafu)?;
        for batch in reader {
            // Iterator error = JSON rowset read/decode failure, not IPC encoding.
            let batch = batch.context(ChunkReadSnafu)?;
            writer.write(&batch).context(ArrowIpcEncodeSnafu)?;
        }
        writer.finish().context(ArrowIpcEncodeSnafu)?;
    }
    Ok(BASE64.encode(&buf))
}

// ---------------------------------------------------------------------------
// Result / chunk / column conversions
// ---------------------------------------------------------------------------

impl TryFrom<&ResultChunk> for FetchChunkInput {
    type Error = DriverException;

    fn try_from(chunk: &ResultChunk) -> Result<Self, Self::Error> {
        let data = chunk
            .data
            .clone()
            .ok_or_else(|| invalid_argument("Chunk data is required"))?;

        Ok(match data {
            Data::Inline(inline) => FetchChunkInput::Inline(inline),
            Data::Remote(remote_chunk) => FetchChunkInput::Remote(ChunkDownloadData {
                url: remote_chunk.url,
                row_count: 0, // row count is not needed for fetching
                uncompressed_size: remote_chunk.uncompressed_size,
                compressed_size: remote_chunk.compressed_size,
                headers: remote_chunk.headers,
            }),
        })
    }
}

impl From<NativeColumnMetadata> for ColumnMetadata {
    fn from(meta: NativeColumnMetadata) -> Self {
        ColumnMetadata {
            fields: meta.fields.into_iter().map(ColumnMetadata::from).collect(),
            name: meta.name,
            r#type: meta.r#type,
            precision: meta.precision,
            scale: meta.scale,
            length: meta.length,
            byte_length: meta.byte_length,
            nullable: meta.nullable,
            dimension: meta.dimension,
            fixed: meta.fixed,
            column_src_database: meta.column_src_database,
            column_src_schema: meta.column_src_schema,
            column_src_table: meta.column_src_table,
            is_auto_increment: meta.is_auto_increment,
            ext_col_type_name: meta.ext_col_type_name,
            udt_output_type: meta.udt_output_type,
        }
    }
}

impl From<ColumnMetadata> for NativeColumnMetadata {
    fn from(meta: ColumnMetadata) -> Self {
        NativeColumnMetadata {
            fields: meta
                .fields
                .into_iter()
                .map(NativeColumnMetadata::from)
                .collect(),
            name: meta.name,
            r#type: meta.r#type,
            precision: meta.precision,
            scale: meta.scale,
            length: meta.length,
            byte_length: meta.byte_length,
            nullable: meta.nullable,
            dimension: meta.dimension,
            fixed: meta.fixed,
            column_src_database: meta.column_src_database,
            column_src_schema: meta.column_src_schema,
            column_src_table: meta.column_src_table,
            is_auto_increment: meta.is_auto_increment,
            ext_col_type_name: meta.ext_col_type_name,
            udt_output_type: meta.udt_output_type,
        }
    }
}

/// Convert a native `ColumnMetadata` into `RowType` via the shared `query_response::RowType` parser.
// TODO: replace the transient shim with a shared type-string → RowType function.
#[allow(clippy::result_large_err)]
pub(super) fn column_metadata_to_row_type(
    column_metadata: &NativeColumnMetadata,
) -> Result<RowType, ApiError> {
    let temp_row_type = crate::rest::snowflake::query_response::RowType {
        name: column_metadata.name.clone(),
        scale: column_metadata.scale.map(|v| v as u64),
        nullable: column_metadata.nullable,
        type_: column_metadata.r#type.clone(),
        byte_length: column_metadata.byte_length.map(|v| v as u64),
        length: column_metadata.length.map(|v| v as u64),
        precision: column_metadata.precision.map(|v| v as u64),
        ext_type_name: if column_metadata.ext_col_type_name.is_empty() {
            None
        } else {
            Some(column_metadata.ext_col_type_name.clone())
        },
        vector_dimension: column_metadata.dimension.map(|v| v as u64),
        dimension: column_metadata.dimension.map(|v| v as u64),
        fixed: Some(column_metadata.fixed),
        database: Some(column_metadata.column_src_database.clone()),
        schema: Some(column_metadata.column_src_schema.clone()),
        table: Some(column_metadata.column_src_table.clone()),
        is_auto_increment: Some(column_metadata.is_auto_increment),
        output_type: if column_metadata.udt_output_type.is_empty() {
            None
        } else {
            Some(column_metadata.udt_output_type.clone())
        },
        fields: None,
    };
    (&temp_row_type)
        .try_into()
        .context(InvalidColumnMetadataSnafu {
            column: column_metadata.name.clone(),
        })
}

fn native_stats_to_proto(
    stats: &Option<crate::rest::snowflake::query_response::Stats>,
) -> Option<QueryStats> {
    stats.as_ref().map(|s| QueryStats {
        num_rows_inserted: s.num_rows_inserted,
        num_rows_updated: s.num_rows_updated,
        num_rows_deleted: s.num_rows_deleted,
        num_dml_duplicates: s.num_dml_duplicates,
    })
}

impl From<NativeResultSetDescriptor> for ResultSetDescriptor {
    fn from(d: NativeResultSetDescriptor) -> Self {
        ResultSetDescriptor {
            query_id: d.query_id,
            columns: d.columns.into_iter().map(ColumnMetadata::from).collect(),
            rows_affected: d.rows_affected,
            row_count: d.row_count,
            statement_type_id: d.statement_type_id,
            sql_state: d.sql_state,
            query_result_format: d.query_result_format,
            stats: native_stats_to_proto(&d.stats),
        }
    }
}

/// `request_id` is `None` only for `connection_get_query_result`, which fetches
/// results for an already-executed query and never generates a new submission UUID.
/// Leaving it `None` there matches legacy `get_results_from_sfqid`, which never
/// set `_request_id` on the outer cursor.
impl From<NativeExecuteQueryResult> for ExecuteQueryResponse {
    fn from(result: NativeExecuteQueryResult) -> Self {
        let (proto_result, request_id) = match result {
            NativeExecuteQueryResult::Single { info, request_id } => (
                execute_query_response::Result::Single(info.into()),
                request_id,
            ),
            NativeExecuteQueryResult::Multi {
                parent,
                query_ids,
                statement_type_ids,
                request_id,
            } => (
                execute_query_response::Result::Multi(MultiStatementResult {
                    parent: Some(parent.into()),
                    query_ids,
                    statement_type_ids,
                }),
                request_id,
            ),
        };
        ExecuteQueryResponse {
            result: Some(proto_result),
            request_id: request_id.map(|id| id.to_string()),
        }
    }
}

/// Wraps a Rust-native `RecordBatchReader` in an Arrow C-stream and returns the
/// FFI pointer the proto responses carry. Keeping this conversion in the
/// protobuf layer lets the core API deal only in `RecordBatchReader`.
pub(super) fn reader_to_arrow_stream_ptr(
    reader: Box<dyn RecordBatchReader + Send>,
) -> ArrowArrayStreamPtr {
    Box::into_raw(Box::new(FFI_ArrowArrayStream::new(reader))).into()
}

impl From<Box<dyn RecordBatchReader + Send>> for ResultSetGetStreamResponse {
    fn from(reader: Box<dyn RecordBatchReader + Send>) -> Self {
        ResultSetGetStreamResponse {
            stream: Some(reader_to_arrow_stream_ptr(reader)),
        }
    }
}

impl From<NativeResultSetInfo> for ResultSetResponse {
    fn from(info: NativeResultSetInfo) -> Self {
        ResultSetResponse {
            result_set_handle: Some(info.handle.into()),
            result_descriptor: Some(info.descriptor.into()),
        }
    }
}

#[allow(clippy::result_large_err)]
fn descriptor_rowset_to_arrow_ipc_base64(
    rowset: &[Vec<Option<String>>],
    descriptor: &NativeResultSetDescriptor,
) -> Result<String, DriverException> {
    let row_types: Vec<RowType> = descriptor
        .columns
        .iter()
        .map(column_metadata_to_row_type)
        .collect::<Result<Vec<_>, _>>()
        .to_protobuf()?;
    json_rowset_to_arrow_ipc_base64(rowset, &row_types)
        .context(InlineJsonEncodeSnafu)
        .to_protobuf()
}

impl TryFrom<ChunkDataWithDescriptor> for ResultSetGetChunksResponse {
    type Error = DriverException;

    fn try_from(value: ChunkDataWithDescriptor) -> Result<Self, Self::Error> {
        let chunk_data = value.chunk_data;
        let descriptor = value.descriptor;

        let columns: Vec<ColumnMetadata> = descriptor
            .columns
            .iter()
            .cloned()
            .map(|c| c.into())
            .collect();

        let mut chunks = Vec::new();

        let inline_base64 = match &chunk_data.inline {
            InlineData::Json(rowset) => {
                Some(descriptor_rowset_to_arrow_ipc_base64(rowset, &descriptor)?)
            }
            InlineData::SchemaOnly(rowtype) => {
                let row_types = rowtype
                    .iter()
                    .map(|rt| {
                        RowType::try_from(rt).context(InvalidColumnMetadataSnafu {
                            column: rt.name.clone(),
                        })
                    })
                    .collect::<Result<Vec<_>, _>>()
                    .to_protobuf()?;
                Some(
                    json_rowset_to_arrow_ipc_base64(&[], &row_types)
                        .context(InlineJsonEncodeSnafu)
                        .to_protobuf()?,
                )
            }
            InlineData::ArrowIpc(b64) => Some(b64.clone()),
            InlineData::None => None,
        };

        if let Some(base64_data) = inline_base64 {
            let remote_rows: i32 = chunk_data.remote_chunks.iter().map(|c| c.row_count).sum();
            let inline_row_count = descriptor
                .rows_affected
                .map(|total| (total as i32).saturating_sub(remote_rows))
                .unwrap_or(0);

            chunks.push(ResultChunk {
                format: ChunkFormat::ArrowIpc as i32,
                data: Some(result_chunk::Data::Inline(base64_data)),
                row_count: inline_row_count,
            });
        }

        for c in &chunk_data.remote_chunks {
            chunks.push(ResultChunk {
                format: ChunkFormat::from(chunk_data.format) as i32,
                data: Some(result_chunk::Data::Remote(RemoteChunk {
                    url: c.url.clone(),
                    headers: c.headers.clone(),
                    compressed_size: c.compressed_size,
                    uncompressed_size: c.uncompressed_size,
                })),
                row_count: c.row_count,
            });
        }

        Ok(ResultSetGetChunksResponse { chunks, columns })
    }
}

impl ConnectionGetInfoResponse {
    /// Build from `ConnectionInfo`, optionally revealing `master_token`.
    ///
    /// `master_token` is only populated when `include_master_token` is true
    /// to minimize accidental exposure of sensitive material. `session_token`,
    /// `proxy_password` and `master_token` are left unset when `omit_credentials`
    /// is true.
    pub(super) fn from_info(
        info: ConnectionInfo,
        include_master_token: bool,
        omit_credentials: bool,
    ) -> Self {
        let reveal = |secret: Option<SensitiveString>| {
            secret
                .filter(|_| !omit_credentials)
                .map(|s| s.reveal().to_string())
        };
        ConnectionGetInfoResponse {
            host: info.host,
            port: info.port,
            server_url: info.server_url,
            session_token: reveal(info.session_token),
            session_id: info.session_id,
            account: info.account,
            user: info.user,
            role: info.role,
            database: info.database,
            schema: info.schema,
            warehouse: info.warehouse,
            master_token: reveal(info.master_token.filter(|_| include_master_token)),
            user_agent: info.user_agent,
            proxy_host: info.proxy_host,
            proxy_port: info.proxy_port,
            proxy_user: info.proxy_user,
            proxy_password: reveal(info.proxy_password),
            no_proxy: info.no_proxy,
            session_token_expires_at_ms: info.session_token_expires_at_ms,
            master_token_expires_at_ms: info.master_token_expires_at_ms,
            server_schema: info.server_schema,
        }
    }
}

impl From<crate::rest::snowflake::QueryStatusResult> for ConnectionGetQueryStatusResponse {
    fn from(result: crate::rest::snowflake::QueryStatusResult) -> Self {
        ConnectionGetQueryStatusResponse {
            status_name: result.status_name,
            error_code: result.error_code,
            error_message: result.error_message,
            end_time: result.end_time,
            start_time: result.start_time,
            total_duration: result.total_duration,
            query_id: result.query_id,
            session_id: result.session_id,
            sql_text: result.sql_text,
            warehouse_id: result.warehouse_id,
            warehouse_name: result.warehouse_name,
            warehouse_external_size: result.warehouse_external_size,
            warehouse_server_type: result.warehouse_server_type,
            state: result.state,
        }
    }
}

// ---------------------------------------------------------------------------
// Setting / config conversions
// ---------------------------------------------------------------------------

pub(super) fn config_setting_to_setting(cs: ConfigSetting) -> Option<Setting> {
    match cs.value? {
        config_setting::Value::StringValue(s) => Some(Setting::String(s)),
        config_setting::Value::IntValue(i) => Some(Setting::Int(i)),
        config_setting::Value::DoubleValue(d) => Some(Setting::Double(d)),
        config_setting::Value::BytesValue(b) => Some(Setting::Bytes(b)),
        config_setting::Value::BoolValue(b) => Some(Setting::Bool(b)),
        config_setting::Value::StringListValue(list) => Some(Setting::StringList(list.values)),
    }
}

pub(super) fn proto_options_to_hashmap(
    options: std::collections::HashMap<String, ConfigSetting>,
) -> std::collections::HashMap<String, Setting> {
    options
        .into_iter()
        .filter_map(|(k, v)| config_setting_to_setting(v).map(|s| (k, s)))
        .collect()
}

// ---------------------------------------------------------------------------
// Validation issue conversion
// ---------------------------------------------------------------------------

pub(super) fn core_validation_code_to_proto(code: CoreValidationCode) -> i32 {
    match code {
        CoreValidationCode::Unspecified => ValidationCode::Unspecified as i32,
        CoreValidationCode::MissingRequired => ValidationCode::MissingRequired as i32,
        CoreValidationCode::InvalidType => ValidationCode::InvalidType as i32,
        CoreValidationCode::InvalidValue => ValidationCode::InvalidValue as i32,
        CoreValidationCode::UnknownParameter => ValidationCode::UnknownParameter as i32,
        CoreValidationCode::DeprecatedParameter => ValidationCode::DeprecatedParameter as i32,
        CoreValidationCode::ConflictingParameters => ValidationCode::ConflictingParameters as i32,
        CoreValidationCode::ConflictingWifParameters => {
            ValidationCode::ConflictingWifParameters as i32
        }
    }
}

pub(super) fn core_validation_issue_to_proto(issue: CoreValidationIssue) -> ValidationIssue {
    let severity = match issue.severity {
        CoreValidationSeverity::Error => ValidationSeverity::Error as i32,
        CoreValidationSeverity::Warning => ValidationSeverity::Warning as i32,
    };
    ValidationIssue {
        severity,
        parameter: issue.parameter,
        message: issue.message,
        code: core_validation_code_to_proto(issue.code),
    }
}

// ---------------------------------------------------------------------------
// Error conversion (ApiError → DriverException)
// ---------------------------------------------------------------------------

impl From<CoreErrorKind> for ErrorKind {
    fn from(value: CoreErrorKind) -> Self {
        match value {
            CoreErrorKind::Unspecified => ErrorKind::Unspecified,
            CoreErrorKind::AuthenticationError => ErrorKind::AuthenticationError,
            CoreErrorKind::NotImplemented => ErrorKind::NotImplemented,
            CoreErrorKind::InvalidArgument => ErrorKind::InvalidArgument,
            CoreErrorKind::Io => ErrorKind::Io,
            CoreErrorKind::Cancelled => ErrorKind::Cancelled,
            CoreErrorKind::InternalError => ErrorKind::InternalError,
            CoreErrorKind::MissingParameter => ErrorKind::MissingParameter,
            CoreErrorKind::InvalidParameterValue => ErrorKind::InvalidParameterValue,
            CoreErrorKind::LoginError => ErrorKind::LoginError,
            CoreErrorKind::LocalFileNotFound => ErrorKind::LocalFileNotFound,
            CoreErrorKind::RemoteFileNotFound => ErrorKind::RemoteFileNotFound,
            CoreErrorKind::AmbiguousRemoteFile => ErrorKind::AmbiguousRemoteFile,
            CoreErrorKind::UnsupportedCompression => ErrorKind::UnsupportedCompression,
            CoreErrorKind::QueryFailed => ErrorKind::QueryFailed,
            CoreErrorKind::Timeout => ErrorKind::Timeout,
            CoreErrorKind::StageBinding => ErrorKind::StageBinding,
        }
    }
}

fn io_class_of(error: &ApiError) -> Option<i32> {
    use crate::apis::database_driver_v1::error::QueryResponseProcessingError;
    use crate::rest::snowflake::RestError;

    if error.kind() != CoreErrorKind::Io {
        return None;
    }
    match error {
        ApiError::FileTransfersDisabled { .. } => None,
        ApiError::HttpRequest { .. } => Some(IoClass::Network as i32),
        ApiError::Query { source, .. } => Some(match source.as_ref() {
            RestError::Communication { .. } | RestError::HttpRetry { .. } => IoClass::Network,
            _ => IoClass::Generic,
        } as i32),
        ApiError::QueryResponseProcess { source, .. } => Some(match source.as_ref() {
            transfer if is_storage_full(transfer) => IoClass::NoSpaceLeft,
            QueryResponseProcessingError::FileUpload { .. } => IoClass::FileUpload,
            QueryResponseProcessingError::FileDownload { .. } => IoClass::FileDownload,
            _ => IoClass::Generic,
        } as i32),
        _ => Some(IoClass::Generic as i32),
    }
}

fn is_storage_full(error: &(dyn std::error::Error + 'static)) -> bool {
    let mut current = Some(error);
    while let Some(cause) = current {
        if cause
            .downcast_ref::<std::io::Error>()
            .is_some_and(|io| io.kind() == std::io::ErrorKind::StorageFull)
        {
            return true;
        }
        current = cause.source();
    }
    false
}

fn to_driver_exception(error: ApiError) -> DriverException {
    let diagnostics = error.diagnostics();
    let error_trace = error
        .error_trace()
        .into_iter()
        .map(|entry| ErrorTraceEntry {
            file: entry.location.file,
            line: entry.location.line,
            column: entry.location.column,
            message: entry.message,
        })
        .collect();
    DriverException {
        message: error.to_string(),
        kind: ErrorKind::from(error.kind()) as i32,
        error_trace,
        vendor_code: diagnostics.vendor_code,
        sql_state: diagnostics.sql_state,
        root_cause: error.root_cause(),
        query_id: diagnostics.query_id,
        request_id: diagnostics.request_id,
        parameter: error.parameter(),
        parameter_value: error.parameter_value(),
        validation_code: error.validation_code().map(core_validation_code_to_proto),
        reauthentication_required: error.reauthentication_required(),
        cancellation_abort_outcome: error
            .cancellation_abort_outcome()
            .map(|a| cancel_abort_to_proto(a) as i32),
        io_class: io_class_of(&error),
    }
}

fn cancel_abort_to_proto(abort: CancellationAbortResult) -> CancellationAbortOutcome {
    match abort {
        CancellationAbortResult::Aborted => CancellationAbortOutcome::Aborted,
        CancellationAbortResult::NotRunning => CancellationAbortOutcome::NotRunning,
        CancellationAbortResult::NotConfirmed => CancellationAbortOutcome::NotConfirmed,
    }
}

// ---------------------------------------------------------------------------
// ToProtobuf trait — converts Result<T, ApiError> → Result<T, DriverException>
// ---------------------------------------------------------------------------

pub(super) trait ToProtobuf<T> {
    #[allow(clippy::result_large_err)]
    fn to_protobuf(self) -> Result<T, DriverException>;
}

impl<T> ToProtobuf<T> for Result<T, ApiError> {
    #[allow(clippy::result_large_err)]
    fn to_protobuf(self) -> Result<T, DriverException> {
        self.map_err(to_driver_exception)
    }
}

impl From<ApiError> for DriverException {
    fn from(error: ApiError) -> Self {
        to_driver_exception(error)
    }
}

pub(crate) fn wrapper_span_from_proto(input: TelemetrySendSpanRequest) -> WrapperSpan {
    let status = match TelemetrySpanStatus::try_from(input.status) {
        Ok(TelemetrySpanStatus::Ok) => Status::Ok,
        Ok(TelemetrySpanStatus::Error) => Status::error(input.status_description),
        Ok(TelemetrySpanStatus::Unset) => Status::Unset,
        Err(_) => {
            tracing::debug!(
                span = %input.name,
                status = input.status,
                "unknown telemetry span status; treating it as unset"
            );
            Status::Unset
        }
    };
    WrapperSpan {
        attributes: attributes_from_proto(&input.name, input.attributes),
        events: input
            .events
            .into_iter()
            .map(|event| WrapperSpanEvent {
                attributes: attributes_from_proto(&event.name, event.attributes),
                name: event.name,
                time_unix_nanos: event.time_unix_nanos,
            })
            .collect(),
        name: input.name,
        scope: input.scope,
        start_unix_nanos: input.start_unix_nanos,
        end_unix_nanos: input.end_unix_nanos,
        status,
    }
}

fn attributes_from_proto(owner: &str, attributes: Vec<TelemetryAttribute>) -> Vec<KeyValue> {
    attributes
        .into_iter()
        .filter_map(|attribute| {
            let Some(value) = attribute.value else {
                tracing::debug!(
                    owner,
                    key = %attribute.key,
                    "dropping telemetry attribute that has no value"
                );
                return None;
            };
            let value = match value {
                telemetry_attribute::Value::StringValue(v) => OtelValue::from(v),
                telemetry_attribute::Value::BoolValue(v) => OtelValue::from(v),
                telemetry_attribute::Value::IntValue(v) => OtelValue::from(v),
                telemetry_attribute::Value::DoubleValue(v) => OtelValue::from(v),
            };
            Some(KeyValue::new(attribute.key, value))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::apis::database_driver_v1::ApiError;
    use crate::apis::database_driver_v1::error::ConfigError;
    use crate::apis::database_driver_v1::error::RestError;
    use crate::config::{ParamKey, param_names};
    use crate::rest::snowflake::{
        GS_CODE_UNAVAILABLE, MASTER_TOKEN_EXPIRED, QueryIds, SESSION_TOKEN_EXPIRED,
        SQLSTATE_CONNECTION_WAS_NOT_ESTABLISHED,
    };
    use snafu::Location;

    fn attribute(key: &str, value: Option<telemetry_attribute::Value>) -> TelemetryAttribute {
        TelemetryAttribute {
            key: key.to_string(),
            value,
        }
    }

    #[test]
    fn wrapper_span_from_proto_maps_status_attributes_and_events() {
        let request = TelemetrySendSpanRequest {
            conn_handle: None,
            name: "ExecuteScalar".to_string(),
            scope: "Client_custom_activity".to_string(),
            start_unix_nanos: 10,
            end_unix_nanos: 20,
            status: TelemetrySpanStatus::Error as i32,
            status_description: "SnowflakeDbException".to_string(),
            attributes: vec![
                attribute(
                    "s",
                    Some(telemetry_attribute::Value::StringValue("v".to_string())),
                ),
                attribute("b", Some(telemetry_attribute::Value::BoolValue(true))),
                attribute("i", Some(telemetry_attribute::Value::IntValue(3))),
                attribute("d", Some(telemetry_attribute::Value::DoubleValue(0.5))),
                attribute("missing", None),
            ],
            events: vec![TelemetrySpanEvent {
                name: "exception".to_string(),
                time_unix_nanos: 15,
                attributes: vec![attribute(
                    "exception.type",
                    Some(telemetry_attribute::Value::StringValue("X".to_string())),
                )],
            }],
        };

        let span = wrapper_span_from_proto(request);

        assert_eq!(
            span,
            WrapperSpan {
                name: "ExecuteScalar".to_string(),
                scope: "Client_custom_activity".to_string(),
                start_unix_nanos: 10,
                end_unix_nanos: 20,
                status: Status::error("SnowflakeDbException"),
                attributes: vec![
                    KeyValue::new("s", "v"),
                    KeyValue::new("b", true),
                    KeyValue::new("i", 3_i64),
                    KeyValue::new("d", 0.5),
                ],
                events: vec![WrapperSpanEvent {
                    name: "exception".to_string(),
                    time_unix_nanos: 15,
                    attributes: vec![KeyValue::new("exception.type", "X")],
                }],
            }
        );
    }

    #[test]
    fn wrapper_span_from_proto_treats_unknown_status_as_unset() {
        let request = TelemetrySendSpanRequest {
            status: 99,
            status_description: "ignored".to_string(),
            ..Default::default()
        };

        assert_eq!(wrapper_span_from_proto(request).status, Status::Unset);
    }

    #[test]
    fn wrapper_span_from_proto_drops_description_of_non_error_status() {
        for (status, expected) in [
            (TelemetrySpanStatus::Ok, Status::Ok),
            (TelemetrySpanStatus::Unset, Status::Unset),
        ] {
            let request = TelemetrySendSpanRequest {
                status: status as i32,
                status_description: "ignored".to_string(),
                ..Default::default()
            };

            assert_eq!(wrapper_span_from_proto(request).status, expected);
        }
    }

    #[test]
    fn wrapper_span_from_proto_keeps_empty_attributes_and_events_empty() {
        let span = wrapper_span_from_proto(TelemetrySendSpanRequest::default());

        assert!(span.attributes.is_empty());
        assert!(span.events.is_empty());
    }

    fn loc() -> Location {
        Location::new("test", 0, 0)
    }

    fn vendor_pair(err: &ApiError) -> (Option<i32>, Option<String>) {
        let diagnostics = err.diagnostics();
        (diagnostics.vendor_code, diagnostics.sql_state)
    }

    fn query_failed(code: Option<i32>, sql_state: Option<&str>) -> ApiError {
        ApiError::Query {
            location: loc(),
            source: Box::new(RestError::QueryFailed {
                message: "test".to_owned(),
                code,
                sql_state: sql_state.map(|s| s.to_owned()),
                ids: QueryIds::default(),
                location: loc(),
                query_context: None,
            }),
        }
    }

    fn login_error(code: i32, reauthentication_required: bool) -> ApiError {
        ApiError::Login {
            location: loc(),
            source: Box::new(RestError::LoginError {
                message: "test".to_owned(),
                code,
                reauthentication_required,
                location: loc(),
            }),
        }
    }

    fn master_token_terminal(code: Option<i32>) -> ApiError {
        ApiError::MasterTokenTerminal {
            master_token_gs_code: code,
            location: loc(),
        }
    }

    #[test]
    fn query_failed_passes_through_server_sql_state() {
        let err = query_failed(Some(1003), Some("42000"));
        assert_eq!(vendor_pair(&err), (Some(1003), Some("42000".to_owned())));
    }

    #[test]
    fn server_sql_state_wins_over_lookup_table() {
        // If the server provides "22000", trust it even though our table maps
        // 100038 → "22003". The wire value is authoritative.
        let err = query_failed(Some(100038), Some("22000"));
        assert_eq!(vendor_pair(&err), (Some(100038), Some("22000".to_owned())));
    }

    #[test]
    fn query_failed_falls_back_to_lookup_when_sql_state_missing() {
        let err = query_failed(Some(100038), None);
        assert_eq!(vendor_pair(&err), (Some(100038), Some("22003".to_owned())));

        let err = query_failed(Some(100078), None);
        assert_eq!(vendor_pair(&err), (Some(100078), Some("22001".to_owned())));

        let err = query_failed(Some(1003), None);
        assert_eq!(vendor_pair(&err), (Some(1003), Some("42000".to_owned())));
    }

    #[test]
    fn unknown_code_with_no_sql_state_stays_none() {
        let err = query_failed(Some(999_999), None);
        assert_eq!(vendor_pair(&err), (Some(999_999), None));
    }

    #[test]
    fn missing_code_and_sql_state_stays_none() {
        let err = query_failed(None, None);
        assert_eq!(vendor_pair(&err), (None, None));
    }

    #[test]
    fn login_credential_rejection_surfaces_code_and_authorization_sql_state() {
        let err = login_error(390100, false);
        assert_eq!(vendor_pair(&err), (Some(390100), Some("28000".to_owned())));
    }

    #[test]
    fn login_non_rejection_non_reauth_code_surfaces_code_with_no_sql_state() {
        // Neither a credential rejection nor reauth-shaped: sql_state stays
        // unset so callers apply their own default.
        let err = login_error(390111, false);
        assert_eq!(vendor_pair(&err), (Some(390111), None));
    }

    #[test]
    fn login_missing_code_sentinel_stays_none() {
        // GS_CODE_UNAVAILABLE is used when the server omitted or sent a
        // non-numeric code; treat as "no vendor code" so callers fall back
        // to their default errno.
        let err = login_error(GS_CODE_UNAVAILABLE, false);
        assert_eq!(vendor_pair(&err), (None, None));
    }

    #[test]
    fn master_token_terminal_populates_vendor_code_and_connection_sql_state() {
        // MasterTokenTerminal codes (390113/390114/390115) never indicate a
        // credential rejection, so sql_state is unconditionally "08001".
        let err = master_token_terminal(Some(390114));
        assert_eq!(vendor_pair(&err), (Some(390114), Some("08001".to_owned())));
    }

    #[test]
    fn master_token_terminal_with_no_server_code_still_gets_connection_sql_state() {
        // Client-predicted expiry with no server round-trip: no vendor_code
        // to surface, but the SQLSTATE classification doesn't depend on
        // having a code.
        let err = master_token_terminal(None);
        assert_eq!(vendor_pair(&err), (None, Some("08001".to_owned())));
    }

    #[test]
    fn login_reauth_flag_now_populates_vendor_code_and_connection_sql_state() {
        // reauthentication_required=true resolves to "08001" regardless of
        // CREDENTIAL_REJECTION_GS_CODES membership.
        let err = login_error(390195, true);
        assert_eq!(vendor_pair(&err), (Some(390195), Some("08001".to_owned())));
    }

    // 100038 maps to "22003" in `sql_state_from_code`, so these pin that the
    // failure-type SQLSTATE is chosen before the vendor-code lookup.
    #[test]
    fn login_reauth_sql_state_beats_vendor_code_mapping() {
        let err = login_error(100038, true);
        assert_eq!(vendor_pair(&err), (Some(100038), Some("08001".to_owned())));
    }

    #[test]
    fn token_and_session_refresh_sql_state_beats_vendor_code_mapping() {
        let token = ApiError::TokenRequest {
            location: loc(),
            source: Box::new(RestError::TokenRequestFailed {
                operation: "test".to_owned(),
                message: "test".to_owned(),
                code: 100038,
                location: loc(),
            }),
        };
        let refresh = ApiError::SessionRefresh {
            location: loc(),
            source: Box::new(RestError::SessionRefreshFailed {
                message: "test".to_owned(),
                code: 100038,
                location: loc(),
            }),
        };
        for err in [token, refresh] {
            assert_eq!(vendor_pair(&err), (Some(100038), Some("08001".to_owned())));
        }
    }

    #[test]
    fn login_without_failure_type_sql_state_falls_back_to_vendor_code_mapping() {
        let err = login_error(100038, false);
        assert_eq!(vendor_pair(&err), (Some(100038), Some("22003".to_owned())));
    }

    #[test]
    fn query_error_to_string_has_no_wrapper_prefixes() {
        // Server errors should surface verbatim: no "Query execution failed:"
        // and no "Query failed:" prefix — matching the legacy Python driver.
        let err = ApiError::Query {
            location: loc(),
            source: Box::new(RestError::QueryFailed {
                message: "SQL compilation error: Object 'FOO' does not exist.".to_owned(),
                code: Some(2003),
                sql_state: Some("42S02".to_owned()),
                ids: QueryIds::default(),
                query_context: None,
                location: loc(),
            }),
        };
        assert_eq!(
            err.to_string(),
            "SQL compilation error: Object 'FOO' does not exist."
        );
    }

    #[test]
    fn query_error_driver_exception_message_has_no_wrapper_prefixes() {
        // End-to-end: the DriverException.message field (what Python reads)
        // should contain only the server error, no wrapper prefixes.
        let err = ApiError::Query {
            location: loc(),
            source: Box::new(RestError::QueryFailed {
                message: "SQL compilation error: syntax error line 1".to_owned(),
                code: Some(1003),
                sql_state: Some("42000".to_owned()),
                ids: QueryIds::default(),
                query_context: None,
                location: loc(),
            }),
        };
        let exc = to_driver_exception(err);
        assert_eq!(exc.message, "SQL compilation error: syntax error line 1");
        assert_eq!(exc.kind, ErrorKind::QueryFailed as i32);
    }

    fn validation_error(issues: Vec<CoreValidationIssue>) -> ApiError {
        ApiError::Configuration {
            location: loc(),
            source: Box::from(ConfigError::Validation {
                issues,
                location: loc(),
            }),
        }
    }

    fn conflicting_parameters_issue(parameter: ParamKey, message: &str) -> CoreValidationIssue {
        CoreValidationIssue {
            severity: CoreValidationSeverity::Error,
            parameter: parameter.into(),
            message: message.to_owned(),
            code: CoreValidationCode::ConflictingParameters,
        }
    }

    fn conflicting_wif_parameters_issue(parameter: ParamKey, message: &str) -> CoreValidationIssue {
        CoreValidationIssue {
            severity: CoreValidationSeverity::Error,
            parameter: parameter.into(),
            message: message.to_owned(),
            code: CoreValidationCode::ConflictingWifParameters,
        }
    }

    #[test]
    fn validation_error_carries_first_issue_validation_code_on_the_wire() {
        // The WIF cross-param guards must surface their dedicated ValidationCode
        // so wrappers can discriminate without substring-matching the message.
        let err = validation_error(vec![conflicting_wif_parameters_issue(
            param_names::WORKLOAD_IDENTITY_PROVIDER,
            "workload_identity_provider was set but authenticator was not set to WORKLOAD_IDENTITY",
        )]);
        let exc = to_driver_exception(err);
        assert_eq!(
            exc.parameter.as_deref(),
            Some(param_names::WORKLOAD_IDENTITY_PROVIDER.as_str())
        );
        assert_eq!(
            exc.validation_code,
            Some(ValidationCode::ConflictingWifParameters as i32)
        );
    }

    #[test]
    fn validation_error_with_multiple_issues_prefers_wif_conflict_issue() {
        // A WIF-conflict issue always wins the `parameter`/`code` slot over any
        // other Error-severity issue in the same batch, regardless of position
        // in `issues` — see `wif_conflict_wins_even_when_pushed_after_an_unrelated_issue`
        // for the ordering-sensitive case this guards against.
        let err = validation_error(vec![
            conflicting_wif_parameters_issue(
                param_names::WORKLOAD_IDENTITY_IMPERSONATION_PATH,
                "unsupported for OIDC",
            ),
            CoreValidationIssue {
                severity: CoreValidationSeverity::Error,
                parameter: param_names::TOKEN.into(),
                message: "Missing required parameter 'token'".to_owned(),
                code: CoreValidationCode::InvalidValue,
            },
        ]);
        let exc = to_driver_exception(err);
        assert_eq!(
            exc.parameter.as_deref(),
            Some(param_names::WORKLOAD_IDENTITY_IMPERSONATION_PATH.as_str())
        );
        assert_eq!(
            exc.validation_code,
            Some(ValidationCode::ConflictingWifParameters as i32)
        );
        assert_eq!(
            exc.message,
            "Configuration error: Configuration validation failed (2 issue(s)): \
             workload_identity_impersonation_path: unsupported for OIDC; \
             token: Missing required parameter 'token'"
        );
    }

    #[test]
    fn wif_conflict_wins_even_when_pushed_after_an_unrelated_issue() {
        // Regression test: before the fix, `first_param`/`first_code` took
        // `issues.first()` unconditionally, so a non-WIF issue pushed before
        // the WIF-conflict issue would shadow it on the wire, silently
        // defeating `_is_wif_conflict` on the Python side.
        let err = validation_error(vec![
            CoreValidationIssue {
                severity: CoreValidationSeverity::Error,
                parameter: "some_unrelated_param".to_owned(),
                message: "unrelated invalid value".to_owned(),
                code: CoreValidationCode::InvalidValue,
            },
            conflicting_wif_parameters_issue(
                param_names::WORKLOAD_IDENTITY_PROVIDER,
                "workload_identity_provider was set but authenticator was not WORKLOAD_IDENTITY",
            ),
        ]);
        let exc = to_driver_exception(err);
        assert_eq!(
            exc.parameter.as_deref(),
            Some(param_names::WORKLOAD_IDENTITY_PROVIDER.as_str())
        );
        assert_eq!(
            exc.validation_code,
            Some(ValidationCode::ConflictingWifParameters as i32)
        );
    }

    #[test]
    fn validation_error_for_private_key_conflict_does_not_get_wif_code() {
        // private_key + private_key_file is a ConflictingParameters issue that
        // shares the abstract bucket with the WIF guards but must NOT be
        // remapped to the WIF-specific code (no false positive).
        let err = validation_error(vec![conflicting_parameters_issue(
            param_names::PRIVATE_KEY,
            "Both 'private_key' and 'private_key_file' are set. Please provide only one.",
        )]);
        let exc = to_driver_exception(err);
        assert_eq!(
            exc.parameter.as_deref(),
            Some(param_names::PRIVATE_KEY.as_str())
        );
        assert_eq!(
            exc.validation_code,
            Some(ValidationCode::ConflictingParameters as i32)
        );
    }

    #[test]
    fn validation_error_missing_required_takes_priority_over_code_field() {
        // Existing behavior: any MissingRequired issue routes to MissingParameter
        // instead of InvalidParameterValue, regardless of ValidationCode on other
        // issues. MissingParameter carries no validation_code.
        let err = validation_error(vec![
            conflicting_parameters_issue(param_names::WORKLOAD_IDENTITY_PROVIDER, "conflict"),
            CoreValidationIssue {
                severity: CoreValidationSeverity::Error,
                parameter: param_names::ACCOUNT.into(),
                message: "Missing required parameter 'account'".to_owned(),
                code: CoreValidationCode::MissingRequired,
            },
        ]);
        let exc = to_driver_exception(err);
        assert_eq!(exc.kind, ErrorKind::MissingParameter as i32);
        assert_eq!(
            exc.parameter.as_deref(),
            Some(param_names::ACCOUNT.as_str())
        );
        assert_eq!(exc.validation_code, None);
    }

    #[test]
    fn master_token_terminal_constructs_auth_error_with_reauth_required() {
        let err = master_token_terminal(Some(390113));
        let exc = to_driver_exception(err);
        assert_eq!(exc.kind, ErrorKind::AuthenticationError as i32);
        assert!(exc.reauthentication_required);
        assert_eq!(exc.vendor_code, Some(390113));
    }

    #[test]
    fn master_token_terminal_with_no_server_code_still_sets_reauth_required() {
        // Client-side-predicted expiry: no server round-trip, so no GS code
        // exists anywhere for this error — but the discriminant is still
        // `true`, since the session genuinely can't be renewed either way.
        // The real code (when there is one) travels via vendor_code, not
        // through this field, so its absence here doesn't affect the flag.
        let err = master_token_terminal(None);
        let exc = to_driver_exception(err);
        assert_eq!(exc.kind, ErrorKind::AuthenticationError as i32);
        assert!(exc.reauthentication_required);
        assert_eq!(exc.vendor_code, None);
    }

    #[test]
    fn login_reauth_flag_constructs_auth_error_not_login_error() {
        let err = login_error(390195, true);
        let exc = to_driver_exception(err);
        assert_eq!(exc.kind, ErrorKind::AuthenticationError as i32);
        assert!(exc.reauthentication_required);
        assert_eq!(exc.vendor_code, Some(390195));
    }

    #[test]
    fn login_error_with_flag_false_stays_a_plain_login_error() {
        // 390100 is not reauth-shaped either way — a weaker guard than 390195
        // below, which IS reauth-shaped, so this also pins that conversion
        // trusts the flag rather than re-deriving reauth-ness from the code.
        for code in [390100, 390195] {
            let err = login_error(code, false);
            let exc = to_driver_exception(err);
            assert_eq!(
                exc.kind,
                ErrorKind::LoginError as i32,
                "expected LoginError for code={code}"
            );
            assert!(!exc.reauthentication_required);
            assert_eq!(exc.vendor_code, Some(code));
        }
    }

    #[test]
    fn direct_invalid_parameter_value_error_has_no_validation_code() {
        // ConfigError::InvalidParameterValue does not originate from
        // validate_settings, so it carries no ValidationCode.
        let err = ApiError::Configuration {
            location: loc(),
            source: Box::from(ConfigError::InvalidParameterValue {
                parameter: param_names::AUTHENTICATOR.into(),
                value: "BAD".to_owned(),
                explanation: "not supported".to_owned(),
                location: loc(),
            }),
        };
        let exc = to_driver_exception(err);
        assert_eq!(
            exc.parameter.as_deref(),
            Some(param_names::AUTHENTICATOR.as_str())
        );
        assert_eq!(exc.parameter_value.as_deref(), Some("BAD"));
        assert_eq!(exc.validation_code, None);
    }

    #[test]
    fn conflicting_parameters_copies_fields_from_the_error() {
        let err = ApiError::Configuration {
            location: loc(),
            source: Box::from(ConfigError::ConflictingParameters {
                parameter: param_names::PRIVATE_KEY.into(),
                value: "private_key_file".to_owned(),
                explanation:
                    "Both 'private_key' and 'private_key_file' are set. Please provide only one."
                        .to_owned(),
                location: loc(),
            }),
        };
        let exc = to_driver_exception(err);
        assert_eq!(exc.kind, ErrorKind::InvalidParameterValue as i32);
        assert_eq!(
            exc.parameter.as_deref(),
            Some(param_names::PRIVATE_KEY.as_str())
        );
        assert_eq!(exc.parameter_value.as_deref(), Some("private_key_file"));
        assert_eq!(exc.validation_code, None);
    }

    #[test]
    fn invalid_wif_provider_message_lists_allowed_values() {
        let exc = to_driver_exception(ApiError::InvalidWifProvider {
            provider: "invalid".to_owned(),
            location: loc(),
        });

        assert_eq!(
            exc.message,
            format!(
                "Invalid workload_identity_provider: 'invalid'. Allowed values: {}",
                crate::config::rest_parameters::WifProvider::allowed_values()
            )
        );
    }

    #[test]
    fn query_failed_populates_query_id_and_request_id() {
        // A synchronous query failure carries both the server-assigned query_id
        // and the client-generated request_id all the way to DriverException.
        let request_id = uuid::Uuid::new_v4();
        let err = ApiError::Query {
            location: loc(),
            source: Box::new(RestError::QueryFailed {
                message: "SQL compilation error".to_owned(),
                code: Some(1003),
                sql_state: Some("42000".to_owned()),
                ids: QueryIds {
                    request_id: Some(request_id),
                    query_id: Some("01abc-def-12345".to_owned()),
                },
                query_context: None,
                location: loc(),
            }),
        };
        assert_eq!(
            err.diagnostics().query_id,
            Some("01abc-def-12345".to_owned())
        );
        assert_eq!(err.diagnostics().request_id, Some(request_id.to_string()));

        let exc = to_driver_exception(err);
        assert_eq!(exc.query_id, Some("01abc-def-12345".to_owned()));
        assert_eq!(exc.request_id, Some(request_id.to_string()));
    }

    #[test]
    fn query_failed_without_ids_leaves_fields_unset() {
        // When the server omits the query_id and no request_id was recorded,
        // both fields stay None on DriverException.
        let err = query_failed(Some(1003), Some("42000"));
        assert_eq!(err.diagnostics().query_id, None);
        assert_eq!(err.diagnostics().request_id, None);

        let exc = to_driver_exception(err);
        assert_eq!(exc.query_id, None);
        assert_eq!(exc.request_id, None);
    }

    #[test]
    fn query_timeout_carries_request_id_and_hyt00() {
        let err = crate::apis::database_driver_v1::error::QueryTimeoutSnafu {
            budget: std::time::Duration::from_secs(1),
            statement_timeout: None,
            request_id: "req-123".to_owned(),
            abort: CancellationAbortResult::Aborted,
        }
        .build();
        let exc = to_driver_exception(err);
        assert_eq!(exc.request_id.as_deref(), Some("req-123"));
        assert_eq!(exc.sql_state.as_deref(), Some("HYT00"));
        assert_eq!(exc.query_id, None);
        assert_eq!(exc.kind, ErrorKind::Timeout as i32);
        assert_eq!(exc.vendor_code, None);
    }

    #[test_case::test_case(
        CancellationAbortResult::Aborted, CancellationAbortOutcome::Aborted; "aborted"
    )]
    #[test_case::test_case(
        CancellationAbortResult::NotRunning, CancellationAbortOutcome::NotRunning; "not_running"
    )]
    #[test_case::test_case(
        CancellationAbortResult::NotConfirmed, CancellationAbortOutcome::NotConfirmed;
        "not_confirmed"
    )]
    fn query_timeout_carries_its_abort_outcome(
        abort: CancellationAbortResult,
        expected: CancellationAbortOutcome,
    ) {
        let err = crate::apis::database_driver_v1::error::QueryTimeoutSnafu {
            budget: std::time::Duration::from_secs(8),
            statement_timeout: None,
            request_id: "req-timeout".to_owned(),
            abort,
        }
        .build();
        let exc = to_driver_exception(err);
        assert_eq!(exc.kind, ErrorKind::Timeout as i32);
        assert_eq!(exc.message, "Query timed out after 8s");
        assert_eq!(exc.cancellation_abort_outcome, Some(expected as i32));
    }

    #[test]
    fn cancel_timeout_carries_no_abort_outcome() {
        let err = crate::apis::database_driver_v1::error::CancelTimeoutSnafu {
            timeout: std::time::Duration::from_secs(30),
            request_id: "req-cancel".to_owned(),
        }
        .build();
        assert_eq!(to_driver_exception(err).cancellation_abort_outcome, None);
    }

    #[test]
    fn cancel_timeout_maps_to_timeout_kind_and_hyt00() {
        let err = crate::apis::database_driver_v1::error::CancelTimeoutSnafu {
            timeout: std::time::Duration::from_secs(30),
            request_id: "req-cancel".to_owned(),
        }
        .build();
        let exc = to_driver_exception(err);
        assert_eq!(exc.kind, ErrorKind::Timeout as i32);
        assert_eq!(exc.sql_state.as_deref(), Some("HYT00"));
        assert_eq!(exc.request_id.as_deref(), Some("req-cancel"));
        assert_eq!(exc.vendor_code, None);
    }

    #[test]
    fn stage_binding_maps_to_stage_binding_kind() {
        let err = ApiError::StageBinding {
            location: loc(),
            source: Box::new(crate::stage_binding::StageBindingError::Disabled { location: loc() }),
        };
        let exc = to_driver_exception(err);
        assert_eq!(exc.kind, ErrorKind::StageBinding as i32);
        assert_eq!(exc.sql_state, None);
        assert_eq!(exc.vendor_code, None);
    }

    #[test]
    fn ambiguous_remote_file_maps_to_ambiguous_remote_file_kind() {
        let err = ApiError::QueryResponseProcess {
            location: loc(),
            source: Box::new(
                crate::apis::database_driver_v1::error::QueryResponseProcessingError::AmbiguousRemoteFile {
                    file_name: "data.csv".into(),
                    matches: vec!["a/data.csv".into(), "b/data.csv".into()],
                    location: loc(),
                },
            ),
        };
        let exc = to_driver_exception(err);
        assert_eq!(exc.kind, ErrorKind::AmbiguousRemoteFile as i32);
        assert_eq!(exc.vendor_code, None);
    }

    #[test]
    fn login_operation_timeout_maps_to_timeout_kind_and_hyt00() {
        let err = ApiError::Login {
            location: loc(),
            source: Box::new(RestError::OperationTimeout {
                operation: "login".to_owned(),
                budget: std::time::Duration::from_secs(1),
                ids: QueryIds::default(),
                location: loc(),
            }),
        };
        let exc = to_driver_exception(err);
        assert_eq!(exc.kind, ErrorKind::Timeout as i32);
        assert_eq!(exc.sql_state.as_deref(), Some("HYT00"));
        assert_eq!(exc.request_id, None);
        assert_eq!(exc.query_id, None);
        assert_eq!(exc.vendor_code, None);
    }

    #[test]
    fn query_failed_maps_to_query_failed_kind() {
        let exc = to_driver_exception(query_failed(Some(1003), None));
        assert_eq!(exc.kind, ErrorKind::QueryFailed as i32);
    }

    #[test]
    fn query_operation_timeout_maps_to_timeout_kind() {
        let err = ApiError::Query {
            location: loc(),
            source: Box::new(RestError::OperationTimeout {
                operation: "query".to_owned(),
                budget: std::time::Duration::from_secs(1),
                ids: QueryIds::default(),
                location: loc(),
            }),
        };
        let exc = to_driver_exception(err);
        assert_eq!(exc.kind, ErrorKind::Timeout as i32);
        assert_eq!(exc.sql_state.as_deref(), Some("HYT00"));
    }

    #[test]
    fn query_http_retry_maps_to_io_kind() {
        let err = ApiError::Query {
            location: loc(),
            source: Box::new(RestError::HttpRetry {
                context: "query",
                ids: QueryIds::default(),
                source: crate::http::retry::HttpError::MaxAttempts {
                    attempts: 3,
                    last_status: reqwest::StatusCode::SERVICE_UNAVAILABLE,
                    location: loc(),
                },
                location: loc(),
            }),
        };
        let exc = to_driver_exception(err);
        assert_eq!(exc.kind, ErrorKind::Io as i32);
        assert_eq!(exc.io_class, Some(IoClass::Network as i32));
    }

    #[test]
    fn session_expired_response_maps_to_authentication_kind_with_390112() {
        let err = ApiError::Query {
            location: loc(),
            source: Box::new(RestError::SessionExpired { location: loc() }),
        };
        let exc = to_driver_exception(err);
        assert_eq!(exc.kind, ErrorKind::AuthenticationError as i32);
        assert_eq!(exc.vendor_code, Some(SESSION_TOKEN_EXPIRED));
        assert_eq!(
            exc.sql_state.as_deref(),
            Some(SQLSTATE_CONNECTION_WAS_NOT_ESTABLISHED)
        );
    }

    #[test]
    fn master_token_terminal_response_maps_to_authentication_kind() {
        let err = ApiError::Query {
            location: loc(),
            source: Box::new(RestError::MasterTokenTerminal {
                code: 390114,
                location: loc(),
            }),
        };
        let exc = to_driver_exception(err);
        assert_eq!(exc.kind, ErrorKind::AuthenticationError as i32);
        assert_eq!(exc.vendor_code, Some(390114));
        assert_eq!(exc.sql_state.as_deref(), Some("08001"));
    }

    #[test]
    fn session_refresh_failed_passes_vendor_code_through_session_refresh() {
        let err = ApiError::SessionRefresh {
            location: loc(),
            source: Box::new(RestError::SessionRefreshFailed {
                message: "expired".to_owned(),
                code: 390111,
                location: loc(),
            }),
        };
        let exc = to_driver_exception(err);
        assert_eq!(exc.kind, ErrorKind::AuthenticationError as i32);
        assert_eq!(exc.vendor_code, Some(390111));
        assert_eq!(
            exc.sql_state.as_deref(),
            Some(SQLSTATE_CONNECTION_WAS_NOT_ESTABLISHED)
        );
    }

    #[test]
    fn token_request_failed_passes_vendor_code_through_token_request() {
        let err = ApiError::TokenRequest {
            location: loc(),
            source: Box::new(RestError::TokenRequestFailed {
                operation: "RENEW".to_owned(),
                message: "expired".to_owned(),
                code: 390111,
                location: loc(),
            }),
        };
        let exc = to_driver_exception(err);
        assert_eq!(exc.kind, ErrorKind::AuthenticationError as i32);
        assert_eq!(exc.vendor_code, Some(390111));
        assert_eq!(
            exc.sql_state.as_deref(),
            Some(SQLSTATE_CONNECTION_WAS_NOT_ESTABLISHED)
        );
    }

    #[test]
    fn session_refresh_master_token_terminal_keeps_code() {
        let err = ApiError::SessionRefresh {
            location: loc(),
            source: Box::new(RestError::MasterTokenTerminal {
                code: MASTER_TOKEN_EXPIRED,
                location: loc(),
            }),
        };
        let exc = to_driver_exception(err);
        assert_eq!(exc.kind, ErrorKind::AuthenticationError as i32);
        assert_eq!(exc.vendor_code, Some(MASTER_TOKEN_EXPIRED));
        assert_eq!(
            exc.sql_state.as_deref(),
            Some(SQLSTATE_CONNECTION_WAS_NOT_ESTABLISHED)
        );
    }

    #[test]
    fn query_poll_deadline_maps_to_timeout_kind_and_keeps_ids() {
        let request_id = uuid::Uuid::new_v4();
        let err = ApiError::Query {
            location: loc(),
            source: Box::new(RestError::OperationTimeout {
                operation: "statement poll".to_owned(),
                budget: std::time::Duration::from_secs(1),
                ids: QueryIds {
                    request_id: Some(request_id),
                    query_id: Some("01abc-def-12345".to_owned()),
                },
                location: loc(),
            }),
        };
        let exc = to_driver_exception(err);
        assert_eq!(exc.kind, ErrorKind::Timeout as i32);
        assert_eq!(exc.sql_state.as_deref(), Some("HYT00"));
        assert_eq!(exc.request_id, Some(request_id.to_string()));
        assert_eq!(exc.query_id.as_deref(), Some("01abc-def-12345"));
    }

    #[test]
    fn non_query_error_leaves_ids_unset() {
        // Non-query errors (e.g. invalid argument) never carry query ids.
        let err = crate::apis::database_driver_v1::error::InvalidArgumentSnafu {
            argument: "bad".to_owned(),
        }
        .build();
        assert_eq!(err.diagnostics().query_id, None);
        assert_eq!(err.diagnostics().request_id, None);

        let exc = to_driver_exception(err);
        assert_eq!(exc.query_id, None);
        assert_eq!(exc.request_id, None);
    }

    #[test]
    fn file_transfer_io_error_maps_to_io_kind_not_internal_error() {
        // A local file-transfer I/O failure (e.g. permission denied reading
        // the source file) is an environmental/transfer fault, not an
        // internal driver bug — it must map to `ErrorKind::Io`
        // (-> `OperationalError` in Python), matching the reference
        // connector's own classification for the same class of failure.
        use crate::apis::database_driver_v1::error::QueryResponseProcessingError;
        use crate::file_manager::FileManagerError;

        let upload_err = ApiError::QueryResponseProcess {
            location: loc(),
            source: Box::new(QueryResponseProcessingError::FileUpload {
                source: FileManagerError::Io {
                    source: std::io::Error::new(std::io::ErrorKind::PermissionDenied, "denied"),
                    location: loc(),
                },
                location: loc(),
            }),
        };
        let upload = to_driver_exception(upload_err);
        assert_eq!(upload.kind, ErrorKind::Io as i32);
        assert_eq!(upload.io_class, Some(IoClass::FileUpload as i32));

        let download_err = ApiError::QueryResponseProcess {
            location: loc(),
            source: Box::new(QueryResponseProcessingError::FileDownload {
                source: FileManagerError::Io {
                    source: std::io::Error::new(std::io::ErrorKind::PermissionDenied, "denied"),
                    location: loc(),
                },
                location: loc(),
            }),
        };
        let download = to_driver_exception(download_err);
        assert_eq!(download.kind, ErrorKind::Io as i32);
        assert_eq!(download.io_class, Some(IoClass::FileDownload as i32));
    }

    #[test]
    fn file_transfer_storage_full_maps_to_no_space_left_class() {
        use crate::apis::database_driver_v1::error::QueryResponseProcessingError;
        use crate::file_manager::FileManagerError;

        let storage_full = || FileManagerError::Io {
            source: std::io::Error::new(std::io::ErrorKind::StorageFull, "no space"),
            location: loc(),
        };

        let upload = to_driver_exception(ApiError::QueryResponseProcess {
            location: loc(),
            source: Box::new(QueryResponseProcessingError::FileUpload {
                source: storage_full(),
                location: loc(),
            }),
        });
        assert_eq!(upload.kind, ErrorKind::Io as i32);
        assert_eq!(upload.io_class, Some(IoClass::NoSpaceLeft as i32));

        let download = to_driver_exception(ApiError::QueryResponseProcess {
            location: loc(),
            source: Box::new(QueryResponseProcessingError::FileDownload {
                source: storage_full(),
                location: loc(),
            }),
        });
        assert_eq!(download.kind, ErrorKind::Io as i32);
        assert_eq!(download.io_class, Some(IoClass::NoSpaceLeft as i32));
    }

    #[test]
    fn connection_lock_maps_to_internal_error() {
        let err = ApiError::ConnectionLock { location: loc() };
        let exc = to_driver_exception(err);
        assert_eq!(exc.kind, ErrorKind::InternalError as i32);
        assert_eq!(exc.io_class, None);
    }

    #[test]
    fn disabled_file_transfer_stays_io_without_a_class() {
        let err = ApiError::FileTransfersDisabled { location: loc() };
        let exc = to_driver_exception(err);
        assert_eq!(exc.kind, ErrorKind::Io as i32);
        assert_eq!(exc.io_class, None);
    }

    #[tokio::test]
    async fn workload_identity_attestation_kind_is_invalid_parameter_value() {
        use crate::config::rest_parameters::{WifProvider, WorkloadIdentityConfig};
        use crate::rest::snowflake::workload_identity;

        let config = WorkloadIdentityConfig {
            provider: WifProvider::Oidc,
            entra_resource: None,
            azure_client_id: None,
            impersonation_path: Vec::new(),
            aws_use_outbound_token: false,
            wif_host: None,
            oidc_token: None,
        };
        let client = reqwest::Client::new();
        let source = workload_identity::create_attestation(&client, None, &config, None)
            .await
            .expect_err("OIDC provider with no token must fail");

        let err = ApiError::WorkloadIdentityAttestation {
            location: loc(),
            source: Box::new(source),
        };
        assert_eq!(
            to_driver_exception(err).kind,
            ErrorKind::InvalidParameterValue as i32
        );
    }

    fn connection_info_with_credentials() -> ConnectionInfo {
        ConnectionInfo {
            host: Some("host".into()),
            port: Some(443),
            server_url: Some("https://host".into()),
            session_token: Some("session-token".into()),
            session_id: Some(42),
            account: Some("account".into()),
            user: Some("user".into()),
            role: Some("ROLE".into()),
            database: Some("DB".into()),
            schema: Some("PUBLIC".into()),
            warehouse: Some("WH".into()),
            master_token: Some("master-token".into()),
            user_agent: Some("agent".into()),
            proxy_host: Some("proxy".into()),
            proxy_port: Some(8080),
            proxy_user: Some("proxy-user".into()),
            proxy_password: Some("proxy-password".into()),
            no_proxy: Some("localhost".into()),
            session_token_expires_at_ms: Some(1),
            master_token_expires_at_ms: Some(2),
            server_schema: Some("PUBLIC".into()),
        }
    }

    #[test]
    fn connection_get_info_response_returns_credentials_by_default() {
        let response =
            ConnectionGetInfoResponse::from_info(connection_info_with_credentials(), false, false);

        assert_eq!(response.session_token.as_deref(), Some("session-token"));
        assert_eq!(response.proxy_password.as_deref(), Some("proxy-password"));
        assert_eq!(response.master_token, None);
    }

    #[test]
    fn connection_get_info_response_returns_master_token_only_when_asked() {
        let response =
            ConnectionGetInfoResponse::from_info(connection_info_with_credentials(), true, false);

        assert_eq!(response.master_token.as_deref(), Some("master-token"));
        assert_eq!(response.session_token.as_deref(), Some("session-token"));
    }

    #[test]
    fn connection_get_info_response_omits_credentials_when_asked() {
        let response =
            ConnectionGetInfoResponse::from_info(connection_info_with_credentials(), true, true);

        assert_eq!(response.session_token, None);
        assert_eq!(response.proxy_password, None);
        assert_eq!(response.master_token, None);
        assert_eq!(response.database.as_deref(), Some("DB"));
        assert_eq!(response.session_id, Some(42));
        assert_eq!(response.proxy_user.as_deref(), Some("proxy-user"));
    }

    #[test]
    fn config_setting_roundtrips_string_list() {
        let non_empty = Setting::StringList(vec!["Number".to_owned(), "Date".to_owned()]);
        let proto: ConfigSetting = non_empty.clone().into();
        assert_eq!(config_setting_to_setting(proto), Some(non_empty));

        let empty = Setting::StringList(vec![]);
        let proto: ConfigSetting = empty.clone().into();
        assert_eq!(config_setting_to_setting(proto), Some(empty));
    }
}
