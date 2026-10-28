use snafu::{OptionExt, ResultExt, Snafu};
use tokio::sync::Mutex;
use tracing::Instrument;

use super::connection::Connection;
use super::error::*;
use super::global_state::DatabaseDriverV1;
use super::multistatement;
use super::query::{StageInfoRefreshContext, perform_put_get_transfer};
use super::query_submit::{
    AbortReport, QueryTransport, RequestAbort, SubmitDeadline, abort_query_by_request_id,
    query_context, run_reporting_abort, submit_query, update_caches,
};
use super::result_set::{
    ColumnMetadata, ExecuteQueryResult, fetch_query_response_data, resolve_reader_ctx,
    response_to_descriptor,
};
use super::session_refresh::{RefreshContext, with_session_refresh, with_valid_session};
use super::validation::{
    ValidationIssue, ValidationSeverity, canonicalize_setting_key, is_unregistered_param,
    normalize_prefetch_option_write, resolve_options, validate_statement_option_write,
};
use crate::apis::operation_ctx::{OperationCtx, run_opt, with_cleanup_opt};
use crate::chunks::PrefetchConfig;
use crate::config::ParamStore;
use crate::config::param_registry::{self, param_names};
use crate::config::settings::Setting;
use crate::handle_manager::Handle;
use crate::rest::snowflake::{
    AbortOutcome, MissingQueryIdSnafu, QueryExecutionMode, QueryIds, QueryInput, query_response,
    snowflake_abort_query,
};

use crate::config::rest_parameters::QueryParameters;
use crate::config::retry::RetryPolicy;
use crate::rest::snowflake::async_exec::submit_statement_async;
use arrow::array::RecordBatchReader;
use serde_json::value::RawValue;
use std::{collections::HashMap, sync::Arc, time::Duration};

/// Pointer to raw bytes in memory - used by query bindings
#[derive(Debug)]
pub struct DataPtr<'a> {
    /// Pointer to the data
    value: *const u8,
    /// Length of data in bytes
    length: i64,
    /// Phantom data to enforce lifetime
    _phantom: std::marker::PhantomData<&'a [u8]>,
}

// Safety: DataPtr semantically represents a &[u8] (immutable borrowed slice),
// which is Send. The raw pointer is only used for FFI interop and is always
// accessed immutably within the lifetime 'a.
//
// Callers must ensure the backing memory is not freed or mutated while
// any DataPtr (or Future holding one) is alive — including across .await
// points. All current production paths run the entire async execution
// synchronously via block_on, keeping the source data on the stack for
// the full duration, which satisfies this requirement.
unsafe impl Send for DataPtr<'_> {}

impl<'a> DataPtr<'a> {
    /// Create a new DataPtr from a raw pointer and length
    pub fn new(value: *const u8, length: i64) -> Self {
        Self {
            value,
            length,
            _phantom: std::marker::PhantomData,
        }
    }

    /// Get a slice view of the data
    pub fn slice(&self) -> &'a [u8] {
        // Safety: The caller must ensure the pointer is valid for the lifetime 'a
        unsafe { std::slice::from_raw_parts(self.value, self.length as usize) }
    }
}

#[derive(Debug)]
pub enum BindingType<'a> {
    /// JSON bindings - pointer to UTF-8 encoded JSON bytes.
    /// The bytes must represent valid UTF-8 JSON.
    Json(DataPtr<'a>),
    /// CSV bindings - pointer to raw CSV data bytes for bulk upload.
    Csv(DataPtr<'a>),
}

/// Result returned from async query submission (non-blocking).
pub struct AsyncExecuteResult {
    pub query_id: String,
    /// Client-generated UUID v4 sent as `?requestId=` on the submission request.
    pub request_id: uuid::Uuid,
}

impl DatabaseDriverV1 {
    pub fn statement_new(&self, conn_handle: Handle) -> Result<Handle, ApiError> {
        match self.connections.get_obj(conn_handle) {
            Some(conn_ptr) => {
                let stmt = Mutex::new(Statement::new(conn_ptr));
                let handle = self.statements.add_handle(stmt);
                Ok(handle)
            }
            None => InvalidArgumentSnafu {
                argument: "Connection handle not found".to_string(),
            }
            .fail(),
        }
    }

    pub fn statement_release(&self, stmt_handle: Handle) -> Result<(), ApiError> {
        match self.statements.delete_handle(stmt_handle) {
            true => Ok(()),
            false => InvalidArgumentSnafu {
                argument: "Failed to release statement handle".to_string(),
            }
            .fail(),
        }
    }

    pub async fn statement_set_option(
        &self,
        handle: Handle,
        key: String,
        value: Setting,
    ) -> Result<(), ApiError> {
        match self.statements.get_obj(handle) {
            Some(stmt_ptr) => {
                let mut stmt = stmt_ptr.lock().await;
                let (canonical, def) =
                    canonicalize_setting_key(self.wrapper_presets.configuration_flavor, &key);
                validate_statement_option_write(def)?;
                let value = normalize_prefetch_option_write(def, value)?;
                stmt.settings.insert(canonical, value);
                Ok(())
            }
            None => InvalidArgumentSnafu {
                argument: "Statement handle not found".to_string(),
            }
            .fail(),
        }
    }

    pub async fn statement_set_options(
        &self,
        handle: Handle,
        options: HashMap<String, Setting>,
    ) -> Result<Vec<ValidationIssue>, ApiError> {
        match self.statements.get_obj(handle) {
            Some(stmt_ptr) => {
                let mut stmt = stmt_ptr.lock().await;
                let (resolved, issues) =
                    resolve_options(self.wrapper_presets.configuration_flavor, options);
                let error_messages: Vec<String> = issues
                    .iter()
                    .filter(|i| i.severity == ValidationSeverity::Error)
                    .map(|i| i.to_string())
                    .collect();
                if !error_messages.is_empty() {
                    return InvalidArgumentSnafu {
                        argument: error_messages.join("; "),
                    }
                    .fail();
                }
                for key in resolved.keys() {
                    let def = crate::config::param_registry::registry().resolve(key.as_str());
                    validate_statement_option_write(def)?;
                }
                for (key, value) in resolved {
                    stmt.settings.insert(key, value);
                }
                Ok(issues
                    .into_iter()
                    .filter(|i| i.severity == ValidationSeverity::Warning)
                    .collect())
            }
            None => InvalidArgumentSnafu {
                argument: "Statement handle not found".to_string(),
            }
            .fail(),
        }
    }

    pub async fn statement_set_sql_query(
        &self,
        stmt_handle: Handle,
        query: String,
    ) -> Result<(), ApiError> {
        match self.statements.get_obj(stmt_handle) {
            Some(stmt_ptr) => {
                let mut stmt = stmt_ptr.lock().await;
                stmt.query = Some(query);
                Ok(())
            }
            None => InvalidArgumentSnafu {
                argument: "Statement handle not found".to_string(),
            }
            .fail(),
        }
    }
}

pub struct PrepareResult {
    pub stream: Box<dyn RecordBatchReader + Send>,
    pub query_id: String,
    pub columns: Vec<ColumnMetadata>,
    pub number_of_binds: i32,
    pub query: String,
    pub sql_state: Option<String>,
    pub array_bind_supported: bool,
    pub binds: Vec<ColumnMetadata>,
    pub request_id: uuid::Uuid,
}

impl DatabaseDriverV1 {
    /// Describe a statement without producing rows (`describe_only`), returning
    /// the column and bind metadata.
    pub async fn statement_prepare<'a>(
        &self,
        operation_ctx: Option<&OperationCtx>,
        stmt_handle: Handle,
        bindings: Option<BindingType<'a>>,
    ) -> Result<PrepareResult, ApiError> {
        let stmt_ptr =
            self.statements
                .get_obj(stmt_handle)
                .with_context(|| InvalidArgumentSnafu {
                    argument: "Statement handle not found".to_string(),
                })?;
        // keep the lock for the whole execution
        let mut stmt = stmt_ptr.lock().await;

        let telemetry_id = stmt.conn.lock().await.telemetry_id;
        let report = AbortReport::default();
        let prepare = Box::pin(async {
            let query = stmt.query.clone().unwrap_or_default();

            // PUT/GET are client-side file transfers GS cannot describe, so
            // skipping the describe saves a round trip that would fail with
            // `GS_CODE_STATEMENT_NOT_PREPARABLE` and land in the arm below.
            // That arm covers every other statement GS refuses, so this check
            // stays at the two verbs that are always file transfers rather than
            // growing into a list of the statements GS declines to describe.
            if is_file_transfer(&query) {
                return Ok(describe_skipped_prepare_result(query));
            }

            let executed = self
                .execute_query_internal(
                    operation_ctx,
                    &report,
                    &mut stmt,
                    bindings,
                    Some(true),
                    None,
                    None,
                )
                .await;

            let executed = match executed {
                Ok(value) => value,
                Err(e) => return prepare_result_for_describe_error(e, query),
            };

            // Multi-statement query prepare is not supported. `request_id` is
            // always `Some` here — `execute_query_internal` mints one on every
            // path — so binding `Some` keeps `PrepareResult.request_id`
            // non-optional without inventing a fallback value.
            let ExecuteQueryResult::Single {
                info: rs_info,
                request_id: Some(request_id),
            } = executed
            else {
                return InvalidArgumentSnafu {
                    argument: "Multi-statement queries cannot be prepared".to_string(),
                }
                .fail();
            };
            let stream = self.result_set_take_stream(rs_info.handle).await?;

            Ok(PrepareResult {
                stream,
                query_id: rs_info.descriptor.query_id,
                columns: rs_info.descriptor.columns,
                number_of_binds: rs_info.descriptor.number_of_binds,
                query,
                sql_state: rs_info.descriptor.sql_state,
                array_bind_supported: rs_info.descriptor.array_bind_supported,
                binds: rs_info.descriptor.binds,
                request_id,
            })
        });
        run_reporting_abort(operation_ctx, "statement_prepare", &report, prepare)
            .instrument(crate::snowflake_op_span!("statement_prepare", telemetry_id))
            .await
    }

    pub async fn statement_execute_query<'a>(
        &self,
        operation_ctx: Option<&OperationCtx>,
        stmt_handle: Handle,
        bindings: Option<BindingType<'a>>,
        timeout_seconds: Option<u32>,
        request_id: Option<uuid::Uuid>,
        describe_only: Option<bool>,
    ) -> Result<ExecuteQueryResult, ApiError> {
        let stmt_ptr =
            self.statements
                .get_obj(stmt_handle)
                .with_context(|| InvalidArgumentSnafu {
                    argument: "Statement handle not found".to_string(),
                })?;
        // keep the lock for the whole execution
        let mut stmt = stmt_ptr.lock().await;

        let telemetry_id = stmt.conn.lock().await.telemetry_id;
        let report = AbortReport::default();
        run_reporting_abort(
            operation_ctx,
            "statement_execute_query",
            &report,
            Box::pin(self.execute_query_internal(
                operation_ctx,
                &report,
                &mut stmt,
                bindings,
                describe_only,
                timeout_seconds,
                request_id,
            )),
        )
        .instrument(crate::snowflake_op_span!(
            "statement_execute_query",
            telemetry_id
        ))
        .await
    }

    /// Uploads a large-bind CSV payload to the bind stage, returning its stage
    /// path. `operation_ctx` matters only for a payload large enough to take the multipart
    /// path, which has an abort to register.
    async fn upload_csv_bindings_to_stage(
        &self,
        operation_ctx: Option<&OperationCtx>,
        conn_arc: &Arc<Mutex<super::connection::Connection>>,
        http_client: &reqwest::Client,
        query_parameters: &QueryParameters,
        retry_policy: &RetryPolicy,
        csv_bytes: &[u8],
    ) -> Result<String, ApiError> {
        let (
            use_s3_regional_url_session_param,
            session_parameters,
            flags,
            put_get_policy,
            xp_backend,
            connection_crl,
            cleanup_wait,
        ) = {
            let conn = conn_arc.lock().await;
            let connection_crl = conn.connection_crl_or(&self.crl_manager);
            let regional = conn.use_s3_regional_url_session_param().await;
            let flags = crate::stage_binding::StageBindingFlags {
                stage_state: conn.stage_state.clone(),
            };
            let settings = conn.effective_settings();
            (
                regional,
                conn.session_parameters.clone(),
                flags,
                RetryPolicy::put_get(&settings),
                conn.xp_backend_arc().context(QuerySnafu)?,
                connection_crl,
                conn.timeout_config.cleanup_wait,
            )
        };

        let mut upload_refresh = RefreshContext::from_arc(conn_arc).await?;
        let session_token = upload_refresh.refresh_token(None).await?;

        let stage_ctx = crate::stage_binding::StageBindingContext::new(
            http_client,
            query_parameters,
            &session_token,
            retry_policy,
            &put_get_policy,
            use_s3_regional_url_session_param,
            &session_parameters,
            &self.wrapper_presets,
            connection_crl,
            self.root_store_provider.clone(),
            operation_ctx.map(|operation_ctx| operation_ctx.bind_cleanup_scope(cleanup_wait)),
            xp_backend,
            self.governor.clone(),
        )
        .await;
        let request_id = uuid::Uuid::new_v4();
        crate::stage_binding::upload_csv_bindings(&stage_ctx, &flags, request_id, csv_bytes)
            .await
            .context(StageBindingSnafu)
    }

    /// PUT/GET disable gate (legacy `enablePutGet` + `JDBC_ENABLE_PUT_GET`
    /// parity): reject file transfers before any server dispatch when the client
    /// property or the server session parameter has disabled them. Both flags are
    /// JDBC-specific, so only wrappers that opt in via `honor_put_get_disable`
    /// (JDBC) consult them.
    async fn ensure_file_transfer_allowed(
        &self,
        query: &str,
        conn: &Arc<Mutex<Connection>>,
    ) -> Result<(), ApiError> {
        if self.wrapper_presets.honor_put_get_disable && is_file_transfer(query) {
            let conn = conn.lock().await;
            if !conn.enable_put_get().await {
                return FileTransfersDisabledSnafu.fail();
            }
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    async fn execute_query_internal<'a>(
        &self,
        operation_ctx: Option<&OperationCtx>,
        report: &AbortReport,
        stmt: &mut Statement,
        bindings: Option<BindingType<'a>>,
        describe_only: Option<bool>,
        timeout_seconds: Option<u32>,
        request_id: Option<uuid::Uuid>,
    ) -> Result<ExecuteQueryResult, ApiError> {
        let query = extract_query(stmt)?;
        let _session_guard = self.lock_session_if_needed(&stmt.conn).await;

        self.ensure_file_transfer_allowed(&query, &stmt.conn)
            .await?;

        if describe_only != Some(true)
            && is_file_transfer(&query)
            && let Some(info) = self
                .try_xp_sql_stage_transfer(operation_ctx, &stmt.conn, &query)
                .await?
        {
            stmt.state = StatementState::Executed;
            return Ok(ExecuteQueryResult::Single {
                info,
                request_id: Some(request_id.unwrap_or_else(uuid::Uuid::new_v4)),
            });
        }

        let transport = query_context(&stmt.conn).await?;

        let execution_mode = stmt.execution_mode(Some(&query));

        let mut query_parameter_map =
            build_query_parameters_with_timeout(&stmt.settings, timeout_seconds);

        let conn_arc = stmt.conn.clone();

        let request_id = request_id.unwrap_or_else(uuid::Uuid::new_v4);

        let (query_bindings, csv_bytes) = split_bindings(&bindings)?;

        let bind_stage_path = if let Some(bytes) = csv_bytes {
            let path = self
                .upload_csv_bindings_to_stage(
                    operation_ctx,
                    &conn_arc,
                    &transport.http_client,
                    &transport.query_parameters,
                    &transport.retry_policy,
                    bytes,
                )
                .await?;
            inject_timestamp_input_format_auto(&mut query_parameter_map);
            Some(path)
        } else {
            None
        };

        let statement_timeout = timeout_seconds
            .filter(|&seconds| seconds > 0)
            .map(|seconds| Duration::from_secs(u64::from(seconds)));
        let (query_context, query_timeout, transport) = {
            let conn = conn_arc.lock().await;
            let qctx = conn.query_context_cache.get_query_context_snapshot().await;
            let query_timeout = conn.timeout_config.query_timeout;
            let transport = QueryTransport {
                retry_policy: RetryPolicy::statement_submission(
                    &conn.effective_settings(),
                    query_timeout.is_some() || statement_timeout.is_some(),
                ),
                ..transport
            };
            (qctx, query_timeout, transport)
        };

        let query_input = QueryInput {
            sql: query.clone(),
            bindings: query_bindings,
            bind_stage: bind_stage_path,
            describe_only,
            query_parameters: query_parameter_map,
            query_context,
        };

        let response = submit_query(
            operation_ctx.map(|operation_ctx| (operation_ctx, report)),
            &conn_arc,
            &transport,
            query_input,
            execution_mode,
            request_id,
            SubmitDeadline::Statement {
                query_timeout,
                statement_timeout,
            },
        )
        .await?;

        update_caches(&conn_arc, &query, &response).await;

        stmt.state = StatementState::Executed;
        let skip_upload_on_content_match = stmt
            .settings
            .get_bool(param_names::SKIP_UPLOAD_ON_CONTENT_MATCH)
            .unwrap_or(false);
        // `PUT_FASTFAIL`/`GET_FASTFAIL` have no registry default, so this is `None`
        // unless set on the statement. Session/connection value and the wrapper
        // preset are applied later in `extract_rowset_data`, once `conn` is locked.
        let put_fastfail = stmt.settings.get_bool(param_names::PUT_FASTFAIL);
        let get_fastfail = stmt.settings.get_bool(param_names::GET_FASTFAIL);
        let cwd = stmt
            .settings
            .get_string(param_names::CWD)
            .map(std::path::PathBuf::from);

        let data = response.data;
        let descriptor = response_to_descriptor(&data, &self.wrapper_presets);
        if let Some(multi) =
            multistatement::try_into_multi_result(&data, descriptor.clone(), Some(request_id))
        {
            if let ExecuteQueryResult::Multi { query_ids, .. } = &multi {
                conn_arc
                    .lock()
                    .await
                    .record_statement_prefetch(query_ids.iter().map(String::as_str), &stmt.settings)
                    .await;
            }
            return Ok(multi);
        }

        let rowset_data = self
            .extract_rowset_data(
                operation_ctx,
                &conn_arc,
                data,
                Some((query, transport.query_parameters)),
                skip_upload_on_content_match,
                put_fastfail,
                get_fastfail,
                cwd,
            )
            .await?;
        let mut reader_ctx = resolve_reader_ctx(&conn_arc).await?;
        reader_ctx
            .prefetch_config
            .apply_statement_params(&stmt.settings);
        if !descriptor.query_id.is_empty()
            && PrefetchConfig::has_statement_overrides(&stmt.settings)
        {
            conn_arc.lock().await.statement_prefetch_by_query_id.insert(
                descriptor.query_id.clone(),
                reader_ctx.prefetch_config.clone(),
            );
        }
        Ok(self.build_execute_result(rowset_data, descriptor, reader_ctx, Some(request_id)))
    }

    /// Decodes the row data from a query response, dispatching PUT/GET when
    /// `data.command` is set. `refresh_sql` (the original SQL + parameters)
    /// lets the file manager re-issue the PUT/GET to refresh stage
    /// credentials mid-transfer. Callers pass `Some` when they can supply the
    /// originating SQL (the sync execute path always can; the async
    /// result-fetch path only when the response carries `sqlText`) and `None`
    /// otherwise, which disables stage-info refresh for that transfer.
    ///
    /// `operation_ctx` is forwarded to the PUT/GET transfer so a cancel aborts the in-flight
    /// cloud transfer rather than only dropping it locally.
    // One arg over the 7-arg clippy threshold, since `operation_ctx` joined the three
    // statement-level PUT/GET overrides; mirrors `upload_to_gcs_or_skip`.
    #[allow(clippy::too_many_arguments)]
    async fn extract_rowset_data(
        &self,
        operation_ctx: Option<&OperationCtx>,
        conn: &Arc<Mutex<Connection>>,
        data: query_response::Data,
        refresh_sql: Option<(String, QueryParameters)>,
        skip_upload_on_content_match: bool,
        put_fastfail_override: Option<bool>,
        get_fastfail_override: Option<bool>,
        cwd: Option<std::path::PathBuf>,
    ) -> Result<query_response::RowsetData, ApiError> {
        match data.command.as_deref() {
            Some(command) => {
                {
                    let conn = conn.lock().await;
                    if conn.xp_backend_arc().context(QuerySnafu)?.is_some() {
                        let operation = match command {
                            "UPLOAD" => "upload_stream",
                            "DOWNLOAD" => "download_stream",
                            _ => "file_transfer",
                        };
                        return Err(crate::rest::snowflake::RestError::from(
                            crate::xp_backend::XpHostError::unsupported(operation),
                        ))
                        .context(QuerySnafu);
                    }
                }
                // PUT/GET refresh context: lets the file manager re-issue
                // this SQL when stage credentials expire mid-transfer.
                let stage_info_refresh_context =
                    refresh_sql.map(|(sql, query_parameters)| StageInfoRefreshContext {
                        sql,
                        query_parameters,
                        conn: conn.clone(),
                    });
                // Late-bind connection params so post-init `set_option`
                // overrides take effect (mirrors `LogoutConfig`).
                let (
                    retry_policy,
                    use_s3_regional_url_session_param,
                    unsafe_file_write,
                    put_fastfail,
                    put_compress_level,
                    put_tempdir,
                    get_fastfail,
                    stage_transport,
                    http_client_cache,
                    cleanup_wait,
                ) = {
                    let conn = conn.lock().await;
                    let effective_settings = conn.effective_settings();
                    (
                        crate::config::retry::RetryPolicy::put_get(&effective_settings),
                        conn.use_s3_regional_url_session_param().await,
                        conn.unsafe_file_write(),
                        // precedence: statement setting > session override > connection seed > wrapper preset
                        put_fastfail_override
                            .or_else(|| conn.put_fastfail())
                            .unwrap_or(self.wrapper_presets.put_get_fastfail_default),
                        conn.put_compress_level(self.wrapper_presets.put_compress_level_default),
                        conn.put_tempdir(),
                        get_fastfail_override
                            .or_else(|| conn.get_fastfail())
                            .unwrap_or(self.wrapper_presets.put_get_fastfail_default),
                        conn.stage_transport(
                            &self.crl_manager,
                            &self.root_store_provider,
                            self.governor
                                .register_command(data.resolved_command_parallel()),
                        ),
                        conn.storage_http_client_cache.clone().unwrap_or_else(|| {
                            debug_assert!(false, "PUT/GET on a connection that never logged in");
                            crate::file_manager::StorageHttpClientCache::new()
                        }),
                        conn.timeout_config.cleanup_wait,
                    )
                };
                perform_put_get_transfer(
                    operation_ctx
                        .map(|operation_ctx| operation_ctx.bind_cleanup_scope(cleanup_wait)),
                    command,
                    &data,
                    &self.wrapper_presets,
                    &retry_policy,
                    stage_info_refresh_context,
                    use_s3_regional_url_session_param,
                    skip_upload_on_content_match,
                    put_fastfail,
                    put_compress_level,
                    put_tempdir,
                    get_fastfail,
                    cwd,
                    unsafe_file_write,
                    stage_transport,
                    &http_client_cache,
                )
                .await
                .context(QueryResponseProcessSnafu)
            }
            None => Ok(data.into_rowset_data()),
        }
    }

    /// Execute query asynchronously (non-blocking) — returns immediately with query_id.
    ///
    /// Cancelling aborts the submitted query server-side, for the same reason
    /// `statement_execute_query` does, and one specific to this path: the caller
    /// never receives the `query_id`, so a query left running is one they cannot
    /// poll, abort, or even name. The abort is armed only around the submission, so
    /// a cancel during the bind-stage upload issues none — nothing was sent yet.
    pub async fn statement_execute_async<'a>(
        &self,
        operation_ctx: Option<&OperationCtx>,
        stmt_handle: Handle,
        bindings: Option<BindingType<'a>>,
        request_id: Option<uuid::Uuid>,
        describe_only: Option<bool>,
    ) -> Result<AsyncExecuteResult, ApiError> {
        let report = AbortReport::default();
        let telemetry_id = match self.statements.get_obj(stmt_handle) {
            Some(stmt_ptr) => stmt_ptr.lock().await.conn.lock().await.telemetry_id,
            None => None,
        };
        // `async move`, so `bindings` is owned by this future rather than borrowed
        // from the frame: `BindingType` wraps a raw pointer and is `Send` but not
        // `Sync`, and the generated server trait requires a `Send` future — which a
        // borrow of a non-`Sync` value would not satisfy.
        let cleanup_report = report.clone();
        let submit = Box::pin(async move {
            let stmt_ptr =
                self.statements
                    .get_obj(stmt_handle)
                    .with_context(|| InvalidArgumentSnafu {
                        argument: "Statement handle not found".to_string(),
                    })?;

            let mut stmt = stmt_ptr.lock().await;

            let query = extract_query(&stmt)?;
            let _session_guard = self.lock_session_if_needed(&stmt.conn).await;

            self.ensure_file_transfer_allowed(&query, &stmt.conn)
                .await?;

            let transport = query_context(&stmt.conn).await?;
            let mut query_parameter_map = build_query_parameters(&stmt.settings);
            let conn_arc = stmt.conn.clone();

            let (query_bindings, csv_bytes) = split_bindings(&bindings)?;

            let bind_stage_path = if let Some(bytes) = csv_bytes {
                let path = self
                    .upload_csv_bindings_to_stage(
                        operation_ctx,
                        &conn_arc,
                        &transport.http_client,
                        &transport.query_parameters,
                        &transport.retry_policy,
                        bytes,
                    )
                    .await?;
                inject_timestamp_input_format_auto(&mut query_parameter_map);
                Some(path)
            } else {
                None
            };

            let (query_context, transport) = {
                let conn = stmt.conn.lock().await;
                let qctx = conn.query_context_cache.get_query_context_snapshot().await;
                let transport = QueryTransport {
                    retry_policy: RetryPolicy::statement_submission(
                        &conn.effective_settings(),
                        false,
                    ),
                    ..transport
                };
                (qctx, transport)
            };
            let query_input = QueryInput {
                sql: query.clone(),
                bindings: query_bindings,
                bind_stage: bind_stage_path,
                describe_only,
                query_parameters: query_parameter_map,
                query_context,
            };
            let request_id = request_id.unwrap_or_else(uuid::Uuid::new_v4);

            let abort_cleanup = RequestAbort::new(
                conn_arc.clone(),
                request_id,
                query.clone(),
                "async submission",
            )
            .on_cancel(&cleanup_report);

            let result = with_cleanup_opt(
                operation_ctx,
                transport.cleanup_wait,
                abort_cleanup,
                Box::pin(with_session_refresh(&conn_arc, |token| {
                    let transport = &transport;
                    let query_input = &query_input;
                    async move {
                        submit_statement_async(
                            &transport.http_client,
                            &transport.query_parameters,
                            token.reveal(),
                            query_input,
                            request_id,
                            &transport.retry_policy,
                            transport.xp_backend.as_deref(),
                        )
                        .await
                    }
                })),
            )
            .await?;

            // A 200 that carries no usable id means GS accepted the submission but
            // the caller cannot name the query it created. `with_cleanup_opt`'s
            // cleanup covers cancellation only and is already disarmed by the time
            // the submit future returns, so the abort has to be fired here or the
            // query is orphaned — the same leak a cancelled submit would cause,
            // reached without any cancellation.
            //
            // `filter` rather than a bare `None` check: an empty string is not a
            // usable id either, and would otherwise be handed back as a valid one.
            let query_id = match result.query_id.clone().filter(|id| !id.is_empty()) {
                Some(id) => id,
                None => {
                    abort_unnameable_submission(&conn_arc, request_id, &query).await;
                    return MissingQueryIdSnafu {
                        ids: QueryIds {
                            request_id: Some(request_id),
                            query_id: result.query_id,
                        },
                    }
                    .fail()
                    .context(QuerySnafu);
                }
            };

            update_caches(&conn_arc, &query, &result.response).await;

            {
                let mut conn = stmt.conn.lock().await;
                conn.record_statement_prefetch(std::iter::once(query_id.as_str()), &stmt.settings)
                    .await;
            }

            stmt.state = StatementState::Executed;

            Ok(AsyncExecuteResult {
                query_id,
                request_id,
            })
        });
        run_reporting_abort(operation_ctx, "statement_execute_async", &report, submit)
            .instrument(crate::snowflake_op_span!(
                "statement_execute_async",
                telemetry_id
            ))
            .await
    }

    /// Cancelling abandons the fetch and, on the PUT/GET branch, aborts the
    /// in-flight cloud transfer through `operation_ctx`. Nothing is aborted server-side:
    /// the query this reads has already finished, so there is no running query
    /// left to abort as there is for `statement_execute_query`.
    pub async fn connection_get_query_result(
        &self,
        operation_ctx: Option<&OperationCtx>,
        conn_handle: Handle,
        query_id: String,
    ) -> Result<ExecuteQueryResult, ApiError> {
        let telemetry_id = self.telemetry_id_for_conn(conn_handle).await;
        let fetch = Box::pin(async {
            let conn_ptr = self.connections.get_obj(conn_handle).with_context(|| {
                InvalidArgumentSnafu {
                    argument: "Connection handle not found".to_string(),
                }
            })?;
            let _session_guard = self.lock_session_if_needed(&conn_ptr).await;

            let data = fetch_query_response_data(&conn_ptr, &query_id).await?;
            let descriptor = response_to_descriptor(&data, &self.wrapper_presets);
            // No submission UUID on this path: the result is fetched by query ID
            // via an endpoint that sends no `?requestId=`.
            if let Some(multi) =
                multistatement::try_into_multi_result(&data, descriptor.clone(), None)
            {
                if let ExecuteQueryResult::Multi { query_ids, .. } = &multi {
                    conn_ptr
                        .lock()
                        .await
                        .inherit_statement_prefetch(&query_id, query_ids);
                }
                return Ok(multi);
            }

            // Build a refresh context when the response carries the original
            // SQL (`sqlText`). Async PUT/GET retrieval goes through
            // `monitoring/queries/{queryId}/result` which populates `sqlText`;
            // without it we cannot re-issue the command, so stage-info refresh
            // is disabled for this path.
            let refresh_sql = match data.command.as_deref() {
                Some(_) => {
                    let transport = query_context(&conn_ptr).await?;
                    match data.sql_text.clone() {
                        Some(sql) => Some((sql, transport.query_parameters)),
                        None => {
                            tracing::debug!(
                                "async PUT/GET response missing sqlText; stage-info refresh disabled"
                            );
                            None
                        }
                    }
                }
                None => None,
            };
            // This is the path a PUT/GET submitted earlier is retrieved on, so
            // `operation_ctx` is forwarded: a cancel here tears down the cloud transfer
            // rather than only abandoning this request. The four `None`s that
            // follow `refresh_sql` are unrelated to it — there is no `Statement` on this
            // path to carry per-statement PUT/GET overrides, so
            // `extract_rowset_data` falls back to connection/session and then the
            // wrapper preset. `skip_upload_on_content_match` is defensively false.
            let rowset_data = self
                .extract_rowset_data(operation_ctx, &conn_ptr, data, refresh_sql, false, None, None, None)
                .await?;
            let mut reader_ctx = resolve_reader_ctx(&conn_ptr).await?;
            if let Some(config) = conn_ptr
                .lock()
                .await
                .statement_prefetch_by_query_id
                .get(&query_id)
                .cloned()
            {
                reader_ctx.prefetch_config = config;
            }
            Ok(self.build_execute_result(rowset_data, descriptor, reader_ctx, None))
        }
        .instrument(crate::snowflake_op_span!(
            "connection_get_query_result",
            telemetry_id
        )));
        run_opt(operation_ctx, "connection_get_query_result", fetch).await
    }

    /// Cancelling drops the in-flight abort-request. The server may already
    /// have processed it. This call does not send another abort.
    pub async fn connection_abort_query(
        &self,
        operation_ctx: Option<&OperationCtx>,
        conn_handle: Handle,
        query_id: String,
    ) -> Result<AbortOutcome, ApiError> {
        run_opt(
            operation_ctx,
            "connection_abort_query",
            Box::pin(self.connection_abort_query_inner(conn_handle, query_id)),
        )
        .await
    }

    async fn connection_abort_query_inner(
        &self,
        conn_handle: Handle,
        query_id: String,
    ) -> Result<AbortOutcome, ApiError> {
        let telemetry_id = self.telemetry_id_for_conn(conn_handle).await;
        async {
            let conn_ptr =
                self.connections
                    .get_obj(conn_handle)
                    .with_context(|| InvalidArgumentSnafu {
                        argument: "Connection handle not found".to_string(),
                    })?;

            let transport = query_context(&conn_ptr).await?;

            with_valid_session(&conn_ptr, |token| {
                let transport = &transport;
                let query_id = &query_id;
                async move {
                    snowflake_abort_query(
                        &transport.http_client,
                        &transport.query_parameters,
                        token.reveal(),
                        query_id,
                        transport.xp_backend.as_deref(),
                    )
                    .await
                }
            })
            .await
        }
        .instrument(crate::snowflake_op_span!(
            "connection_abort_query",
            telemetry_id
        ))
        .await
    }
}

/// Abort a submission GS accepted but whose `query_id` never reached the caller.
///
/// Distinct from the cancellation cleanup: that one is armed against the operation
/// token and disarmed as soon as the submit future returns, so it cannot cover a
/// submit that *succeeded* at the HTTP level while yielding nothing the caller can
/// abort with. Best-effort, and bounded by the `abort_request_timeout`
/// parameter unless that is `0` or negative; the outcome is logged rather than
/// returned, because the error the caller receives is not a cancellation and
/// has nowhere to carry an abort acknowledgement.
async fn abort_unnameable_submission(
    conn_arc: &Arc<Mutex<Connection>>,
    request_id: uuid::Uuid,
    sql: &str,
) {
    match abort_query_by_request_id(conn_arc, request_id.to_string(), sql.to_string()).await {
        Ok(outcome) => tracing::warn!(
            ?outcome,
            %request_id,
            "aborted an async submission that returned no query id"
        ),
        Err(error) => tracing::warn!(
            %error,
            %request_id,
            "failed to abort an async submission that returned no query id"
        ),
    }
}

/// Return the SQL text attached to a statement, or an error if none has been set.
fn extract_query(stmt: &Statement) -> Result<String, ApiError> {
    stmt.query.clone().with_context(|| InvalidArgumentSnafu {
        argument: "Query not found".to_string(),
    })
}

pub struct Statement {
    pub state: StatementState,
    pub(crate) settings: ParamStore,
    pub query: Option<String>,
    pub conn: Arc<Mutex<Connection>>,
}

#[derive(Debug, Clone)]
pub enum StatementState {
    Initialized,
    Executed,
}

impl Statement {
    pub fn new(conn: Arc<Mutex<Connection>>) -> Self {
        Statement {
            settings: ParamStore::new(),
            state: StatementState::Initialized,
            query: None,
            conn,
        }
    }

    pub(crate) fn execution_mode(&self, query: Option<&str>) -> QueryExecutionMode {
        let async_requested = self
            .settings
            .get(param_names::ASYNC_EXECUTION)
            .and_then(parse_bool_setting)
            .unwrap_or(false);

        if async_requested && !query.is_some_and(is_file_transfer) {
            return QueryExecutionMode::Async;
        }
        QueryExecutionMode::Blocking
    }
}

fn setting_to_json_value(setting: &Setting) -> serde_json::Value {
    match setting {
        Setting::String(s) => serde_json::Value::String(s.clone()),
        Setting::Int(i) => serde_json::json!(i),
        Setting::Double(d) => serde_json::json!(d),
        Setting::Bool(b) => serde_json::Value::Bool(*b),
        Setting::Bytes(b) => serde_json::Value::String(String::from_utf8_lossy(b).into_owned()),
    }
}

fn build_query_parameters(settings: &ParamStore) -> Option<HashMap<String, serde_json::Value>> {
    let mut params = HashMap::new();
    for def in param_registry::registry().all_params() {
        if !def.is_sent_as_query_parameter() {
            continue;
        }
        if let Some(setting) = settings.get_any(def.canonical_name) {
            params.insert(
                def.canonical_name.to_ascii_uppercase(),
                setting_to_json_value(setting),
            );
        }
    }
    // Keys with no registry entry reach GS unchanged: no server-side name
    // mapping, no value validation, just an uppercased key.
    for (key, setting) in settings.iter() {
        if is_unregistered_param(key) && !matches!(setting, Setting::Bytes(_)) {
            params
                .entry(key.to_uppercase())
                .or_insert_with(|| setting_to_json_value(setting));
        }
    }
    if params.is_empty() {
        None
    } else {
        Some(params)
    }
}

fn build_query_parameters_with_timeout(
    settings: &ParamStore,
    timeout_seconds: Option<u32>,
) -> Option<HashMap<String, serde_json::Value>> {
    let mut params = build_query_parameters(settings).unwrap_or_default();
    if let Some(t) = timeout_seconds.filter(|&t| t > 0) {
        params.insert(
            "STATEMENT_TIMEOUT_IN_SECONDS".to_string(),
            serde_json::Value::Number(t.into()),
        );
    }
    if params.is_empty() {
        None
    } else {
        Some(params)
    }
}

fn parse_bool_setting(setting: &Setting) -> Option<bool> {
    match setting {
        Setting::Bool(v) => Some(*v),
        Setting::String(s) => {
            let s = s.trim();
            if s.eq_ignore_ascii_case("true") || s.eq_ignore_ascii_case("yes") || s == "1" {
                Some(true)
            } else if s.eq_ignore_ascii_case("false") || s.eq_ignore_ascii_case("no") || s == "0" {
                Some(false)
            } else {
                None
            }
        }
        Setting::Int(v) => Some(*v != 0),
        _ => None,
    }
}

/// GS error code for "Statement provided can not be prepared", returned when a
/// `describeOnly` request names a statement GS only accepts for direct
/// execution, such as `ALTER SESSION`, `COMMIT`, `PUT`, and `GET`.
const GS_CODE_STATEMENT_NOT_PREPARABLE: i32 = 7;

/// Prepare metadata for a statement whose describe was skipped or refused.
///
/// The empty column and bind lists leave the statement executable: the SQL is
/// already stored on the statement, and execute submits it without
/// `describeOnly`.
fn describe_skipped_prepare_result(query: String) -> PrepareResult {
    PrepareResult {
        stream: crate::chunks::empty_reader(),
        query_id: String::new(),
        columns: Vec::new(),
        number_of_binds: 0,
        query,
        sql_state: None,
        array_bind_supported: false,
        binds: Vec::new(),
        request_id: uuid::Uuid::new_v4(),
    }
}

fn prepare_result_for_describe_error(
    err: ApiError,
    query: String,
) -> Result<PrepareResult, ApiError> {
    if err.vendor_code() == Some(GS_CODE_STATEMENT_NOT_PREPARABLE) {
        tracing::debug!("statement_prepare: GS cannot describe this statement");
        Ok(describe_skipped_prepare_result(query))
    } else {
        Err(err)
    }
}

/// Best-effort detection of file transfer commands (PUT/GET) from SQL text.
///
/// Snowflake's async API does not support file transfers. Submitting PUT/GET with
/// asyncExec=true returns a poll URL, but polling returns error 612 "Result not found"
/// because file transfer metadata is only available synchronously.
///
/// We parse SQL to detect PUT/GET and force sync mode. If detection fails, error 612
/// triggers a retry with sync mode (see snowflake_query_with_client).
fn is_file_transfer(sql: &str) -> bool {
    let s = skip_leading_whitespace_and_comments(sql);
    if s.len() < 4 {
        return false;
    }
    let prefix = &s[..3];
    let next_char = s.as_bytes()[3];
    let is_put_or_get = prefix.eq_ignore_ascii_case("PUT") || prefix.eq_ignore_ascii_case("GET");
    // Must be followed by whitespace or comment start (-- or /*)
    let valid_separator = next_char.is_ascii_whitespace() || next_char == b'/' || next_char == b'-';
    is_put_or_get && valid_separator
}

/// Strips leading whitespace, line comments (--), and block comments (/* */)
pub(super) fn skip_leading_whitespace_and_comments(s: &str) -> &str {
    let mut s = s;
    loop {
        s = s.trim_start();

        // Skip line comments: -- ... \n
        if s.starts_with("--") {
            match s.find('\n') {
                Some(pos) => s = &s[pos + 1..],
                None => return "", // Comment extends to end
            }
            continue;
        }

        // Skip block comments: /* ... */
        if s.starts_with("/*") {
            match s.find("*/") {
                Some(pos) => s = &s[pos + 2..],
                None => return "", // Unterminated comment
            }
            continue;
        }

        break;
    }
    s
}

#[derive(Snafu, Debug, error_trace::ErrorTrace)]
pub enum StatementError {
    #[snafu(display("Unsupported bind parameter type: {type_}"))]
    UnsupportedBindParameterType {
        type_: String,
        #[snafu(implicit)]
        location: snafu::Location,
    },
    #[snafu(display("Invalid state transition: {msg}"))]
    InvalidStateTransition {
        msg: String,
        #[snafu(implicit)]
        location: snafu::Location,
    },
}

/// Extract JSON bindings from a `DataPtr` -- **zero-copy with validation**.
///
/// Returns a reference directly into the language wrapper's memory with **no allocation**.
/// The lifetime is tied to the DataPtr, ensuring the slice doesn't outlive the pointed data.
///
/// ## Memory / allocation details
///
/// Total allocations: **ZERO**
/// 1. **DataPtr.slice()**: creates a `&[u8]` slice over wrapper memory (no allocation)
/// 2. **UTF-8 validation**: validates bytes are valid UTF-8 (no allocation)
/// 3. **JSON syntax validation**: RawValue::from_string checks JSON syntax (no allocation)
///
/// ## Validation
///
/// This function performs validation to catch errors early:
/// - **UTF-8 validation**: Ensures the bytes are valid UTF-8
/// - **JSON syntax validation**: RawValue validates basic JSON structure
///
/// The Snowflake server still validates the full JSON structure, types, and formats.
///
/// ## Safety contract
///
/// The caller (language wrapper) MUST guarantee:
/// 1. The pointer points to memory that remains valid for the entire `statement_execute_query` call
/// 2. `statement_execute_query` is called synchronously (blocks until HTTP completes)
pub(crate) fn parse_json_bindings<'a>(
    data_ptr: &'a DataPtr<'a>,
) -> Result<&'a RawValue, StatementError> {
    // Get the byte slice from the pointer - zero allocation.
    // The slice lifetime is tied to DataPtr, ensuring safety.
    let json_bytes: &'a [u8] = data_ptr.slice();

    // Validate UTF-8 encoding - zero allocation.
    let json_str: &'a str = std::str::from_utf8(json_bytes).map_err(|_| {
        UnsupportedBindParameterTypeSnafu {
            type_: "Bindings data is not valid UTF-8".to_string(),
        }
        .build()
    })?;

    // Validate JSON syntax - zero allocation.
    // RawValue::from_string checks that the string is valid JSON without parsing it fully.
    let raw: &'a RawValue = serde_json::from_str(json_str).map_err(|e| {
        UnsupportedBindParameterTypeSnafu {
            type_: format!("Bindings data is not valid JSON: {}", e),
        }
        .build()
    })?;

    Ok(raw)
}

/// Splits an optional `BindingType` into its two mutually-exclusive components:
/// - `query_bindings`: parsed JSON `RawValue` for inline JSON bindings.
/// - `csv_bytes`: raw CSV byte slice for stage-based CSV bindings.
///
/// Exactly one of the two is `Some` when `bindings` is `Some`; both are `None`
/// when `bindings` is `None`. The two fields being separate is load-bearing:
/// the `QueryInput` struct requires them as distinct optional fields.
fn split_bindings<'a>(
    bindings: &'a Option<BindingType<'a>>,
) -> Result<(Option<&'a RawValue>, Option<&'a [u8]>), ApiError> {
    Ok(match bindings {
        None => (None, None),
        Some(BindingType::Json(ptr)) => (
            Some(parse_json_bindings(ptr).context(StatementSnafu)?),
            None,
        ),
        Some(BindingType::Csv(ptr)) => (None, Some(ptr.slice())),
    })
}

const TIMESTAMP_INPUT_FORMAT_KEY: &str = "TIMESTAMP_INPUT_FORMAT";
const TIMESTAMP_INPUT_FORMAT_VALUE_AUTO: &str = "AUTO";

fn inject_timestamp_input_format_auto(
    query_parameters: &mut Option<HashMap<String, serde_json::Value>>,
) {
    let map = query_parameters.get_or_insert_with(HashMap::new);
    map.insert(
        TIMESTAMP_INPUT_FORMAT_KEY.to_string(),
        serde_json::Value::String(TIMESTAMP_INPUT_FORMAT_VALUE_AUTO.to_string()),
    );
}

#[cfg(test)]
mod tests {
    use super::super::result_set;
    use super::*;
    use crate::rest::snowflake::query_request;
    use crate::rest::snowflake::query_response::Data;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    #[test]
    fn parse_bool_setting_accepts_native_bool_values() {
        assert_eq!(parse_bool_setting(&Setting::Bool(true)), Some(true));
        assert_eq!(parse_bool_setting(&Setting::Bool(false)), Some(false));
    }

    #[test]
    fn query_tag_statement_option_is_forwarded_as_query_parameter() {
        // Stored under the canonical key (as `statement_set_options` resolves it).
        let mut settings = ParamStore::new();
        settings.insert(
            "query_tag".to_string(),
            Setting::String("stmt_tag".to_string()),
        );
        let params = build_query_parameters(&settings).expect("QUERY_TAG should be forwarded");
        assert_eq!(
            params.get("QUERY_TAG"),
            Some(&serde_json::Value::String("stmt_tag".to_string()))
        );
    }

    #[test]
    fn timezone_statement_option_is_forwarded_as_query_parameter() {
        let mut settings = ParamStore::new();
        settings.insert(
            "timezone".to_string(),
            Setting::String("America/New_York".to_string()),
        );
        let params = build_query_parameters(&settings).expect("TIMEZONE should be forwarded");
        assert_eq!(
            params.get("TIMEZONE"),
            Some(&serde_json::Value::String("America/New_York".to_string()))
        );
    }

    #[tokio::test]
    async fn statement_accepts_timezone_override() {
        let ds = DatabaseDriverV1::new();
        let ch = ds.connection_new();
        let sh = ds.statement_new(ch).unwrap();
        ds.statement_set_option(
            sh,
            "TIMEZONE".into(),
            Setting::String("America/New_York".into()),
        )
        .await
        .unwrap();
        ds.statement_release(sh).unwrap();
        ds.connection_release(ch).unwrap();
    }

    #[test]
    fn prefetch_statement_options_never_become_query_parameters() {
        let mut settings = ParamStore::new();
        settings.insert(
            param_names::CLIENT_PREFETCH_THREADS.as_str().to_owned(),
            Setting::Int(8),
        );
        settings.insert(
            param_names::CLIENT_RESULT_QUEUE_SIZE.as_str().to_owned(),
            Setting::Int(16),
        );
        assert!(build_query_parameters(&settings).is_none());
    }

    #[test]
    fn registered_client_only_statement_option_is_not_forwarded() {
        let mut settings = ParamStore::new();
        settings.insert(
            "skip_upload_on_content_match".to_string(),
            Setting::Bool(true),
        );
        assert!(
            build_query_parameters(&settings).is_none(),
            "registered client-only statement option must not be forwarded to GS"
        );
    }

    #[test]
    fn unregistered_statement_option_is_forwarded_to_gs() {
        let mut settings = ParamStore::new();
        settings.insert(
            "DATE_INPUT_FORMAT".to_string(),
            Setting::String("MM-DD-YYYY".to_string()),
        );
        let params =
            build_query_parameters(&settings).expect("unregistered option should be forwarded");
        assert_eq!(
            params.get("DATE_INPUT_FORMAT"),
            Some(&serde_json::Value::String("MM-DD-YYYY".to_string()))
        );
    }

    #[test]
    fn unregistered_statement_option_forwarding_is_not_special_cased_to_date_formats() {
        let mut settings = ParamStore::new();
        settings.insert(
            "SF_PARTNER".to_string(),
            Setting::String("FAKE_PARTNER".to_string()),
        );
        let params =
            build_query_parameters(&settings).expect("unregistered option should be forwarded");
        assert_eq!(
            params.get("SF_PARTNER"),
            Some(&serde_json::Value::String("FAKE_PARTNER".to_string()))
        );
    }

    #[test]
    fn unregistered_statement_option_key_is_uppercased_for_gs() {
        let mut settings = ParamStore::new();
        settings.insert(
            "date_input_format".to_string(),
            Setting::String("MM-DD-YYYY".to_string()),
        );
        let params = build_query_parameters(&settings).expect("should be forwarded");
        assert_eq!(
            params.get("DATE_INPUT_FORMAT"),
            Some(&serde_json::Value::String("MM-DD-YYYY".to_string()))
        );
    }

    #[test]
    fn unregistered_statement_options_coexist_with_registered_ones() {
        let mut settings = ParamStore::new();
        settings.insert(
            "query_tag".to_string(),
            Setting::String("stmt_tag".to_string()),
        );
        settings.insert(
            "SF_PARTNER".to_string(),
            Setting::String("FAKE_PARTNER".to_string()),
        );
        let params = build_query_parameters(&settings).expect("both should be forwarded");
        assert_eq!(params.len(), 2);
        assert_eq!(
            params.get("QUERY_TAG"),
            Some(&serde_json::Value::String("stmt_tag".to_string()))
        );
        assert_eq!(
            params.get("SF_PARTNER"),
            Some(&serde_json::Value::String("FAKE_PARTNER".to_string()))
        );
    }

    #[test]
    fn unregistered_statement_options_differing_only_in_case_do_not_panic() {
        let mut settings = ParamStore::new();
        settings.insert(
            "date_input_format".to_string(),
            Setting::String("MM-DD-YYYY".to_string()),
        );
        settings.insert(
            "DATE_INPUT_FORMAT".to_string(),
            Setting::String("YYYY-MM-DD".to_string()),
        );
        let params = build_query_parameters(&settings).expect("should be forwarded");
        assert_eq!(params.len(), 1);
        assert!(params.contains_key("DATE_INPUT_FORMAT"));
    }

    #[test]
    fn unregistered_statement_option_bytes_value_is_not_forwarded() {
        let mut settings = ParamStore::new();
        settings.insert(
            "SF_PARTNER".to_string(),
            Setting::Bytes(vec![0x01, 0x02, 0x03]),
        );
        assert_eq!(build_query_parameters(&settings), None);
    }

    #[tokio::test]
    async fn registered_session_only_statement_option_still_errors() {
        let ds = DatabaseDriverV1::new();
        let ch = ds.connection_new();
        let sh = ds.statement_new(ch).unwrap();
        let err = ds
            .statement_set_option(sh, "client_memory_limit".into(), Setting::Int(8))
            .await
            .unwrap_err();
        assert!(
            err.to_string().contains("not statement-scoped"),
            "unexpected: {err}"
        );
        ds.statement_release(sh).unwrap();
        ds.connection_release(ch).unwrap();
    }

    #[tokio::test]
    async fn statement_prefetch_options_are_canonicalized_and_validated_by_both_setters() {
        let ds = DatabaseDriverV1::new();
        let ch = ds.connection_new();
        let sh = ds.statement_new(ch).unwrap();
        ds.statement_set_option(
            sh,
            "client_prefetch_threads".into(),
            Setting::String("6".into()),
        )
        .await
        .unwrap();
        ds.statement_set_options(
            sh,
            HashMap::from([(
                "client_result_queue_size".into(),
                Setting::String("12".into()),
            )]),
        )
        .await
        .unwrap();
        let stmt_ptr = ds.statements.get_obj(sh).unwrap();
        {
            let stmt = stmt_ptr.lock().await;
            assert_eq!(
                stmt.settings
                    .get_any(param_names::CLIENT_PREFETCH_THREADS.as_str()),
                Some(&Setting::Int(6)),
            );
            assert_eq!(
                stmt.settings
                    .get_any(param_names::CLIENT_RESULT_QUEUE_SIZE.as_str()),
                Some(&Setting::Int(12)),
            );
        }

        for (key, max) in [
            (
                "client_prefetch_threads",
                tokio::sync::Semaphore::MAX_PERMITS as i64,
            ),
            (
                "client_result_queue_size",
                (tokio::sync::Semaphore::MAX_PERMITS as u64).min(u32::MAX as u64) as i64,
            ),
        ] {
            for invalid in [
                Setting::Int(0),
                Setting::Int(-1),
                Setting::Int(max + 1),
                Setting::String("0".into()),
                Setting::String("-1".into()),
                Setting::String("1.5".into()),
                Setting::String("9223372036854775808".into()),
                Setting::Double(1.0),
            ] {
                assert!(
                    ds.statement_set_option(sh, key.into(), invalid.clone())
                        .await
                        .is_err()
                );
                assert!(
                    ds.statement_set_options(sh, HashMap::from([(key.into(), invalid)]))
                        .await
                        .is_err()
                );
            }
        }
        let stmt = stmt_ptr.lock().await;
        assert_eq!(
            stmt.settings
                .get_any(param_names::CLIENT_PREFETCH_THREADS.as_str()),
            Some(&Setting::Int(6)),
        );
        assert_eq!(
            stmt.settings
                .get_any(param_names::CLIENT_RESULT_QUEUE_SIZE.as_str()),
            Some(&Setting::Int(12)),
        );
        drop(stmt);
        ds.statement_release(sh).unwrap();
        ds.connection_release(ch).unwrap();
    }

    async fn statement_with_prefetch_overrides(
        ds: &DatabaseDriverV1,
        server: &MockServer,
    ) -> (Handle, Handle) {
        use crate::rest::snowflake::SessionTokens;

        let ch = ds.connection_new();
        let conn_ptr = ds.connections.get_obj(ch).unwrap();
        {
            let mut conn = conn_ptr.lock().await;
            conn.http_client = Some(reqwest::Client::new());
            conn.server_url = Some(server.uri());
            conn.client_info =
                Some(crate::config::rest_parameters::test_fixtures::test_client_info());
            *conn.tokens.write().await = Some(SessionTokens {
                session_token: "test-session-token".into(),
                master_token: "test-master-token".into(),
                session_id: None,
                session_expires_at: None,
                master_expires_at: None,
                master_validity: None,
            });
            conn.timeout_config.chunk_read_timeout = Some(std::time::Duration::from_secs(17));
            conn.session_overrides
                .insert("CLIENT_PREFETCH_THREADS".into(), Setting::Int(6));
            conn.session_overrides
                .insert("CLIENT_RESULT_QUEUE_SIZE".into(), Setting::Int(10));
            let mut session = conn.session_parameters.write().await;
            session.insert("CLIENT_PREFETCH_THREADS".into(), Setting::Int(3));
            session.insert("CLIENT_MEMORY_LIMIT".into(), Setting::Int(512));
        }
        let sh = ds.statement_new(ch).unwrap();
        ds.statement_set_sql_query(sh, "SELECT 1".into())
            .await
            .unwrap();
        ds.statement_set_options(
            sh,
            HashMap::from([
                ("CLIENT_PREFETCH_THREADS".into(), Setting::Int(8)),
                ("CLIENT_RESULT_QUEUE_SIZE".into(), Setting::Int(16)),
            ]),
        )
        .await
        .unwrap();
        (ch, sh)
    }

    fn prefetch_query_response(query_id: &str) -> serde_json::Value {
        serde_json::json!({
            "success": true,
            "data": {
                "queryId": query_id,
                "queryResultFormat": "json",
                "statementTypeId": 4096,
                "rowtype": [{
                    "name": "N", "type": "fixed", "nullable": false,
                    "precision": 38, "scale": 0
                }],
                "rowset": [["1"]],
                "total": 1,
                "returned": 1
            }
        })
    }

    async fn change_live_prefetch_settings(ds: &DatabaseDriverV1, ch: Handle) {
        let conn_ptr = ds.connections.get_obj(ch).unwrap();
        let mut conn = conn_ptr.lock().await;
        conn.timeout_config.chunk_read_timeout = Some(std::time::Duration::from_secs(23));
        conn.session_overrides
            .insert("CLIENT_RESULT_QUEUE_SIZE".into(), Setting::Int(2));
        let mut session = conn.session_parameters.write().await;
        session.insert("CLIENT_PREFETCH_THREADS".into(), Setting::Int(2));
        session.insert("CLIENT_MEMORY_LIMIT".into(), Setting::Int(1024));
    }

    async fn assert_statement_prefetch_snapshot(ds: &DatabaseDriverV1, handle: Handle) {
        let result_ptr = ds.results.get_obj(handle).unwrap();
        let result = result_ptr.lock().await;
        let config = &result.reader_ctx.prefetch_config;
        assert_eq!(config.prefetch_threads, 8);
        assert_eq!(config.result_queue_size, Some(16));
        assert_eq!(config.memory_limit_mb, 512);
        assert_eq!(
            config.chunk_read_timeout,
            Some(std::time::Duration::from_secs(17))
        );
    }

    #[tokio::test]
    async fn result_set_snapshots_statement_prefetch_over_session_settings() {
        let server = MockServer::start().await;
        let response = prefetch_query_response("prefetch-query");
        Mock::given(method("POST"))
            .and(path("/queries/v1/query-request"))
            .respond_with(ResponseTemplate::new(200).set_body_json(&response))
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/queries/prefetch-query/result"))
            .respond_with(ResponseTemplate::new(200).set_body_json(&response))
            .expect(4)
            .mount(&server)
            .await;

        let ds = DatabaseDriverV1::new();
        let (ch, sh) = statement_with_prefetch_overrides(&ds, &server).await;
        let ExecuteQueryResult::Single { info, .. } = ds
            .statement_execute_query(None, sh, None, None, None, None)
            .await
            .unwrap()
        else {
            panic!("expected a single result");
        };
        assert_statement_prefetch_snapshot(&ds, info.handle).await;
        ds.statement_release(sh).unwrap();
        change_live_prefetch_settings(&ds, ch).await;
        assert_statement_prefetch_snapshot(&ds, info.handle).await;
        ds.result_set_release(info.handle).unwrap();

        // Both query-ID APIs must retain the snapshot after the statement is
        // released, including on repeated reads after live settings change.
        for _ in 0..2 {
            let ExecuteQueryResult::Single { info, .. } = ds
                .connection_get_query_result(None, ch, "prefetch-query".into())
                .await
                .unwrap()
            else {
                panic!("expected a single result");
            };
            assert_statement_prefetch_snapshot(&ds, info.handle).await;
            ds.result_set_release(info.handle).unwrap();
            let info = ds
                .create_result_set_from_sfqid(None, ch, "prefetch-query".into())
                .await
                .unwrap();
            assert_statement_prefetch_snapshot(&ds, info.handle).await;
            ds.result_set_release(info.handle).unwrap();
        }
        ds.connection_release(ch).unwrap();
    }

    #[tokio::test]
    async fn async_prefetch_snapshot_includes_submission_session_parameters() {
        let server = MockServer::start().await;
        let mut response = prefetch_query_response("async-prefetch");
        response["data"]["parameters"] = serde_json::json!([
            {"name": "CLIENT_PREFETCH_THREADS", "value": 11},
            {"name": "CLIENT_MEMORY_LIMIT", "value": 768}
        ]);
        Mock::given(method("POST"))
            .and(path("/queries/v1/query-request"))
            .respond_with(ResponseTemplate::new(200).set_body_json(&response))
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/queries/async-prefetch/result"))
            .respond_with(ResponseTemplate::new(200).set_body_json(&response))
            .expect(2)
            .mount(&server)
            .await;
        let ds = DatabaseDriverV1::new();
        let (ch, sh) = statement_with_prefetch_overrides(&ds, &server).await;
        {
            let stmt_ptr = ds.statements.get_obj(sh).unwrap();
            let mut stmt = stmt_ptr.lock().await;
            stmt.settings = ParamStore::new();
            stmt.settings
                .insert("CLIENT_RESULT_QUEUE_SIZE".into(), Setting::Int(16));
        }
        let submitted = ds
            .statement_execute_async(None, sh, None, None, None)
            .await
            .unwrap();
        {
            let conn_ptr = ds.connections.get_obj(ch).unwrap();
            let mut conn = conn_ptr.lock().await;
            let snapshot = conn
                .statement_prefetch_by_query_id
                .get(&submitted.query_id)
                .unwrap();
            assert_eq!(snapshot.prefetch_threads, 11);
            assert_eq!(snapshot.memory_limit_mb, 768);
            assert_eq!(snapshot.result_queue_size, Some(16));
        }
        ds.statement_release(sh).unwrap();
        change_live_prefetch_settings(&ds, ch).await;
        for _ in 0..2 {
            let ExecuteQueryResult::Single { info, .. } = ds
                .connection_get_query_result(None, ch, submitted.query_id.clone())
                .await
                .unwrap()
            else {
                panic!("expected a single result");
            };
            let result_ptr = ds.results.get_obj(info.handle).unwrap();
            let result = result_ptr.lock().await;
            let config = &result.reader_ctx.prefetch_config;
            assert_eq!(config.prefetch_threads, 11);
            assert_eq!(config.memory_limit_mb, 768);
            assert_eq!(config.result_queue_size, Some(16));
            drop(result);
            ds.result_set_release(info.handle).unwrap();
        }
        ds.connection_release(ch).unwrap();
    }

    #[tokio::test]
    async fn multistatement_prefetch_snapshots_reach_child_readers() {
        for async_execution in [false, true] {
            let server = MockServer::start().await;
            let response = serde_json::json!({
                "success": true,
                "data": {
                    "queryId": "parent",
                    "statementTypeId": 40960,
                    "resultIds": "child-a,child-b",
                    "resultTypes": "4096,4096"
                }
            });
            Mock::given(method("POST"))
                .and(path("/queries/v1/query-request"))
                .respond_with(ResponseTemplate::new(200).set_body_json(&response))
                .expect(1)
                .mount(&server)
                .await;
            if async_execution {
                Mock::given(method("GET"))
                    .and(path("/queries/parent/result"))
                    .respond_with(ResponseTemplate::new(200).set_body_json(&response))
                    .expect(1)
                    .mount(&server)
                    .await;
            }
            for id in ["child-a", "child-b"] {
                Mock::given(method("GET"))
                    .and(path(format!("/queries/{id}/result")))
                    .respond_with(
                        ResponseTemplate::new(200).set_body_json(prefetch_query_response(id)),
                    )
                    .expect(2)
                    .mount(&server)
                    .await;
            }
            let ds = DatabaseDriverV1::new();
            let (ch, sh) = statement_with_prefetch_overrides(&ds, &server).await;
            ds.statement_set_sql_query(sh, "SELECT 1; SELECT 1".into())
                .await
                .unwrap();
            let result = if async_execution {
                let submitted = ds
                    .statement_execute_async(None, sh, None, None, None)
                    .await
                    .unwrap();
                assert_eq!(submitted.query_id, "parent");
                change_live_prefetch_settings(&ds, ch).await;
                ds.connection_get_query_result(None, ch, submitted.query_id)
                    .await
                    .unwrap()
            } else {
                let result = ds
                    .statement_execute_query(None, sh, None, None, None, None)
                    .await
                    .unwrap();
                change_live_prefetch_settings(&ds, ch).await;
                result
            };
            ds.statement_release(sh).unwrap();
            let ExecuteQueryResult::Multi { query_ids, .. } = result else {
                panic!("expected a multi-statement result");
            };
            assert_eq!(query_ids, ["child-a", "child-b"]);
            for id in query_ids {
                let ExecuteQueryResult::Single { info, .. } = ds
                    .connection_get_query_result(None, ch, id.clone())
                    .await
                    .unwrap()
                else {
                    panic!("expected a child result");
                };
                assert_statement_prefetch_snapshot(&ds, info.handle).await;
                ds.result_set_release(info.handle).unwrap();
                let info = ds.create_result_set_from_sfqid(None, ch, id).await.unwrap();
                assert_statement_prefetch_snapshot(&ds, info.handle).await;
                ds.result_set_release(info.handle).unwrap();
            }
            ds.connection_release(ch).unwrap();
        }
    }

    #[test]
    fn execution_mode_uses_native_bool_async_setting() {
        let conn = Arc::new(Mutex::new(Connection::new()));
        let mut stmt = Statement::new(conn);
        stmt.settings
            .insert("async_execution".to_string(), Setting::Bool(true));

        assert_eq!(
            stmt.execution_mode(Some("SELECT 1")),
            QueryExecutionMode::Async
        );
    }

    #[tokio::test]
    async fn statement_rejects_connection_scoped_param() {
        let ds = DatabaseDriverV1::new();
        let ch = ds.connection_new();
        let sh = ds.statement_new(ch).unwrap();
        let err = ds
            .statement_set_option(sh, "host".into(), Setting::String("h".into()))
            .await
            .unwrap_err();
        assert!(
            err.to_string().contains("not statement-scoped"),
            "unexpected: {err}"
        );
        ds.statement_release(sh).unwrap();
        ds.connection_release(ch).unwrap();
    }

    #[test]
    fn describe_skipped_prepare_result_reports_no_columns_or_binds() {
        let mut result =
            describe_skipped_prepare_result("ALTER SESSION SET QUERY_TAG = 'x'".into());

        assert_eq!(result.number_of_binds, 0);
        assert!(result.columns.is_empty());
        assert!(result.binds.is_empty());
        assert!(!result.array_bind_supported);
        assert_eq!(result.sql_state, None);
        assert_eq!(result.query_id, "");
        assert_eq!(result.stream.schema().fields().len(), 0);
        assert!(result.stream.next().is_none());
    }

    fn query_failed_with_code(code: i32) -> ApiError {
        ApiError::Query {
            source: Box::new(crate::rest::snowflake::RestError::QueryFailed {
                message: "Statement provided can not be prepared".to_owned(),
                code: Some(code),
                sql_state: None,
                ids: crate::rest::snowflake::QueryIds::default(),
                location: snafu::location!(),
                query_context: None,
            }),
            location: snafu::location!(),
        }
    }

    fn query_backend_with_code(code: i32) -> ApiError {
        ApiError::Query {
            source: Box::new(crate::rest::snowflake::RestError::Backend {
                source: crate::xp_backend::XpHostError::new(code, "backend error"),
                location: snafu::location!(),
            }),
            location: snafu::location!(),
        }
    }

    /// `7` is the code GS puts on the wire for "Statement provided can not be
    /// prepared"; spelling it as a literal here rather than reusing the constant
    /// on both sides keeps the test honest about the value the deferral keys on.
    #[test]
    fn describe_error_code_seven_skips_prepare_and_keeps_the_query() {
        let query = "ALTER SESSION SET WEEK_START = 1";
        let result =
            match prepare_result_for_describe_error(query_failed_with_code(7), query.into()) {
                Ok(result) => result,
                Err(e) => panic!("code 7 should skip describe: {e}"),
            };

        assert_eq!(result.query, query);
        assert_eq!(result.number_of_binds, 0);
        assert!(result.columns.is_empty());
        assert!(!result.array_bind_supported);
    }

    #[test]
    fn describe_error_backend_code_seven_skips_prepare() {
        let result =
            match prepare_result_for_describe_error(query_backend_with_code(7), "COMMIT".into()) {
                Ok(result) => result,
                Err(e) => panic!("backend code 7 should skip describe: {e}"),
            };

        assert_eq!(result.query, "COMMIT");
        assert_eq!(result.number_of_binds, 0);
    }

    #[test]
    fn describe_error_other_query_code_propagates() {
        match prepare_result_for_describe_error(query_failed_with_code(1003), "SELECT 1".into()) {
            Ok(_) => panic!("unrelated GS codes must not skip describe"),
            Err(err) => assert_eq!(err.vendor_code(), Some(1003)),
        }
    }

    #[test]
    fn describe_error_without_vendor_code_propagates() {
        let err = ApiError::InvalidArgument {
            argument: "Statement handle not found".to_string(),
            location: snafu::location!(),
        };

        assert!(
            prepare_result_for_describe_error(err, "SELECT 1".into()).is_err(),
            "errors without a GS code must not skip describe",
        );
    }

    #[test]
    fn is_file_transfer_detects_put_statements() {
        assert!(is_file_transfer("PUT file://local @stage"));
        assert!(is_file_transfer("put file://local @stage"));
        assert!(is_file_transfer("Put file://local @stage"));
    }

    #[test]
    fn is_file_transfer_detects_get_statements() {
        assert!(is_file_transfer("GET @stage file://local"));
        assert!(is_file_transfer("get @stage file://local"));
        assert!(is_file_transfer("Get @stage file://local"));
    }

    #[test]
    fn is_file_transfer_handles_whitespace_after_command() {
        // Space
        assert!(is_file_transfer("PUT file://local"));
        // Tab
        assert!(is_file_transfer("PUT\tfile://local"));
        // Newline
        assert!(is_file_transfer("PUT\nfile://local"));
        assert!(is_file_transfer("GET\n@stage"));
    }

    #[test]
    fn is_file_transfer_handles_comment_after_command() {
        // Block comment immediately after PUT/GET
        assert!(is_file_transfer("PUT/* comment */file://local"));
        assert!(is_file_transfer("GET/**/file://local"));
        // Line comment immediately after PUT/GET
        assert!(is_file_transfer("PUT-- comment\nfile://local"));
        assert!(is_file_transfer("GET--\n@stage"));
    }

    #[test]
    fn is_file_transfer_handles_leading_whitespace() {
        assert!(is_file_transfer("  PUT file://local @stage"));
        assert!(is_file_transfer("\t\nGET @stage file://local"));
    }

    #[test]
    fn is_file_transfer_handles_line_comments() {
        assert!(is_file_transfer("-- comment\nPUT file://local @stage"));
        assert!(is_file_transfer(
            "-- line1\n-- line2\nGET @stage file://local"
        ));
        assert!(is_file_transfer("  -- indented comment\nPUT file://local"));
    }

    #[test]
    fn is_file_transfer_handles_block_comments() {
        assert!(is_file_transfer("/* comment */PUT file://local @stage"));
        assert!(is_file_transfer("/* comment */ PUT file://local @stage"));
        assert!(is_file_transfer(
            "/* c1 */ /* c2 */ GET @stage file://local"
        ));
        assert!(is_file_transfer("/*\nmultiline\n*/PUT file://local"));
    }

    #[test]
    fn is_file_transfer_handles_mixed_comments() {
        assert!(is_file_transfer("-- line\n/* block */PUT file://local"));
        assert!(is_file_transfer("/* block */-- line\nGET @stage"));
        assert!(is_file_transfer(
            "  /* block */ -- line\n  PUT file://local"
        ));
    }

    #[test]
    fn is_file_transfer_rejects_comment_only() {
        assert!(!is_file_transfer("-- just a comment"));
        assert!(!is_file_transfer("/* unterminated comment"));
        assert!(!is_file_transfer("-- comment\n-- another"));
    }

    #[test]
    fn is_file_transfer_rejects_bare_commands() {
        // PUT or GET alone is not a valid command
        assert!(!is_file_transfer("PUT"));
        assert!(!is_file_transfer("GET"));
        assert!(!is_file_transfer("put"));
        assert!(!is_file_transfer("get"));
    }

    #[test]
    fn is_file_transfer_rejects_non_blocking_statements() {
        assert!(!is_file_transfer("SELECT * FROM table"));
        assert!(!is_file_transfer("INSERT INTO table VALUES (1)"));
        assert!(!is_file_transfer("UPDATE table SET x = 1"));
        assert!(!is_file_transfer("DELETE FROM table"));
        assert!(!is_file_transfer("CREATE TABLE t (id INT)"));
    }

    #[test]
    fn is_file_transfer_rejects_similar_prefixes() {
        // Should not match words that start with PUT/GET but aren't commands
        assert!(!is_file_transfer("PUTTING"));
        assert!(!is_file_transfer("GETTING"));
        assert!(!is_file_transfer("PUTTER"));
        assert!(!is_file_transfer("GETAWAY"));
    }

    #[test]
    fn is_file_transfer_handles_edge_cases() {
        assert!(!is_file_transfer(""));
        assert!(!is_file_transfer("   "));
        assert!(!is_file_transfer("PU"));
        assert!(!is_file_transfer("GE"));
        assert!(!is_file_transfer("P"));
    }

    #[test]
    fn test_parse_json_bindings() {
        // Test simple bindings
        let json =
            r#"{"1": {"type": "FIXED", "value": "123"}, "2": {"type": "TEXT", "value": "hello"}}"#;

        // Create a pointer to the JSON bytes (simulating Python's no-copy scheme)
        let json_bytes = json.as_bytes();
        let ptr = json_bytes.as_ptr();

        let data_ptr = DataPtr::new(ptr, json.len() as i64);

        let raw = parse_json_bindings(&data_ptr).unwrap();
        let params: serde_json::Value = serde_json::from_str(raw.get()).unwrap();

        // Verify it's a JSON object with 2 keys
        assert!(params.is_object());
        let obj = params.as_object().unwrap();
        assert_eq!(obj.len(), 2);

        // Verify parameter 1
        let param1 = obj.get("1").unwrap();
        assert_eq!(param1["type"], "FIXED");
        assert_eq!(param1["value"], "123");

        // Verify parameter 2
        let param2 = obj.get("2").unwrap();
        assert_eq!(param2["type"], "TEXT");
        assert_eq!(param2["value"], "hello");
    }

    #[test]
    fn test_parse_json_bindings_with_array() {
        // Test array bindings (multi-row)
        let json = r#"{"1": {"type": "FIXED", "value": ["1", "2", "3"]}, "2": {"type": "TEXT", "value": ["a", "b", "c"]}}"#;

        // Create a pointer to the JSON bytes (simulating Python's no-copy scheme)
        let json_bytes = json.as_bytes();
        let ptr = json_bytes.as_ptr();

        let data_ptr = DataPtr::new(ptr, json.len() as i64);

        let raw = parse_json_bindings(&data_ptr).unwrap();
        let params: serde_json::Value = serde_json::from_str(raw.get()).unwrap();

        // Verify it's a JSON object with 2 keys
        assert!(params.is_object());
        let obj = params.as_object().unwrap();
        assert_eq!(obj.len(), 2);

        // Verify parameter 1
        let param1 = obj.get("1").unwrap();
        assert_eq!(param1["type"], "FIXED");
        assert!(param1["value"].is_array());

        // Verify parameter 2
        let param2 = obj.get("2").unwrap();
        assert_eq!(param2["type"], "TEXT");
        assert!(param2["value"].is_array());
    }

    // ---------------------------------------------------------------
    // parse_json_bindings: error cases
    // ---------------------------------------------------------------

    // Note: These tests are removed as pointer validation is now handled at construction time
    // by the caller (language wrapper), not in parse_json_bindings

    #[test]
    fn test_parse_json_bindings_rejects_invalid_utf8() {
        // Create a byte buffer with invalid UTF-8 (0xFF is never valid in UTF-8).
        // With validation, this should be rejected early.
        let bad_bytes: Vec<u8> = vec![0xFF, 0xFE, 0x7B, 0x7D]; // invalid followed by "{}"
        let ptr = bad_bytes.as_ptr();

        let data_ptr = DataPtr::new(ptr, bad_bytes.len() as i64);

        let result = parse_json_bindings(&data_ptr);
        assert!(result.is_err());
        let err_msg = format!("{}", result.unwrap_err());
        assert!(
            err_msg.contains("not valid UTF-8"),
            "Expected UTF-8 validation error, got: {err_msg}"
        );
    }

    #[test]
    fn test_parse_json_bindings_rejects_invalid_json() {
        // Valid UTF-8 but not valid JSON.
        // With validation, this should be rejected early.
        let bad_json = "{ this is not json }";
        let json_bytes = bad_json.as_bytes();
        let ptr = json_bytes.as_ptr();

        let data_ptr = DataPtr::new(ptr, bad_json.len() as i64);

        let result = parse_json_bindings(&data_ptr);
        assert!(result.is_err());
        let err_msg = format!("{}", result.unwrap_err());
        assert!(
            err_msg.contains("not valid JSON"),
            "Expected JSON validation error, got: {err_msg}"
        );
    }

    #[test]
    fn test_parse_json_bindings_rejects_truncated_json() {
        // JSON that starts valid but is cut short.
        // With validation, this should be rejected early.
        let truncated = r#"{"1": {"type": "FIXED""#;
        let json_bytes = truncated.as_bytes();
        let ptr = json_bytes.as_ptr();

        let data_ptr = DataPtr::new(ptr, truncated.len() as i64);

        let result = parse_json_bindings(&data_ptr);
        assert!(result.is_err());
        let err_msg = format!("{}", result.unwrap_err());
        assert!(
            err_msg.contains("not valid JSON"),
            "Expected JSON validation error, got: {err_msg}"
        );
    }

    // ---------------------------------------------------------------
    // parse_json_bindings: zero-copy verification
    // ---------------------------------------------------------------

    #[test]
    fn test_parse_json_bindings_zero_copy() {
        let json = r#"{"1": {"type": "TEXT", "value": "abc"}}"#;
        let json_bytes = json.as_bytes();
        let ptr = json_bytes.as_ptr();

        let data_ptr = DataPtr::new(ptr, json.len() as i64);

        let result = parse_json_bindings(&data_ptr).unwrap();

        // Verify the returned reference points into the original buffer (zero-copy)
        let raw_ptr = result.get().as_ptr() as usize;
        let original_start = json_bytes.as_ptr() as usize;
        let original_end = original_start + json_bytes.len();
        assert!(
            raw_ptr >= original_start && raw_ptr < original_end,
            "Zero-copy: RawValue should point into original buffer"
        );

        // Verify the content is correct
        let params: serde_json::Value = serde_json::from_str(result.get()).unwrap();
        assert_eq!(params["1"]["type"], "TEXT");
        assert_eq!(params["1"]["value"], "abc");
    }

    // ---------------------------------------------------------------
    // parse_json_bindings: additional happy-path cases
    // ---------------------------------------------------------------

    #[test]
    fn test_parse_json_bindings_single_parameter() {
        let json = r#"{"1": {"type": "FIXED", "value": "42"}}"#;
        let json_bytes = json.as_bytes();
        let ptr = json_bytes.as_ptr();

        let data_ptr = DataPtr::new(ptr, json.len() as i64);

        let result = parse_json_bindings(&data_ptr).unwrap();
        let params: serde_json::Value = serde_json::from_str(result.get()).unwrap();

        let obj = params.as_object().unwrap();
        assert_eq!(obj.len(), 1);
        assert_eq!(obj["1"]["type"], "FIXED");
        assert_eq!(obj["1"]["value"], "42");
    }

    #[test]
    fn test_parse_json_bindings_with_null_values() {
        let json = r#"{"1": {"type": "TEXT", "value": null}}"#;
        let json_bytes = json.as_bytes();
        let ptr = json_bytes.as_ptr();

        let data_ptr = DataPtr::new(ptr, json.len() as i64);

        let result = parse_json_bindings(&data_ptr).unwrap();
        let params: serde_json::Value = serde_json::from_str(result.get()).unwrap();
        assert!(params["1"]["value"].is_null());
    }

    #[test]
    fn test_parse_json_bindings_with_unicode_values() {
        let json = r#"{"1": {"type": "TEXT", "value": "日本語テスト 🎉"}}"#;
        let json_bytes = json.as_bytes();
        let ptr = json_bytes.as_ptr();

        let data_ptr = DataPtr::new(ptr, json.len() as i64);

        let result = parse_json_bindings(&data_ptr).unwrap();
        let params: serde_json::Value = serde_json::from_str(result.get()).unwrap();
        assert_eq!(params["1"]["value"], "日本語テスト 🎉");
    }

    #[test]
    fn test_parse_json_bindings_with_special_characters() {
        let json = r#"{"1": {"type": "TEXT", "value": "line1\nline2\ttab\"quote"}}"#;
        let json_bytes = json.as_bytes();
        let ptr = json_bytes.as_ptr();

        let data_ptr = DataPtr::new(ptr, json.len() as i64);

        let result = parse_json_bindings(&data_ptr).unwrap();
        let params: serde_json::Value = serde_json::from_str(result.get()).unwrap();
        assert!(params["1"]["value"].is_string());
    }

    #[test]
    fn test_parse_json_bindings_empty_object() {
        // An empty JSON object is valid -- zero bindings
        let json = r#"{}"#;
        let json_bytes = json.as_bytes();
        let ptr = json_bytes.as_ptr();

        let data_ptr = DataPtr::new(ptr, json.len() as i64);

        let result = parse_json_bindings(&data_ptr).unwrap();
        let params: serde_json::Value = serde_json::from_str(result.get()).unwrap();
        assert!(params.is_object());
        assert_eq!(params.as_object().unwrap().len(), 0);
    }

    #[test]
    fn test_parse_json_bindings_many_parameters() {
        // Build a JSON object with 20 parameters
        let mut entries: Vec<String> = Vec::new();
        for i in 1..=20 {
            entries.push(format!(r#""{i}": {{"type": "FIXED", "value": "{i}"}}"#));
        }
        let json = format!("{{{}}}", entries.join(", "));

        let json_bytes = json.as_bytes();
        let ptr = json_bytes.as_ptr();

        let data_ptr = DataPtr::new(ptr, json.len() as i64);

        let result = parse_json_bindings(&data_ptr).unwrap();
        let params: serde_json::Value = serde_json::from_str(result.get()).unwrap();
        assert_eq!(params.as_object().unwrap().len(), 20);
    }

    // ---------------------------------------------------------------
    // Request serialization round-trip
    // ---------------------------------------------------------------

    #[test]
    fn test_request_serialization_with_bindings() {
        let json = r#"{"1":{"type":"FIXED","value":"7"}}"#;
        let raw: &RawValue = serde_json::from_str(json).unwrap();

        let request = query_request::Request {
            sql_text: "SELECT ?".to_string(),
            async_exec: false,
            sequence_id: 1,
            query_submission_time: 0,
            is_internal: false,
            describe_only: None,
            parameters: None,
            bindings: Some(raw),
            bind_stage: None,
            query_context: query_request::QueryContext { entries: None },
        };

        let serialized = serde_json::to_string(&request).unwrap();

        // The bindings JSON should appear verbatim in the serialized output
        assert!(
            serialized.contains(json),
            "Serialized request must contain the raw JSON verbatim.\nSerialized: {serialized}"
        );
    }

    #[test]
    fn test_request_serialization_with_owned_bindings() {
        // Simulate the Arrow path: Box<RawValue> (owned, passed by reference)
        let json = r#"{"1":{"type":"TEXT","value":"test"}}"#;
        let raw = RawValue::from_string(json.to_string()).unwrap();

        let request = query_request::Request {
            sql_text: "SELECT ?".to_string(),
            async_exec: false,
            sequence_id: 1,
            query_submission_time: 0,
            is_internal: false,
            describe_only: None,
            parameters: None,
            bindings: Some(&*raw),
            bind_stage: None,
            query_context: query_request::QueryContext { entries: None },
        };

        let serialized = serde_json::to_string(&request).unwrap();
        assert!(
            serialized.contains(json),
            "Serialized request must contain the raw JSON verbatim.\nSerialized: {serialized}"
        );
    }

    #[test]
    fn test_request_serialization_without_bindings() {
        // When bindings is None, the "bindings" key should be omitted entirely
        let request = query_request::Request {
            sql_text: "SELECT 1".to_string(),
            async_exec: false,
            sequence_id: 1,
            query_submission_time: 0,
            is_internal: false,
            describe_only: None,
            parameters: None,
            bindings: None,
            bind_stage: None,
            query_context: query_request::QueryContext { entries: None },
        };

        let serialized = serde_json::to_string(&request).unwrap();
        assert!(
            !serialized.contains("bindings"),
            "None bindings should be omitted from serialized output.\nSerialized: {serialized}"
        );
    }

    #[test]
    fn test_request_serialization_with_bind_stage_emits_bindstage_field() {
        // When the CSV stage uploader has written a path into
        // `QueryInput::bind_stage`, the serialized request must carry
        // the `bindStage` field.
        let request = query_request::Request {
            sql_text: "INSERT INTO t VALUES (?, ?)".to_string(),
            async_exec: false,
            sequence_id: 1,
            query_submission_time: 0,
            is_internal: false,
            describe_only: None,
            parameters: None,
            bindings: None,
            bind_stage: Some("@SYSTEM$BIND/abc-123".to_string()),
            query_context: query_request::QueryContext { entries: None },
        };

        let serialized = serde_json::to_string(&request).unwrap();
        assert!(
            serialized.contains(r#""bindStage":"@SYSTEM$BIND/abc-123""#),
            "serialized request must carry bindStage:\n{serialized}"
        );
        assert!(
            !serialized.contains(r#""bindings""#),
            "bindings must be omitted when bind_stage is set:\n{serialized}"
        );
    }

    #[test]
    fn test_request_serialization_without_bind_stage_omits_bindstage_field() {
        // Symmetric to the previous test: the inline-JSON path must not
        // leak `bindStage` onto the wire. `skip_serializing_if` on the
        // field is what enforces this; the test is a regression guard.
        let request = query_request::Request {
            sql_text: "SELECT 1".to_string(),
            async_exec: false,
            sequence_id: 1,
            query_submission_time: 0,
            is_internal: false,
            describe_only: None,
            parameters: None,
            bindings: None,
            bind_stage: None,
            query_context: query_request::QueryContext { entries: None },
        };

        let serialized = serde_json::to_string(&request).unwrap();
        assert!(
            !serialized.contains("bindStage"),
            "bindStage must be omitted when None:\n{serialized}"
        );
    }

    #[test]
    fn inject_timestamp_input_format_auto_allocates_map_when_none() {
        // The inline-bindings path keeps `query_parameters: None` when
        // no other server-side parameter is needed. The CSV path must
        // therefore be able to lazily allocate the map.
        let mut params = None;
        inject_timestamp_input_format_auto(&mut params);
        let map = params.expect("map must be allocated");
        assert_eq!(
            map.get("TIMESTAMP_INPUT_FORMAT"),
            Some(&serde_json::Value::String("AUTO".to_string()))
        );
        assert_eq!(map.len(), 1, "no other keys should be added");
    }

    #[test]
    fn inject_timestamp_input_format_auto_preserves_other_keys() {
        // Pre-existing entries (e.g. MULTI_STATEMENT_COUNT,
        // STATEMENT_TIMEOUT_IN_SECONDS) must survive the injection.
        let mut params = Some({
            let mut m = HashMap::new();
            m.insert(
                "MULTI_STATEMENT_COUNT".to_string(),
                serde_json::Value::Number(3.into()),
            );
            m
        });
        inject_timestamp_input_format_auto(&mut params);
        let map = params.unwrap();
        assert_eq!(map.len(), 2);
        assert_eq!(
            map.get("TIMESTAMP_INPUT_FORMAT"),
            Some(&serde_json::Value::String("AUTO".to_string()))
        );
        assert_eq!(
            map.get("MULTI_STATEMENT_COUNT"),
            Some(&serde_json::Value::Number(3.into()))
        );
    }

    #[test]
    fn inject_timestamp_input_format_auto_overrides_existing_value() {
        // If the user has set their own
        // TIMESTAMP_INPUT_FORMAT in session params and *also* requested
        // stage binding, the stage path wins for that query so the
        // server can parse staged timestamps. A user who needs a
        // specific session-level format must `ALTER SESSION SET` after
        // the binding completes.
        let mut params = Some({
            let mut m = HashMap::new();
            m.insert(
                "TIMESTAMP_INPUT_FORMAT".to_string(),
                serde_json::Value::String("YYYY-MM-DD HH:MI:SS".to_string()),
            );
            m
        });
        inject_timestamp_input_format_auto(&mut params);
        assert_eq!(
            params.unwrap().get("TIMESTAMP_INPUT_FORMAT"),
            Some(&serde_json::Value::String("AUTO".to_string()))
        );
    }

    fn deserialize_query_response(json: &str) -> Data {
        serde_json::from_str(json).expect("test JSON must be valid query response Data")
    }

    fn rows_affected_of(data: &Data) -> Option<i64> {
        // Default (Python) flavor: exercises the non-COPY paths shared by every
        // wrapper. COPY's JDBC-specific rows_loaded summation is covered by the
        // flavor-keyed tests in result_set.rs.
        result_set::calculate_rows_affected(
            data,
            data.statement_type_id,
            &super::super::global_state::PutGetResultsetFlavor::default(),
        )
    }

    #[test]
    fn calculate_rows_affected_sums_dml_columns() {
        let data = deserialize_query_response(
            r#"{
                "statementTypeId": 12544,
                "rowset": [["10", "3"]],
                "rowtype": [
                    {"name": "number of rows inserted", "type": "FIXED", "nullable": false, "scale": 0, "precision": 10},
                    {"name": "number of rows updated", "type": "FIXED", "nullable": false, "scale": 0, "precision": 10}
                ]
            }"#,
        );
        assert_eq!(rows_affected_of(&data), Some(13));
    }

    #[test]
    fn calculate_rows_affected_skips_null_cells() {
        let data = deserialize_query_response(
            r#"{
                "statementTypeId": 12544,
                "rowset": [["5", null]],
                "rowtype": [
                    {"name": "number of rows inserted", "type": "FIXED", "nullable": false, "scale": 0, "precision": 10},
                    {"name": "number of rows deleted", "type": "FIXED", "nullable": true, "scale": 0, "precision": 10}
                ]
            }"#,
        );
        assert_eq!(rows_affected_of(&data), Some(5));
    }

    #[test]
    fn calculate_rows_affected_all_null_cells() {
        let data = deserialize_query_response(
            r#"{
                "statementTypeId": 12544,
                "rowset": [[null]],
                "rowtype": [
                    {"name": "number of rows inserted", "type": "FIXED", "nullable": true, "scale": 0, "precision": 10}
                ]
            }"#,
        );
        assert_eq!(rows_affected_of(&data), Some(0));
    }

    #[test]
    fn calculate_rows_affected_select_uses_total() {
        let data = deserialize_query_response(
            r#"{
                "statementTypeId": 4096,
                "total": 42
            }"#,
        );
        assert_eq!(rows_affected_of(&data), Some(42));
    }

    #[test]
    fn calculate_rows_affected_ddl_is_none_not_total() {
        // DDL (0x6000) is a no-result statement. Snowflake returns total: 1 as a
        // generic success marker; we must report None rather than a misleading 1.
        let data = deserialize_query_response(
            r#"{
                "statementTypeId": 24576,
                "total": 1
            }"#,
        );
        assert_eq!(rows_affected_of(&data), None);
    }

    #[test]
    fn calculate_rows_affected_unknown_type_is_none() {
        // No statementTypeId -> unknown -> no-result -> None (not data.total).
        let data = deserialize_query_response(
            r#"{
                "total": 1
            }"#,
        );
        assert_eq!(rows_affected_of(&data), None);
    }

    #[test]
    fn calculate_rows_affected_file_transfer_fallback_uses_total() {
        use super::super::global_state::WrapperPresets;
        use crate::query_types::statement_type::QueryType;

        // PUT/GET responses can omit statementTypeId. Exercise the full wiring:
        // response_to_descriptor must derive the effective type from
        // command=UPLOAD via effective_statement_type_id, then rows_affected must
        // use that same type (Cursor -> total), not fall back to None.
        let upload = deserialize_query_response(
            r#"{
                "command": "UPLOAD",
                "total": 3
            }"#,
        );
        let descriptor = result_set::response_to_descriptor(&upload, &WrapperPresets::default());
        assert_eq!(
            descriptor.statement_type_id,
            Some(QueryType::PUT_FILES.raw())
        );
        assert_eq!(descriptor.rows_affected, Some(3));
    }

    #[test]
    fn extract_query_returns_sql_when_set() {
        let conn = Arc::new(Mutex::new(Connection::new()));
        let mut stmt = Statement::new(conn);
        stmt.query = Some("SELECT 1".to_string());

        let result = extract_query(&stmt).unwrap();
        assert_eq!(result, "SELECT 1");
    }

    #[test]
    fn extract_query_errors_when_no_query() {
        let conn = Arc::new(Mutex::new(Connection::new()));
        let stmt = Statement::new(conn);

        let err = extract_query(&stmt).unwrap_err();
        assert!(
            err.to_string().contains("Query not found"),
            "unexpected: {err}"
        );
    }

    #[derive(Default)]
    struct TelemetryIdCaptureLayer {
        captured: std::sync::Arc<std::sync::Mutex<Vec<(String, u64)>>>,
    }

    impl<S: tracing::Subscriber> tracing_subscriber::Layer<S> for TelemetryIdCaptureLayer {
        fn on_new_span(
            &self,
            attrs: &tracing::span::Attributes<'_>,
            _id: &tracing::Id,
            _ctx: tracing_subscriber::layer::Context<'_, S>,
        ) {
            struct Visitor(Option<u64>);
            impl tracing::field::Visit for Visitor {
                fn record_debug(
                    &mut self,
                    _field: &tracing::field::Field,
                    _value: &dyn std::fmt::Debug,
                ) {
                }
                fn record_u64(&mut self, field: &tracing::field::Field, value: u64) {
                    if field.name() == crate::telemetry::TELEMETRY_ID_FIELD {
                        self.0 = Some(value);
                    }
                }
            }
            let mut visitor = Visitor(None);
            attrs.record(&mut visitor);
            if let Some(telemetry_id) = visitor.0 {
                self.captured
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .push((attrs.metadata().name().to_string(), telemetry_id));
            }
        }
    }

    #[tokio::test]
    async fn statement_execute_async_span_carries_telemetry_id() {
        use tracing_subscriber::layer::SubscriberExt;

        let layer = TelemetryIdCaptureLayer::default();
        let captured = layer.captured.clone();
        let subscriber = tracing_subscriber::registry().with(layer);
        let _guard = tracing::subscriber::set_default(subscriber);

        let ds = DatabaseDriverV1::new();
        let ch = ds.connection_new();
        ds.connections
            .get_obj(ch)
            .unwrap()
            .lock()
            .await
            .telemetry_id = Some(4242);
        let sh = ds.statement_new(ch).unwrap();
        ds.statements.get_obj(sh).unwrap().lock().await.query = Some("SELECT 1".to_string());

        let _ = ds.statement_execute_async(None, sh, None, None, None).await;

        assert_eq!(
            captured
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .as_slice(),
            &[("statement_execute_async".to_string(), 4242)]
        );

        ds.statement_release(sh).unwrap();
        ds.connection_release(ch).unwrap();
    }

    struct DescribeBackend {
        response: &'static str,
    }

    #[async_trait::async_trait]
    impl crate::xp_backend::XpHost for DescribeBackend {
        async fn authenticate(
            &self,
            _params: &crate::config::rest_parameters::LoginParameters,
            _session_parameters: Option<&HashMap<String, String>>,
        ) -> crate::xp_backend::XpHostResult<crate::rest::snowflake::LoginResult> {
            unimplemented!()
        }

        async fn execute_query(
            &self,
            _input: &crate::rest::snowflake::QueryInput<'_>,
            _params: &crate::config::rest_parameters::QueryParameters,
            _options: crate::xp_backend::XpHostQueryOptions,
        ) -> crate::xp_backend::XpHostResult<crate::rest::snowflake::query_response::Response>
        {
            Ok(serde_json::from_str(self.response).expect("fixture must be a query response"))
        }

        async fn get_query_status(
            &self,
            _query_id: &str,
        ) -> crate::xp_backend::XpHostResult<String> {
            unimplemented!()
        }

        async fn get_query_result(
            &self,
            _query_id: &str,
        ) -> crate::xp_backend::XpHostResult<crate::rest::snowflake::query_response::Response>
        {
            unimplemented!()
        }

        async fn cancel_query(
            &self,
            _target: crate::xp_backend::BackendCancelTarget<'_>,
        ) -> crate::xp_backend::XpHostResult<crate::xp_backend::BackendCancelOutcome> {
            unimplemented!()
        }

        async fn get_session_parameters(
            &self,
        ) -> crate::xp_backend::XpHostResult<HashMap<String, String>> {
            unimplemented!()
        }
    }

    async fn prepare_with_response(
        response: &'static str,
    ) -> (DatabaseDriverV1, Result<PrepareResult, ApiError>) {
        let backend = Arc::new(DescribeBackend { response });
        let (driver, conn) = super::super::xp_stage_test_support::xp_stage_driver(
            super::super::global_state::WrapperPresets::python(),
            backend,
        );
        let tokens = crate::rest::snowflake::SessionTokens {
            session_token: "session-token".into(),
            master_token: crate::sensitive::SensitiveString::from(""),
            session_id: None,
            session_expires_at: None,
            master_expires_at: None,
            master_validity: None,
        };
        let conn_arc = driver.connections.get_obj(conn).expect("connection");
        *conn_arc.lock().await.tokens.write().await = Some(tokens);
        let stmt = driver.statement_new(conn).expect("statement handle");
        driver
            .statement_set_sql_query(stmt, "SELECT ID FROM T".to_string())
            .await
            .expect("statement SQL");
        let result = driver.statement_prepare(None, stmt, None).await;
        (driver, result)
    }

    #[tokio::test]
    async fn prepare_releases_its_result_set_after_building_the_stream() {
        let (driver, result) = prepare_with_response(
            r#"{
                "data": {
                    "queryId": "01b2c3d4-0000-0000-0000-000000000001",
                    "queryResultFormat": "json",
                    "rowset": [],
                    "rowtype": [
                        {"name": "ID", "type": "FIXED", "nullable": false, "precision": 38, "scale": 0}
                    ]
                },
                "success": true
            }"#,
        )
        .await;

        let prepared = result.expect("prepare should succeed for a JSON describe response");
        assert_eq!(prepared.query_id, "01b2c3d4-0000-0000-0000-000000000001");
        let schema = prepared.stream.schema();
        assert_eq!(schema.fields().len(), 1);
        assert_eq!(schema.field(0).name(), "ID");
        assert_eq!(
            schema
                .field(0)
                .metadata()
                .get("nullable")
                .map(String::as_str),
            Some("false")
        );
        assert_eq!(driver.results.drain_matching(|_| true).len(), 0);
    }

    #[tokio::test]
    async fn prepare_releases_its_result_set_when_the_stream_build_fails() {
        let (driver, result) = prepare_with_response(
            r#"{
                "data": {
                    "queryId": "01b2c3d4-0000-0000-0000-000000000002",
                    "queryResultFormat": "arrow",
                    "rowsetBase64": "not valid base64",
                    "rowtype": [
                        {"name": "ID", "type": "FIXED", "nullable": false, "precision": 38, "scale": 0}
                    ]
                },
                "success": true
            }"#,
        )
        .await;

        assert!(
            matches!(result, Err(ApiError::QueryResponseProcess { .. })),
            "malformed Arrow data must fail stream construction, got {:?}",
            result.err()
        );
        assert_eq!(driver.results.drain_matching(|_| true).len(), 0);
    }
}
