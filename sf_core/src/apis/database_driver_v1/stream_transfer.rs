//! Connection-level streaming file transfer handlers.
//!
//! Backs the chunked `ConnectionUploadStream{Begin,Chunk,Finish,Abort}` and
//! `ConnectionDownloadStream{Begin,Chunk,Close}` RPCs (JDBC `uploadStream` /
//! `downloadStream`, Python `file_stream`).
//!
//! Upload contract: the caller's bytes arrive via `ConnectionUploadStreamChunk`
//! and the core reassembles them into a re-readable [`file_manager::ByteSource`]
//! — in memory, or spooled to a temp file past [`file_manager::SpooledBuffer`]'s
//! threshold — then runs the PUT through the normal file-transfer path
//! (`build_and_upload_stream` → `upload_prepared_source`). Deliberate
//! store-and-forward tradeoff: the whole payload lands on local disk before
//! upload starts (no incremental progress, and needs disk headroom roughly
//! equal to the payload size past the spool threshold), in exchange for
//! digest/retry/CSE/auto-compress/multipart for free by reusing the file-path
//! PUT pipeline — matching JDBC's `FileBackedOutputStream` reference.
//! Genuinely-streaming multipart upload is a possible future follow-up, not
//! implemented here. The caller shapes the SQL (AUTO_COMPRESS, OVERWRITE,
//! etc.); we only require it to start with PUT.
//!
//! Chunked RPCs only round-trip to GS in `connection_upload_stream_finish`:
//! `begin` validates the SQL and opens a session, `chunk` appends to that
//! session's `SpooledBuffer` — bounding wrapper memory to ~one chunk.
//!
//! Session lifetime & cleanup: an `UploadStreamSession` is freed by
//! `connection_upload_stream_finish`/`_abort`; a download session by
//! `download_stream_close`. `reap_connection_streams` also frees both kinds
//! on `connection_close` and `connection_release`, dropping an upload's temp
//! file and aborting a download's tasks. A session abandoned on a connection
//! that stays open leaks until that connection is closed or released; see
//! `TODO(SNOW-3704961)` in `connection::cleanup_connection`.
//!
//! Download contract (chunked, `download_stream_{begin,chunk,close}`):
//! `download_stream_begin` opens a zero-disk streaming GET against cloud
//! storage (S3/GCS/Azure, dispatched on the stage's `location_type` via
//! `open_download_stream_for_stage`); `download_stream_chunk` drains its
//! plaintext channel on demand, capped at `DOWNLOAD_STREAM_MAX_CHUNK_LEN` per
//! call so only a few chunks are ever buffered. A `download_stream_chunk`
//! call dropped while it holds the session ends the stream, because the bytes
//! it had taken are lost.
//!
//! Integrity tradeoff vs. whole-file: plaintext reaches the channel as each
//! chunk decrypts, before the end-of-stream digest check
//! (`decrypt_ciphertext_to_writer`) confirms nothing was tampered with. A
//! caller consuming chunks as they arrive may already have used bad bytes by
//! the time a mismatch fails the final `download_stream_chunk` call. Callers
//! needing "no output on tamper" should use the whole-file download instead.
//! A mid-body transport failure is likewise terminal — no retry, no
//! Range-resume, same tradeoff across S3/GCS/Azure.
//!
//! Both handlers reuse the connection-context + GS-execute helpers from
//! `statement.rs` so the retry/refresh plumbing lives in one place.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use bytes::Bytes;
use snafu::{IntoError, OptionExt, ResultExt};
use tokio::sync::Mutex;
use tracing::Instrument;

use super::connection::Connection;
use super::error::*;
use super::global_state::{DatabaseDriverV1, PutGetResultsetFlavor};
use super::query::{
    StageInfoRefreshContext, ambiguous_remote_file, build_and_upload_stream,
    open_download_stream_via_xp_backend, remote_file_not_found, stream_stage_info_refresher,
};
use super::query_submit::{
    AbortReport, QueryTransport, SubmitDeadline, query_context, run_reporting_abort, submit_query,
    update_caches,
};
use super::result_set::{ResultSetInfo, resolve_reader_ctx, response_to_descriptor};
use super::stage_transfer::{StageTransferOptions, XpStreamUpload, xp_download_stream_source};
use super::statement::skip_leading_whitespace_and_comments;
use crate::apis::operation_ctx::OperationCtx;
use crate::file_manager::{self, ByteSource, SPOOL_MEM_THRESHOLD, SpooledBuffer};
use crate::governor::TransferOp;
use crate::handle_manager::Handle;
use crate::rest::snowflake::{QueryExecutionMode, QueryInput, RestError, query_response};

/// Rejection message shared by `run_put_stream_via_gs` and
/// `connection_upload_stream_begin`'s PUT-SQL validation, so both stay in sync.
const UPLOAD_STREAM_REQUIRES_PUT_SQL: &str =
    "Upload stream requires a PUT SQL statement (SQL does not begin with PUT)";

/// Hard cap on bytes returned per `download_stream_chunk` call, regardless of
/// the caller's `max_len` — an oversized `max_len` can't defeat the
/// bounded-memory guarantee. See the proto doc on
/// `ConnectionDownloadStreamChunkRequest`.
const DOWNLOAD_STREAM_MAX_CHUNK_LEN: usize = 8 * 1024 * 1024;

/// Where a chunked upload goes: a PUT run through GS, or an upload through the
/// XP backend (see `stage_upload`).
pub(super) enum UploadStreamTarget {
    Sql {
        sql: String,
        query_tag: Option<String>,
    },
    Xp(XpStreamUpload),
}

/// A pending chunked upload: its target plus bytes received so far via
/// `ConnectionUploadStreamChunk`. Set up by `begin`, filled by `chunk`,
/// consumed by `finish` (or dropped by `abort`). See module docs for lifetime.
pub(super) struct UploadStreamSession {
    pub conn_handle: Handle,
    pub target: UploadStreamTarget,
    pub buffer: Mutex<SpooledBuffer>,
    /// Mem-to-file spill threshold for `buffer`. Always `SPOOL_MEM_THRESHOLD`
    /// in production; tests inject a smaller value to exercise the mem→file
    /// flip without allocating that many bytes.
    pub(crate) spill_threshold: usize,
}

/// Mutable state for a chunked download: the producer's chunk channel plus a
/// leftover buffer so a `max_len` split doesn't drop bytes. Wrapped in a
/// `Mutex` by [`DownloadStream`] since every field changes per call.
pub(super) struct DownloadStreamSession {
    /// Chunks from the background download task, in order. A closed channel
    /// means clean EOF; a terminal `Err` is the producer's last item.
    rx: tokio::sync::mpsc::Receiver<Result<Vec<u8>, file_manager::FileManagerError>>,
    /// Bytes pulled off `rx` but not yet returned — left over when a
    /// previous call's `max_len` split a chunk.
    leftover: Bytes,
    /// Set on clean EOF from `rx`. `eof` is only reported once this is set
    /// and `leftover` is empty.
    done: bool,
}

/// Handles for the background tasks behind a chunked download: the
/// decrypt/gunzip pipeline and, for a cloud stream, the producer reading the
/// cloud body. [`Self::abort`] aborts both, since aborting only the pipeline
/// could leave the producer stuck forever on a stalled cloud read.
pub(super) struct DownloadAborter {
    producer: Option<tokio::task::AbortHandle>,
    pipeline: tokio::task::AbortHandle,
}

impl DownloadAborter {
    fn abort(&self) {
        if let Some(producer) = &self.producer {
            producer.abort();
        }
        self.pipeline.abort();
    }
}

/// A pending chunked download: registered by `download_stream_begin`,
/// drained by `download_stream_chunk`, torn down by `download_stream_close`.
/// `aborter` lives outside `session`'s `Mutex` so `close` (or the reaper) can
/// abort a stalled download without waiting on a lock `download_stream_chunk`
/// might be holding.
pub(super) struct DownloadStream {
    pub(super) conn_handle: Handle,
    pub(super) aborter: DownloadAborter,
    session: Mutex<DownloadStreamSession>,
    /// Stays registered until close/reap/abort so a permit held by the GET
    /// producer is not unregistered at begin.
    #[allow(dead_code)]
    transfer: TransferOp,
    /// Set when a `download_stream_chunk` call stopped after taking bytes off
    /// the session but before returning them. Those bytes are gone, so every
    /// later read fails instead of returning the stream with a gap.
    interrupted: AtomicBool,
}

impl DownloadStream {
    fn new(
        conn_handle: Handle,
        aborter: DownloadAborter,
        rx: tokio::sync::mpsc::Receiver<Result<Vec<u8>, file_manager::FileManagerError>>,
        transfer: TransferOp,
    ) -> Self {
        Self {
            conn_handle,
            aborter,
            session: Mutex::new(DownloadStreamSession {
                rx,
                leftover: Bytes::new(),
                done: false,
            }),
            transfer,
            interrupted: AtomicBool::new(false),
        }
    }
}

/// Ends the stream if a read is dropped while it holds the session: aborts
/// both background tasks and marks the stream interrupted. Created after the
/// session lock guard, so it drops first and the flag is set before the lock
/// is released.
struct EndStreamUnlessFinished<'a> {
    stream: &'a DownloadStream,
    finished: bool,
}

impl Drop for EndStreamUnlessFinished<'_> {
    fn drop(&mut self) {
        if !self.finished {
            self.stream.interrupted.store(true, Ordering::Relaxed);
            self.stream.aborter.abort();
        }
    }
}

impl DownloadStreamSession {
    async fn read_up_to(&mut self, max_len: usize) -> Result<(Vec<u8>, bool), ApiError> {
        let mut out = Vec::with_capacity(max_len);
        loop {
            if !self.leftover.is_empty() {
                let n = self.leftover.len().min(max_len.saturating_sub(out.len()));
                out.extend_from_slice(&self.leftover[..n]);
                self.leftover = self.leftover.slice(n..);
            }
            if out.len() >= max_len || self.done {
                break;
            }
            match self.rx.recv().await {
                Some(Ok(chunk)) => self.leftover = Bytes::from(chunk),
                Some(Err(e)) => {
                    self.done = true;
                    return InvalidArgumentSnafu {
                        argument: format!("Download stream failed: {e}"),
                    }
                    .fail();
                }
                None => self.done = true,
            }
        }
        let eof = self.done && self.leftover.is_empty();
        Ok((out, eof))
    }
}

impl DatabaseDriverV1 {
    /// Begins a chunked upload: validates `sql` is a PUT statement and opens
    /// a session that `connection_upload_stream_chunk` appends to. Does not
    /// round-trip to GS — that happens in `connection_upload_stream_finish`,
    /// after all bytes are in. The tag applies to the PUT and any stage-info
    /// refresh it triggers (expired credentials or a per-file presigned URL)
    /// without changing session state.
    ///
    /// `None` sends no `QUERY_TAG` request parameter, so a session `QUERY_TAG`
    /// (if any) stays in effect. `Some(tag)` overrides the session value for
    /// these requests only; `Some(String::new())` sends an explicitly empty tag.
    pub async fn connection_upload_stream_begin(
        &self,
        conn_handle: Handle,
        sql: String,
        query_tag: Option<String>,
    ) -> Result<Handle, ApiError> {
        self.connections
            .get_obj(conn_handle)
            .context(InvalidArgumentSnafu {
                argument: "Connection handle not found",
            })?;

        if !is_put_sql(&sql) {
            return InvalidArgumentSnafu {
                argument: UPLOAD_STREAM_REQUIRES_PUT_SQL,
            }
            .fail();
        }

        Ok(self.add_upload_stream_session(conn_handle, UploadStreamTarget::Sql { sql, query_tag }))
    }

    /// Begins a chunked upload to `stage_location`, a path that includes the
    /// file name. The destination is parsed here; like
    /// `connection_upload_stream_begin`, it does not contact GS or the XP backend
    /// until `connection_upload_stream_finish`.
    pub async fn connection_stage_upload_stream_begin(
        &self,
        conn_handle: Handle,
        stage_location: String,
        options: StageTransferOptions,
    ) -> Result<Handle, ApiError> {
        let conn = self
            .connections
            .get_obj(conn_handle)
            .context(InvalidArgumentSnafu {
                argument: "Connection handle not found",
            })?;
        let target = self
            .stage_upload_stream_target(&conn, &stage_location, options)
            .await?;
        Ok(self.add_upload_stream_session(conn_handle, target))
    }

    fn add_upload_stream_session(&self, conn_handle: Handle, target: UploadStreamTarget) -> Handle {
        self.upload_streams.add_handle(UploadStreamSession {
            conn_handle,
            target,
            buffer: Mutex::new(SpooledBuffer::default()),
            spill_threshold: SPOOL_MEM_THRESHOLD,
        })
    }

    /// Appends one chunk to a pending upload started by
    /// `connection_upload_stream_begin`.
    pub async fn connection_upload_stream_chunk(
        &self,
        upload_handle: Handle,
        data: Vec<u8>,
    ) -> Result<(), ApiError> {
        let session = self
            .upload_streams
            .get_obj(upload_handle)
            .context(InvalidArgumentSnafu {
                argument: "Upload stream handle not found",
            })?;

        let mut buffer = session.buffer.lock().await;
        // Spilling to disk does sync file I/O; `block_in_place` keeps that
        // off the async executor thread. Safe: the core always runs on a
        // multi-thread tokio runtime (see `CApiState::runtime`).
        tokio::task::block_in_place(|| {
            buffer.write_all_with_threshold(&data, session.spill_threshold)
        })
        .context(SpoolBufferWriteSnafu)
    }

    /// Finishes a chunked upload: deregisters the session, reassembles its
    /// chunks into a `ByteSource`, and runs the normal upload path.
    ///
    /// `delete_handle` is first-caller-wins: if two callers race, only one
    /// gets `true`. The loser must bail with "handle not found" (like
    /// `abort`'s loser) instead of draining an already-taken, now-empty buffer.
    ///
    /// Cancelling through `operation_ctx` while GS runs the PUT aborts it on the
    /// server; cancelling during the cloud upload aborts an S3 multipart upload.
    /// Either way the session is already gone, because it is deregistered before
    /// any await.
    pub async fn connection_upload_stream_finish(
        &self,
        operation_ctx: Option<&OperationCtx>,
        upload_handle: Handle,
    ) -> Result<ResultSetInfo, ApiError> {
        let report = AbortReport::default();
        run_reporting_abort(
            operation_ctx,
            "connection_upload_stream_finish",
            &report,
            Box::pin(self.finish_upload_stream(
                operation_ctx.map(|operation_ctx| (operation_ctx, &report)),
                upload_handle,
            )),
        )
        .await
    }

    async fn finish_upload_stream(
        &self,
        cancellation: Option<(&OperationCtx, &AbortReport)>,
        upload_handle: Handle,
    ) -> Result<ResultSetInfo, ApiError> {
        let session = self
            .upload_streams
            .get_obj(upload_handle)
            .context(InvalidArgumentSnafu {
                argument: "Upload stream handle not found",
            })?;
        if !self.upload_streams.delete_handle(upload_handle) {
            return InvalidArgumentSnafu {
                argument: "Upload stream handle not found",
            }
            .fail();
        }

        let buffer = {
            let mut guard = session.buffer.lock().await;
            std::mem::take(&mut *guard)
        };
        let (source, temp_path_guard) = buffer.into_source();

        // Must outlive the upload below: it unlinks the spooled temp file on
        // drop, and the upload streams the PUT body from its path.
        let result = match &session.target {
            UploadStreamTarget::Sql { sql, query_tag } => {
                self.run_put_stream_via_gs(
                    cancellation,
                    session.conn_handle,
                    sql.clone(),
                    query_tag.clone(),
                    source,
                )
                .await
            }
            UploadStreamTarget::Xp(upload) => {
                self.run_xp_stream_upload(session.conn_handle, upload.clone(), source)
                    .await
            }
        };
        drop(temp_path_guard);
        result
    }

    /// Aborts a pending chunked upload: deregisters the session without
    /// uploading. Any spooled temp file is unlinked when the buffer drops.
    pub async fn connection_upload_stream_abort(
        &self,
        upload_handle: Handle,
    ) -> Result<(), ApiError> {
        if self.upload_streams.delete_handle(upload_handle) {
            Ok(())
        } else {
            InvalidArgumentSnafu {
                argument: "Upload stream handle not found",
            }
            .fail()
        }
    }

    /// Shared core: runs `sql` (a PUT) through GS for stage credentials +
    /// encryption material, then uploads `source` via the normal
    /// file-transfer path. `query_tag`, when set, is sent as the `QUERY_TAG`
    /// request parameter on the PUT and on any stage-info refresh. Returns a
    /// `ResultSetInfo` shaped like a normal PUT's. Used by
    /// `connection_upload_stream_finish`.
    pub(super) async fn run_put_stream_via_gs(
        &self,
        cancellation: Option<(&OperationCtx, &AbortReport)>,
        conn_handle: Handle,
        sql: String,
        query_tag: Option<String>,
        source: ByteSource,
    ) -> Result<ResultSetInfo, ApiError> {
        let telemetry_id = self.telemetry_id_for_conn(conn_handle).await;
        async {
            let conn_ptr = self
                .connections
                .get_obj(conn_handle)
                .context(InvalidArgumentSnafu {
                    argument: "Connection handle not found",
                })?;

            if !is_put_sql(&sql) {
                return InvalidArgumentSnafu {
                    argument: UPLOAD_STREAM_REQUIRES_PUT_SQL,
                }
                .fail();
            }

            let _session_guard = self.lock_session_if_needed(&conn_ptr).await;

            let query_transport = query_context(&conn_ptr).await?;

            let refresh_ctx = StageInfoRefreshContext {
                sql,
                query_parameters: query_transport.query_parameters.clone(),
                conn: conn_ptr.clone(),
                query_tag: query_tag.map(serde_json::Value::String),
            };
            let response = run_sql_against_gs(
                cancellation,
                &conn_ptr,
                &query_transport,
                refresh_ctx.query_input(&refresh_ctx.sql),
            )
            .await?;
            update_caches(&conn_ptr, &refresh_ctx.sql, &response).await;

            let gs_data = response.data;
            let use_s3_regional_url = conn_ptr
                .lock()
                .await
                .use_s3_regional_url_session_param()
                .await;

            // The file transfer itself uses the put/get retry policy (distinct
            // from the query policy that drove the GS PUT above).
            let (put_get_policy, put_compress_level, put_tempdir, transport) = {
                let conn = conn_ptr.lock().await;
                (
                    crate::config::retry::RetryPolicy::put_get(&conn.effective_settings()),
                    conn.put_compress_level(self.wrapper_presets.put_compress_level_default),
                    conn.put_tempdir(),
                    file_manager::StageTransport {
                        tls_config: conn.tls_config(),
                        proxy_config: conn.proxy_config(),
                        crl_manager: conn.connection_crl_or(&self.crl_manager),
                        root_store_provider: self.root_store_provider.clone(),
                        transfer: self
                            .governor
                            .register_command(gs_data.resolved_command_parallel()),
                    },
                )
            };

            if query_transport.xp_backend.is_some() {
                return Err(RestError::from(
                    crate::xp_backend::BackendError::unsupported("upload_stream"),
                ))
                .context(QuerySnafu);
            }

            let rowset_data = build_and_upload_stream(
                cancellation.map(|(operation_ctx, _)| {
                    operation_ctx.bind_cleanup_scope(query_transport.cleanup_wait)
                }),
                &gs_data,
                &self.wrapper_presets,
                Some(refresh_ctx),
                use_s3_regional_url,
                &put_get_policy,
                put_compress_level,
                put_tempdir,
                &transport,
                source,
            )
            .await
            .context(QueryResponseProcessSnafu)?;

            let descriptor = response_to_descriptor(&gs_data, &self.wrapper_presets);
            let reader_ctx = resolve_reader_ctx(&conn_ptr).await?;
            let handle = self.create_result_set(descriptor.clone(), rowset_data, reader_ctx);
            Ok(ResultSetInfo { handle, descriptor })
        }
        .instrument(crate::snowflake_op_span!(
            "run_put_stream_via_gs",
            telemetry_id
        ))
        .await
    }

    /// Begins a chunked, zero-disk download: resolves `stage_name` +
    /// `source_filename` against GS, but opens a streaming GET against cloud
    /// storage instead of writing to a tempdir, and registers a session for
    /// `download_stream_chunk` to drain. Dispatches on the stage's
    /// `location_type` (S3/GCS/Azure) via `file_manager::open_download_stream_for_stage`.
    /// With an XP backend the stage is named as an XP GET names it, the file is
    /// read through the backend, and no GET is submitted.
    ///
    /// Returns the new handle plus the on-cloud byte count
    /// (pre-decompression), if the cloud response reported one.
    ///
    /// Cancelling through `operation_ctx` while the GET is in flight aborts it
    /// on the server. Cancelling while the cloud stream opens, or while the
    /// XP backend reads the file, drops the open and registers no session: the
    /// background tasks are spawned only once the cloud GET or the backend has
    /// answered, and the session is registered without an intervening await.
    /// The backend's read is not interrupted; its bytes are discarded.
    pub async fn download_stream_begin(
        &self,
        operation_ctx: Option<&OperationCtx>,
        conn_handle: Handle,
        stage_name: String,
        source_filename: String,
        decompress: bool,
    ) -> Result<(Handle, Option<i64>), ApiError> {
        let report = AbortReport::default();
        run_reporting_abort(
            operation_ctx,
            "connection_download_stream_begin",
            &report,
            Box::pin(self.open_download_stream(
                operation_ctx.map(|operation_ctx| (operation_ctx, &report)),
                conn_handle,
                stage_name,
                source_filename,
                decompress,
            )),
        )
        .await
    }

    async fn open_download_stream(
        &self,
        cancellation: Option<(&OperationCtx, &AbortReport)>,
        conn_handle: Handle,
        stage_name: String,
        source_filename: String,
        decompress: bool,
    ) -> Result<(Handle, Option<i64>), ApiError> {
        let telemetry_id = self.telemetry_id_for_conn(conn_handle).await;
        async {
            let conn_ptr = self
                .connections
                .get_obj(conn_handle)
                .context(InvalidArgumentSnafu {
                    argument: "Connection handle not found",
                })?;

            let _session_guard = self.lock_session_if_needed(&conn_ptr).await;

            let query_transport = query_context(&conn_ptr).await?;

            if let Some(backend) = &query_transport.xp_backend {
                let source = xp_download_stream_source(&stage_name, &source_filename);
                let opened =
                    open_download_stream_via_xp_backend(&source, decompress, backend.as_ref())
                        .await
                        .context(QueryResponseProcessSnafu)?;
                return Ok(self.register_download_stream(
                    conn_handle,
                    opened,
                    self.governor.register_command(1),
                ));
            }

            let stage_path = build_stage_path(&stage_name, &source_filename);
            // GET requires a syntactically valid local target even though
            // the streaming path never writes to it — created and discarded
            // immediately.
            let tmp_dir = tempfile::tempdir().map_err(|e| {
                InvalidArgumentSnafu {
                    argument: format!("Failed to create temp directory: {e}"),
                }
                .build()
            })?;
            // GET doesn't support parameterized bindings for stage paths or
            // local locations. stage_name/source_filename are caller-supplied
            // (same as the file-path GET); the local dir comes from
            // tempfile::tempdir(), not the caller.
            let get_sql = build_get_sql(&stage_path, tmp_dir.path());
            drop(tmp_dir);

            let response = run_sql_against_gs(
                cancellation,
                &conn_ptr,
                &query_transport,
                QueryInput::new(get_sql.as_str()),
            )
            .await?;
            update_caches(&conn_ptr, &get_sql, &response).await;

            let command_parallel = response.data.resolved_command_parallel();
            let (use_s3_regional_url, unsafe_file_write, transport) = {
                let conn = conn_ptr.lock().await;
                let unsafe_file_write = conn.unsafe_file_write();
                let use_s3_regional_url = conn.use_s3_regional_url_session_param().await;
                (
                    use_s3_regional_url,
                    unsafe_file_write,
                    file_manager::StageTransport {
                        tls_config: conn.tls_config(),
                        proxy_config: conn.proxy_config(),
                        crl_manager: conn.connection_crl_or(&self.crl_manager),
                        root_store_provider: self.root_store_provider.clone(),
                        transfer: self.governor.register_command(command_parallel),
                    },
                )
            };

            let resolved = resolve_download_target(
                response,
                &source_filename,
                self.wrapper_presets.put_get_resultset_flavor.clone(),
                use_s3_regional_url,
                unsafe_file_write,
                &transport,
            )?;

            let refresh_ctx = StageInfoRefreshContext {
                sql: get_sql,
                query_parameters: query_transport.query_parameters,
                conn: conn_ptr.clone(),
                query_tag: None,
            };
            let refresher = stream_stage_info_refresher(refresh_ctx, resolved.initial_snapshot);

            let put_get_policy = {
                let conn = conn_ptr.lock().await;
                crate::config::retry::RetryPolicy::put_get(&conn.effective_settings())
            };

            // `refresher` only needs to cover opening the stream — it's
            // dropped when this block returns, before the background
            // producer (which has no refresher of its own) is spawned.
            let opened = file_manager::open_download_stream_for_stage(
                &resolved.stage_info,
                &resolved.src_location,
                resolved.presigned_url.as_deref(),
                resolved.per_file_index,
                &put_get_policy,
                Some(&refresher as &dyn file_manager::StageInfoRefresher),
                resolved.encryption_material,
                decompress,
                &transport.transfer,
            )
            .await
            .map_err(map_open_download_stream_error)?;

            // Keep the command registration on the stream, not `StageTransport`,
            // so it outlives begin and any later command-scoped work.
            Ok(self.register_download_stream(conn_handle, opened, transport.transfer))
        }
        .instrument(crate::snowflake_op_span!(
            "download_stream_begin",
            telemetry_id
        ))
        .await
    }

    /// Registers an opened download for `download_stream_chunk` to drain and
    /// returns its handle plus the on-cloud byte count, if one was reported.
    fn register_download_stream(
        &self,
        conn_handle: Handle,
        opened: file_manager::DownloadStreamOpen,
        transfer: TransferOp,
    ) -> (Handle, Option<i64>) {
        let total_len = (opened.cloud_byte_count > 0).then_some(opened.cloud_byte_count);
        let stream = DownloadStream::new(
            conn_handle,
            DownloadAborter {
                producer: opened.producer_abort,
                pipeline: opened.task.abort_handle(),
            },
            opened.chunks,
            transfer,
        );
        // `opened.task` runs detached: the pipeline drives itself via
        // `rx`/`ChannelWriter`, and is only cancelled through
        // `stream.aborter`'s `AbortHandle` (not this `JoinHandle`).
        (self.download_streams.add_handle(stream), total_len)
    }

    /// Pulls up to `max_len` bytes from a session opened by
    /// `download_stream_begin`: drains `leftover` first, then pulls fresh
    /// chunks off the channel. `eof` is `true` only once the producer is
    /// done and every byte has been returned. `max_len <= 0` is a no-op
    /// peek — nothing is consumed. Always clamped to
    /// [`DOWNLOAD_STREAM_MAX_CHUNK_LEN`].
    ///
    /// A call dropped while it holds the session — cancelled, or abandoned by
    /// the caller — ends the stream: the download is aborted and every later
    /// call fails. A call dropped while still waiting for the session leaves
    /// the stream readable.
    pub async fn download_stream_chunk(
        &self,
        download_handle: Handle,
        max_len: i64,
    ) -> Result<(Vec<u8>, bool), ApiError> {
        async {
            let stream =
                self.download_streams
                    .get_obj(download_handle)
                    .context(InvalidArgumentSnafu {
                        argument: "Download stream handle not found",
                    })?;
            let mut session = stream.session.lock().await;
            if stream.interrupted.load(Ordering::Relaxed) {
                return InvalidArgumentSnafu {
                    argument: "Download stream is no longer readable: an earlier read stopped before it finished",
                }
                .fail();
            }
            let mut end_stream = EndStreamUnlessFinished {
                stream: &stream,
                finished: false,
            };

            let max_len = usize::try_from(max_len)
                .unwrap_or(0)
                .min(DOWNLOAD_STREAM_MAX_CHUNK_LEN);
            let result = session.read_up_to(max_len).await;
            end_stream.finished = true;
            result
        }
        .instrument(tracing::debug_span!(
            "download_stream_chunk",
            ?download_handle,
            max_len
        ))
        .await
    }

    /// Closes a chunked download: deregisters the session and aborts both
    /// background tasks. Safe to call after natural EOF (abort is a no-op)
    /// or while `download_stream_chunk` is blocked on the session lock —
    /// abort goes through `stream.aborter`, not that lock.
    pub async fn download_stream_close(&self, download_handle: Handle) -> Result<(), ApiError> {
        async {
            let stream =
                self.download_streams
                    .get_obj(download_handle)
                    .context(InvalidArgumentSnafu {
                        argument: "Download stream handle not found",
                    })?;
            // Deregister first so no new call can find this session, then
            // abort. `stream` is a local `Arc` clone, so the aborter survives
            // `delete_handle` regardless of order. `abort()` is infallible and
            // idempotent, so it's safe even if the task already finished or
            // another close beat us to it.
            self.download_streams.delete_handle(download_handle);
            stream.aborter.abort();
            Ok(())
        }
        .instrument(tracing::debug_span!(
            "download_stream_close",
            ?download_handle
        ))
        .await
    }

    /// Reaps every pending upload/download stream for `conn`, called from
    /// `connection_close`. An `UploadStreamSession` is just dropped
    /// (unlinking its temp file, if any); a `DownloadStream` is aborted
    /// first, so its background tasks don't keep running against
    /// soon-to-be-invalid credentials.
    ///
    /// Only runs on explicit `connection_close` — a stream that's never
    /// drained/closed otherwise leaks until process exit (see module docs).
    pub(super) fn reap_connection_streams(&self, conn: Handle) {
        for _upload in self
            .upload_streams
            .drain_matching(|s| s.conn_handle == conn)
        {
            // Dropped here: releases the buffer, unlinking its spooled temp
            // file if any.
        }
        for download in self
            .download_streams
            .drain_matching(|s| s.conn_handle == conn)
        {
            download.aborter.abort();
        }
    }
}

// ---------------------------------------------------------------------------
// Shared helpers
// ---------------------------------------------------------------------------

/// Submit `query_input` with no client-side deadline. `cancellation` arms an
/// abort-request if the submit is dropped; `None` when the caller cannot be
/// cancelled.
async fn run_sql_against_gs(
    cancellation: Option<(&OperationCtx, &AbortReport)>,
    conn_ptr: &Arc<Mutex<Connection>>,
    transport: &QueryTransport,
    query_input: QueryInput<'_>,
) -> Result<query_response::Response, ApiError> {
    submit_query(
        cancellation,
        conn_ptr,
        transport,
        query_input,
        QueryExecutionMode::Blocking,
        uuid::Uuid::new_v4(),
        SubmitDeadline::Request(None),
    )
    .await
}

/// Everything `download_stream_begin` needs to fetch a file, resolved once by
/// [`resolve_download_target`] instead of duplicating GS-response parsing.
#[derive(Debug)]
struct ResolvedDownload {
    src_location: String,
    stage_info: file_manager::StageInfo,
    encryption_material: Option<file_manager::EncryptionMaterial>,
    presigned_url: Option<String>,
    per_file_index: usize,
    initial_snapshot: file_manager::StageInfoSnapshot,
}

fn map_open_download_stream_error(error: file_manager::FileManagerError) -> ApiError {
    if error.is_remote_object_not_found() {
        QueryResponseProcessSnafu.into_error(remote_file_not_found())
    } else {
        InvalidArgumentSnafu {
            argument: format!("Failed to open download stream: {error}"),
        }
        .build()
    }
}

/// Parses a GET's GS `response` into a [`ResolvedDownload`]: rejects a
/// server-side failure, then picks out the source location whose file name
/// equals `source_filename`'s, with its stage credentials. Used by
/// `download_stream_begin`; callers fetch
/// `use_s3_regional_url`/`unsafe_file_write` themselves before calling in.
fn resolve_download_target(
    response: query_response::Response,
    source_filename: &str,
    flavor: PutGetResultsetFlavor,
    use_s3_regional_url: bool,
    unsafe_file_write: bool,
    transport: &file_manager::StageTransport,
) -> Result<ResolvedDownload, ApiError> {
    if !response.success {
        return InvalidArgumentSnafu {
            argument: response
                .message
                .unwrap_or_else(|| "GET command rejected by server".to_string()),
        }
        .fail();
    }

    let gs_data = response.data;
    // Both download entry points build `StageInfo` outside
    // `perform_put_get_transfer`, so the connection's TLS, proxy, and CRL
    // settings are threaded here via `StageTransport` — one place covers
    // every caller. The CRL manager is threaded for parity with the
    // non-streaming PUT/GET path; the hermetic/live proxy tests disable CRL
    // checking, so it isn't exercised.
    let mut download_data = gs_data
        // `get_fastfail` is inert here: this single-file stream path only
        // projects individual fields out of `download_data` into
        // `ResolvedDownload` and never runs the `download_files` batch loop.
        .to_file_download_data(
            &flavor,
            use_s3_regional_url,
            unsafe_file_write,
            false,
            None,
            transport,
        )
        .map_err(|e| {
            if e.is_missing_source_locations() {
                QueryResponseProcessSnafu.into_error(remote_file_not_found())
            } else {
                InvalidArgumentSnafu {
                    argument: format!("Failed to parse GET response: {e}"),
                }
                .build()
            }
        })?;

    let initial_snapshot = gs_data
        .stage_info_snapshot()
        .map_err(|e| {
            InvalidArgumentSnafu {
                argument: format!("Failed to extract stage info from GET response: {e}"),
            }
            .build()
        })?
        .context(InvalidArgumentSnafu {
            argument: "GET response missing stage credentials",
        })?;

    let index = select_requested_source(&download_data.src_locations, source_filename)
        .context(QueryResponseProcessSnafu)?;

    Ok(ResolvedDownload {
        src_location: download_data.src_locations.swap_remove(index),
        stage_info: download_data.stage_info,
        encryption_material: download_data
            .encryption_materials
            .into_iter()
            .nth(index)
            .flatten(),
        presigned_url: download_data
            .presigned_urls
            .into_iter()
            .nth(index)
            .flatten(),
        per_file_index: index,
        initial_snapshot,
    })
}

/// Index of the one source location whose last path segment equals the last
/// path segment of `source_filename`.
///
/// GET treats its path as a prefix, so a request for `data.csv` also lists
/// `data.csv.gz` or `data.csv.bak`. The comparison uses file names only, because
/// a git-repository stage can list a source under a different directory than
/// the requested path.
fn select_requested_source(
    src_locations: &[String],
    source_filename: &str,
) -> Result<usize, QueryResponseProcessingError> {
    let requested = file_name_of(source_filename);
    let matches: Vec<(usize, &String)> = src_locations
        .iter()
        .enumerate()
        .filter(|(_, location)| file_name_of(location) == requested)
        .collect();
    match matches.as_slice() {
        [] => Err(remote_file_not_found()),
        [(index, _)] => Ok(*index),
        _ => Err(ambiguous_remote_file(
            source_filename,
            matches
                .iter()
                .map(|(_, location)| (*location).clone())
                .collect(),
        )),
    }
}

fn file_name_of(path: &str) -> &str {
    path.rsplit_once('/').map_or(path, |(_, name)| name)
}

/// Returns `true` when `sql` (after stripping leading whitespace/comments)
/// starts with `PUT` followed by whitespace or a comment marker.
fn is_put_sql(sql: &str) -> bool {
    let s = skip_leading_whitespace_and_comments(sql);
    if s.len() < 4 {
        return false;
    }
    let prefix = &s[..3];
    let next_char = s.as_bytes()[3];
    prefix.eq_ignore_ascii_case("PUT")
        && (next_char.is_ascii_whitespace() || next_char == b'/' || next_char == b'-')
}

/// Builds the full stage path for GET: `<stage_name>/<source_filename>`,
/// avoiding a double slash if `stage_name` already ends with `/`. An outer
/// single-quote or dollar-quote wrapper on `stage_name` is removed first, and
/// doubled single quotes inside a single-quoted wrapper become one quote, so
/// the filename is appended inside the reference.
fn build_stage_path(stage_name: &str, source_filename: &str) -> String {
    let unwrapped = unwrap_outer_stage_quotes(stage_name);
    let stage = unwrapped.trim_end_matches('/');
    format!("{stage}/{source_filename}")
}

/// Builds the `GET <stage_path> '<file://...>'` SQL that downloads a stage
/// file into `local_dir`.
///
/// The local path is single-quoted so special characters don't break GET
/// parsing — most importantly the tilde in a Windows 8.3 short path
/// (`C:\Users\RUNNER~1\...`), which Snowflake otherwise rejects with
/// `unexpected '~'`, and spaces. This matches the legacy Python connector and
/// the GET docs, which require quoting local paths with special characters and
/// forward slashes on Windows. Backslashes are normalized to `/` and any
/// embedded single quote is escaped as `\'`. `stage_path` is wrapped in single
/// quotes when any character falls outside ASCII alphanumerics and
/// `_$./@~%"-:`. Embedded single quotes in that reference are doubled. A
/// reference already wrapped in single quotes or dollar quotes is left
/// unchanged.
fn build_get_sql(stage_path: &str, local_dir: &std::path::Path) -> String {
    let local_path = local_dir
        .to_str()
        .unwrap_or("/tmp")
        .replace('\\', "/")
        .replace('\'', "\\'");
    let stage_ref = quote_stage_ref_if_needed(stage_path);
    format!("GET {stage_ref} 'file://{local_path}'")
}

const UNQUOTED_STAGE_REF_CHARS: &str = "_$./@~%\"-:";

fn quote_stage_ref_if_needed(stage_ref: &str) -> String {
    if !needs_stage_quoting(stage_ref) {
        return stage_ref.to_string();
    }
    format!("'{}'", stage_ref.replace('\'', "''"))
}

fn needs_stage_quoting(stage_ref: &str) -> bool {
    if is_dollar_quoted_stage_ref(stage_ref) || is_single_quoted_stage_ref(stage_ref) {
        return false;
    }
    stage_ref.chars().any(|c| !is_unquoted_stage_ref_char(c))
}

fn is_unquoted_stage_ref_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || UNQUOTED_STAGE_REF_CHARS.contains(c)
}

fn unwrap_outer_stage_quotes(stage_ref: &str) -> String {
    if is_dollar_quoted_stage_ref(stage_ref) {
        return stage_ref[2..stage_ref.len() - 2].to_string();
    }
    if is_single_quoted_stage_ref(stage_ref) {
        return stage_ref[1..stage_ref.len() - 1].replace("''", "'");
    }
    stage_ref.to_string()
}

fn is_dollar_quoted_stage_ref(stage_ref: &str) -> bool {
    stage_ref.len() >= 4 && stage_ref.starts_with("$$") && stage_ref.ends_with("$$")
}

fn is_single_quoted_stage_ref(stage_ref: &str) -> bool {
    if stage_ref.len() < 2 || !stage_ref.starts_with('\'') || !stage_ref.ends_with('\'') {
        return false;
    }
    !contains_unescaped_single_quote(&stage_ref[1..stage_ref.len() - 1])
}

fn contains_unescaped_single_quote(content: &str) -> bool {
    let mut chars = content.chars();
    while let Some(c) = chars.next() {
        if c == '\'' && chars.next() != Some('\'') {
            return true;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn build_stage_path_basic() {
        assert_eq!(
            build_stage_path("@my_stage", "data.csv.gz"),
            "@my_stage/data.csv.gz"
        );
    }

    #[test]
    fn build_stage_path_trailing_slash() {
        assert_eq!(
            build_stage_path("@my_stage/", "data.csv"),
            "@my_stage/data.csv"
        );
    }

    #[test]
    fn build_stage_path_strips_single_quotes_before_joining() {
        assert_eq!(
            build_stage_path("'@\"DB\".\"日本語\".STAGE'", "f.csv"),
            "@\"DB\".\"日本語\".STAGE/f.csv"
        );
        assert_eq!(
            build_stage_path("'@stage_O''Brien'", "f.csv"),
            "@stage_O'Brien/f.csv"
        );
        assert_eq!(
            build_stage_path("'@my_stage/'", "data.csv"),
            "@my_stage/data.csv"
        );
    }

    #[test]
    fn build_stage_path_strips_dollar_quotes_before_joining() {
        assert_eq!(
            build_stage_path("$$@\"DB\".\"日本語\".STAGE$$", "f.csv"),
            "@\"DB\".\"日本語\".STAGE/f.csv"
        );
    }

    #[test]
    fn build_stage_path_leaves_malformed_quotes_in_place() {
        assert_eq!(build_stage_path("'a'b'c'", "f.csv"), "'a'b'c'/f.csv");
    }

    #[test]
    fn build_get_sql_quotes_stage_joined_after_unwrapping_quotes() {
        let stage_path = build_stage_path("'@\"DB\".\"日本語\".STAGE'", "f.csv");
        let sql = build_get_sql(&stage_path, std::path::Path::new("/tmp"));
        assert_eq!(sql, "GET '@\"DB\".\"日本語\".STAGE/f.csv' 'file:///tmp'");

        let stage_path = build_stage_path("$$@\"DB\".\"日本語\".STAGE$$", "f.csv");
        let sql = build_get_sql(&stage_path, std::path::Path::new("/tmp"));
        assert_eq!(sql, "GET '@\"DB\".\"日本語\".STAGE/f.csv' 'file:///tmp'");

        let stage_path = build_stage_path("'@my_stage'", "f.csv");
        let sql = build_get_sql(&stage_path, std::path::Path::new("/tmp"));
        assert_eq!(sql, "GET @my_stage/f.csv 'file:///tmp'");
    }

    #[test]
    fn build_get_sql_quotes_local_path() {
        // A Windows 8.3 short path embeds a `~`; the space is another special
        // char. Both must sit inside single quotes so GET doesn't choke on
        // them, and backslashes must be normalized to `/`.
        let sql = build_get_sql(
            "@my_stage/data.csv",
            std::path::Path::new("C:\\Users\\RUNNER~1\\App Data\\tmp"),
        );
        assert_eq!(
            sql,
            "GET @my_stage/data.csv 'file://C:/Users/RUNNER~1/App Data/tmp'"
        );
    }

    #[test]
    fn build_get_sql_escapes_embedded_single_quote() {
        // A single quote in the local path would otherwise terminate the
        // quoted literal early; it must be escaped as \'.
        let sql = build_get_sql("@my_stage/f.csv", std::path::Path::new("/tmp/o'brien"));
        assert_eq!(sql, "GET @my_stage/f.csv 'file:///tmp/o\\'brien'");
    }

    #[test]
    fn build_get_sql_leaves_ascii_stage_ref_unquoted() {
        let sql = build_get_sql("@my_stage/data.csv", std::path::Path::new("/tmp"));
        assert_eq!(sql, "GET @my_stage/data.csv 'file:///tmp'");
        let sql = build_get_sql("@\"DB\".\"SCHEMA\".STAGE", std::path::Path::new("/tmp"));
        assert_eq!(sql, "GET @\"DB\".\"SCHEMA\".STAGE 'file:///tmp'");
    }

    #[test]
    fn build_get_sql_quotes_non_ascii_stage_ref() {
        let sql = build_get_sql(
            "@\"DB\".\"日本語\".STAGE/file.csv",
            std::path::Path::new("/tmp"),
        );
        assert_eq!(sql, "GET '@\"DB\".\"日本語\".STAGE/file.csv' 'file:///tmp'");
    }

    #[test]
    fn build_get_sql_quotes_stage_ref_with_space() {
        let sql = build_get_sql("@\"my stage\"/path/file.csv", std::path::Path::new("/tmp"));
        assert_eq!(sql, "GET '@\"my stage\"/path/file.csv' 'file:///tmp'");
    }

    #[test]
    fn build_get_sql_doubles_embedded_single_quote_in_stage_ref() {
        let sql = build_get_sql("@stage_O'Brien/f.csv", std::path::Path::new("/tmp"));
        assert_eq!(sql, "GET '@stage_O''Brien/f.csv' 'file:///tmp'");
    }

    #[test]
    fn build_get_sql_leaves_already_quoted_stage_ref_unchanged() {
        let sql = build_get_sql("'@\"DB\".\"日本語\".STAGE'", std::path::Path::new("/tmp"));
        assert_eq!(sql, "GET '@\"DB\".\"日本語\".STAGE' 'file:///tmp'");
        let sql = build_get_sql("$$@\"DB\".\"日本語\".STAGE$$", std::path::Path::new("/tmp"));
        assert_eq!(sql, "GET $$@\"DB\".\"日本語\".STAGE$$ 'file:///tmp'");
    }

    #[test]
    fn is_put_sql_basic() {
        assert!(is_put_sql("PUT file://x @s"));
        assert!(is_put_sql("put file://x @s"));
        assert!(is_put_sql("  PUT file://x @s"));
        assert!(is_put_sql("/* hi */ PUT file://x @s"));
        assert!(is_put_sql("-- ok\nPUT file://x @s"));
    }

    #[test]
    fn is_put_sql_rejects_non_put() {
        assert!(!is_put_sql("SELECT 1"));
        assert!(!is_put_sql("GET @s file:///tmp"));
        assert!(!is_put_sql("PUTS"));
        assert!(!is_put_sql(""));
        assert!(!is_put_sql("PUT"));
    }

    /// Registers a bare, never-connected `Connection` and returns its handle —
    /// enough for handle-lookup + SQL-shape validation, which run before any I/O.
    fn register_bare_connection(driver: &DatabaseDriverV1) -> Handle {
        driver.connections.add_handle(Mutex::new(Connection::new()))
    }

    /// A `Handle` never registered with any `HandleManager` — exercises the
    /// "handle not found" branches.
    fn bogus_handle() -> Handle {
        Handle {
            id: 999_999,
            magic: 42,
        }
    }

    #[tokio::test]
    async fn upload_stream_begin_rejects_unknown_connection() {
        let driver = DatabaseDriverV1::new();
        let result = driver
            .connection_upload_stream_begin(bogus_handle(), "PUT file://x @s".into(), None)
            .await;
        assert!(
            result.is_err(),
            "unknown connection handle must be rejected"
        );
    }

    #[tokio::test]
    async fn upload_stream_begin_rejects_non_put_sql() {
        let driver = DatabaseDriverV1::new();
        let conn_handle = register_bare_connection(&driver);
        let result = driver
            .connection_upload_stream_begin(conn_handle, "SELECT 1".into(), None)
            .await;
        assert!(result.is_err(), "non-PUT SQL must be rejected");
    }

    #[tokio::test]
    async fn upload_stream_begin_registers_a_session_for_valid_put_sql() {
        let driver = DatabaseDriverV1::new();
        let conn_handle = register_bare_connection(&driver);
        let upload_handle = driver
            .connection_upload_stream_begin(conn_handle, "PUT file://x @s".into(), None)
            .await
            .expect("valid PUT SQL against a known connection must succeed");

        let session = driver
            .upload_streams
            .get_obj(upload_handle)
            .expect("session must be registered under the returned handle");
        assert!(
            matches!(&session.target, UploadStreamTarget::Sql { sql, query_tag: None } if sql == "PUT file://x @s")
        );
        assert_eq!(session.conn_handle, conn_handle);
    }

    #[tokio::test]
    async fn upload_stream_begin_keeps_the_query_tag_for_the_put_finish_runs() {
        let driver = DatabaseDriverV1::new();
        let conn_handle = register_bare_connection(&driver);
        let upload_handle = driver
            .connection_upload_stream_begin(
                conn_handle,
                "PUT file://x @s".into(),
                Some("stream_tag".into()),
            )
            .await
            .expect("valid PUT SQL against a known connection must succeed");

        let session = driver
            .upload_streams
            .get_obj(upload_handle)
            .expect("session must be registered under the returned handle");
        assert!(matches!(
            &session.target,
            UploadStreamTarget::Sql { query_tag: Some(tag), .. } if tag == "stream_tag"
        ));
    }

    #[tokio::test]
    async fn stage_upload_stream_begin_stores_the_put_that_finish_runs() {
        let driver = DatabaseDriverV1::new();
        let conn_handle = register_bare_connection(&driver);
        let upload_handle = driver
            .connection_stage_upload_stream_begin(
                conn_handle,
                "'st/dir/name.csv'".into(),
                StageTransferOptions::new([("OVERWRITE".to_string(), "TRUE".to_string())]),
            )
            .await
            .expect("a stage file destination must open a session");

        let session = driver
            .upload_streams
            .get_obj(upload_handle)
            .expect("session must be registered under the returned handle");
        assert!(
            matches!(&session.target, UploadStreamTarget::Sql { sql, query_tag: None }
                if sql == "PUT file://name.csv @st/dir OVERWRITE=TRUE"),
        );
    }

    #[tokio::test]
    async fn stage_upload_stream_begin_rejects_a_destination_without_a_stage_directory() {
        let driver = DatabaseDriverV1::new();
        let conn_handle = register_bare_connection(&driver);
        for destination in ["/name.csv", "@st/dir/", "name.csv"] {
            let result = driver
                .connection_stage_upload_stream_begin(
                    conn_handle,
                    destination.into(),
                    StageTransferOptions::default(),
                )
                .await;
            assert!(result.is_err(), "{destination:?} must be rejected at begin");
        }
    }

    struct UploadRefreshFixture {
        gs: wiremock::MockServer,
        storage: wiremock::MockServer,
        driver: DatabaseDriverV1,
        conn_handle: Handle,
    }

    impl UploadRefreshFixture {
        async fn assert_requests(
            &self,
            payload: &[u8],
            initial: (&str, Option<&serde_json::Value>),
            refresh: (&str, Option<&serde_json::Value>),
        ) {
            let requests = self.gs.received_requests().await.unwrap();
            assert_eq!(requests.len(), 2, "initial PUT and one forced refresh");
            for ((phase, (sql, parameters)), request) in
                [("initial PUT", initial), ("refresh", refresh)]
                    .into_iter()
                    .zip(requests)
            {
                let body: serde_json::Value = serde_json::from_slice(&request.body).unwrap();
                assert_eq!(body["sqlText"], sql, "{phase} must target the correct file");
                assert_eq!(body.get("parameters"), parameters, "{phase} parameters");
            }
            let uploads = self.storage.received_requests().await.unwrap();
            assert_eq!(uploads.len(), 2, "expired upload and successful retry");
            for upload in uploads {
                assert_eq!(
                    upload.body, payload,
                    "both attempts must send the file bytes"
                );
            }
        }
    }

    async fn mock_upload_refresh(source_path: &str, refresh_url: bool) -> UploadRefreshFixture {
        use crate::rest::snowflake::SessionTokens;
        use serde_json::json;
        use wiremock::matchers::{header, method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let gs = MockServer::start().await;
        let storage = MockServer::start().await;

        let stage_info = |fresh: bool| {
            if refresh_url {
                json!({
                    "locationType": "GCS",
                    "location": "bucket/prefix/",
                    "region": "us-central1",
                    "creds": {},
                    "presignedUrl": format!(
                        "{}/{}",
                        storage.uri(),
                        if fresh { "fresh-url" } else { "expired-url" }
                    )
                })
            } else {
                json!({
                    "locationType": "GCS",
                    "location": "bucket/prefix/",
                    "region": "us-central1",
                    "endPoint": storage.uri(),
                    "creds": {
                        "GCS_ACCESS_TOKEN": if fresh { "fresh-token" } else { "expired-token" }
                    }
                })
            }
        };
        let response = |fresh| {
            ResponseTemplate::new(200).set_body_json(json!({
                "success": true,
                "data": {
                    "command": "UPLOAD",
                    "src_locations": [source_path],
                    "stageInfo": stage_info(fresh),
                    "autoCompress": false,
                    "sourceCompression": "NONE",
                    "overwrite": true
                }
            }))
        };
        // Match independently of the tag, then assert the captured JSON. A
        // dropped tag must fail an assertion, not turn into a mock 404/retry.
        Mock::given(method("POST"))
            .and(path("/queries/v1/query-request"))
            .respond_with(response(false))
            .up_to_n_times(1)
            .with_priority(1)
            .expect(1)
            .mount(&gs)
            .await;
        Mock::given(method("POST"))
            .and(path("/queries/v1/query-request"))
            .respond_with(response(true))
            .with_priority(2)
            .expect(1)
            .mount(&gs)
            .await;

        let (expired, fresh) = if refresh_url {
            (
                Mock::given(method("PUT")).and(path("/expired-url")),
                Mock::given(method("PUT")).and(path("/fresh-url")),
            )
        } else {
            (
                Mock::given(method("PUT"))
                    .and(path("/bucket/prefix/data.csv"))
                    .and(header("Authorization", "Bearer expired-token")),
                Mock::given(method("PUT"))
                    .and(path("/bucket/prefix/data.csv"))
                    .and(header("Authorization", "Bearer fresh-token")),
            )
        };
        expired
            .respond_with(ResponseTemplate::new(if refresh_url { 400 } else { 401 }))
            .expect(1)
            .mount(&storage)
            .await;
        fresh
            .respond_with(ResponseTemplate::new(200))
            .expect(1)
            .mount(&storage)
            .await;

        let driver = DatabaseDriverV1::new();
        let conn_handle = driver.connection_new();
        {
            let conn_ptr = driver.connections.get_obj(conn_handle).unwrap();
            let mut conn = conn_ptr.lock().await;
            conn.http_client = Some(reqwest::Client::new());
            conn.server_url = Some(gs.uri());
            conn.storage_http_client_cache = Some(file_manager::StorageHttpClientCache::new());
            conn.client_info =
                Some(crate::config::rest_parameters::test_fixtures::test_client_info());
            *conn.tokens.write().await = Some(SessionTokens {
                session_token: "test-session-token".into(),
                master_token: "test-master-token".into(),
                session_id: Some(1),
                session_expires_at: None,
                master_expires_at: None,
                master_validity: None,
            });
        }
        UploadRefreshFixture {
            gs,
            storage,
            driver,
            conn_handle,
        }
    }

    async fn assert_upload_stream_query_tag_on_refresh(query_tag: Option<&str>, refresh_url: bool) {
        let source_path = "/source/data.csv";
        let fixture = mock_upload_refresh(source_path, refresh_url).await;
        let sql = format!("PUT file://{source_path} @stage AUTO_COMPRESS=FALSE OVERWRITE=TRUE");
        let refresh_sql = if refresh_url {
            "PUT file://data.csv @stage AUTO_COMPRESS=FALSE OVERWRITE=TRUE"
        } else {
            &sql
        };
        let payload = b"streamed,upload\n1,2\n";
        let driver = &fixture.driver;
        let upload_handle = driver
            .connection_upload_stream_begin(
                fixture.conn_handle,
                sql.clone(),
                query_tag.map(str::to_owned),
            )
            .await
            .unwrap();
        driver
            .connection_upload_stream_chunk(upload_handle, payload.to_vec())
            .await
            .unwrap();
        let result = driver
            .connection_upload_stream_finish(None, upload_handle)
            .await
            .expect("stream upload must finish after refreshing stage info");

        let parameters = query_tag.map(|tag| serde_json::json!({ "QUERY_TAG": tag }));
        fixture
            .assert_requests(
                payload,
                (&sql, parameters.as_ref()),
                (refresh_sql, parameters.as_ref()),
            )
            .await;
        driver.result_set_release(result.handle).unwrap();
        driver.connection_release(fixture.conn_handle).unwrap();
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn upload_stream_query_tag_reaches_initial_put_and_credential_refresh() {
        for tag in [Some("ingest-tag"), Some(""), None] {
            assert_upload_stream_query_tag_on_refresh(tag, false).await;
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn upload_stream_query_tag_reaches_rewritten_per_file_url_refresh() {
        for tag in [Some("ingest-tag"), Some(""), None] {
            assert_upload_stream_query_tag_on_refresh(tag, true).await;
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn statement_put_refresh_preserves_only_query_tag() {
        use super::super::result_set::ExecuteQueryResult;
        use crate::config::settings::Setting;
        use serde_json::json;

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("data.csv");
        let payload = b"statement,upload\n1,2\n";
        std::fs::write(&path, payload).unwrap();
        let source_path = path.to_str().unwrap();
        let sql = format!(
            "PUT 'file://{}' @stage AUTO_COMPRESS=FALSE OVERWRITE=TRUE",
            source_path.replace('\'', "''")
        );

        // A refresh must repeat the JSON value the initial request sent: bytes
        // go out as a string, an integer as a number.
        for (setting, tag) in [
            (None, None),
            (
                Some(Setting::String("statement-tag".into())),
                Some(json!("statement-tag")),
            ),
            (
                Some(Setting::Bytes(b"bytes-tag".to_vec())),
                Some(json!("bytes-tag")),
            ),
            (Some(Setting::Int(42)), Some(json!(42))),
        ] {
            let fixture = mock_upload_refresh(source_path, false).await;
            let driver = &fixture.driver;
            let stmt = driver.statement_new(fixture.conn_handle).unwrap();
            driver
                .statement_set_sql_query(stmt, sql.clone())
                .await
                .unwrap();
            driver
                .statement_set_option(stmt, "TIMEZONE".into(), Setting::String("UTC".into()))
                .await
                .unwrap();
            let mut initial_parameters = json!({ "TIMEZONE": "UTC" });
            if let (Some(setting), Some(tag)) = (setting, &tag) {
                driver
                    .statement_set_option(stmt, "QUERY_TAG".into(), setting)
                    .await
                    .unwrap();
                initial_parameters["QUERY_TAG"] = tag.clone();
            }

            let ExecuteQueryResult::Single { info, .. } = driver
                .statement_execute_query(None, stmt, None, None, None, None)
                .await
                .expect("statement PUT must finish after refreshing stage credentials")
            else {
                panic!("PUT must return one result set");
            };

            fixture
                .assert_requests(
                    payload,
                    (&sql, Some(&initial_parameters)),
                    (&sql, tag.map(|tag| json!({ "QUERY_TAG": tag })).as_ref()),
                )
                .await;
            driver.result_set_release(info.handle).unwrap();
            driver.statement_release(stmt).unwrap();
            driver.connection_release(fixture.conn_handle).unwrap();
        }
    }

    #[tokio::test]
    async fn upload_stream_chunk_rejects_unknown_handle() {
        let driver = DatabaseDriverV1::new();
        let result = driver
            .connection_upload_stream_chunk(bogus_handle(), b"data".to_vec())
            .await;
        assert!(result.is_err(), "unknown upload handle must be rejected");
    }

    // `block_in_place` panics on a current-thread runtime; match production.
    #[tokio::test(flavor = "multi_thread")]
    async fn upload_stream_chunk_appends_to_the_session_buffer() {
        let driver = DatabaseDriverV1::new();
        let conn_handle = register_bare_connection(&driver);
        let upload_handle = driver
            .connection_upload_stream_begin(conn_handle, "PUT file://x @s".into(), None)
            .await
            .unwrap();

        driver
            .connection_upload_stream_chunk(upload_handle, b"hello ".to_vec())
            .await
            .unwrap();
        driver
            .connection_upload_stream_chunk(upload_handle, b"world".to_vec())
            .await
            .unwrap();

        let session = driver.upload_streams.get_obj(upload_handle).unwrap();
        let buffer = session.buffer.lock().await;
        assert!(matches!(&*buffer, SpooledBuffer::Mem(b) if b == b"hello world"));
    }

    // Same reason as above: `block_in_place` needs a multi-thread runtime.
    #[tokio::test(flavor = "multi_thread")]
    async fn upload_stream_chunk_spills_to_disk_past_the_injected_threshold() {
        // Registering the session directly with a small `spill_threshold`
        // exercises the mem-to-file flip without allocating 128 MiB.
        let driver = DatabaseDriverV1::new();
        let conn_handle = register_bare_connection(&driver);
        let upload_handle = driver.upload_streams.add_handle(UploadStreamSession {
            conn_handle,
            target: UploadStreamTarget::Sql {
                sql: "PUT file://x @s".into(),
                query_tag: None,
            },
            buffer: Mutex::new(SpooledBuffer::default()),
            spill_threshold: 16,
        });

        // Varying chunk sizes, crossing the 16-byte threshold partway through.
        let chunks: Vec<Vec<u8>> = (0u8..10).map(|i| vec![i; (i as usize % 5) + 1]).collect();
        let expected: Vec<u8> = chunks.iter().flatten().copied().collect();
        for chunk in &chunks {
            driver
                .connection_upload_stream_chunk(upload_handle, chunk.clone())
                .await
                .unwrap();
        }

        let session = driver.upload_streams.get_obj(upload_handle).unwrap();
        let buffer = {
            let mut guard = session.buffer.lock().await;
            std::mem::take(&mut *guard)
        };
        assert!(
            matches!(buffer, SpooledBuffer::File(_)),
            "expected the session buffer to have spilled to disk given the small threshold"
        );

        let (source, _temp_path) = buffer.into_source();
        match source {
            ByteSource::Path(path) => {
                let contents = std::fs::read(&path).unwrap();
                assert_eq!(contents, expected);
            }
            ByteSource::Bytes(_) => panic!("expected ByteSource::Path after spilling to disk"),
        }
    }

    #[tokio::test]
    async fn upload_stream_abort_rejects_unknown_handle() {
        let driver = DatabaseDriverV1::new();
        let result = driver.connection_upload_stream_abort(bogus_handle()).await;
        assert!(result.is_err(), "unknown upload handle must be rejected");
    }

    #[tokio::test]
    async fn upload_stream_abort_deregisters_the_session() {
        let driver = DatabaseDriverV1::new();
        let conn_handle = register_bare_connection(&driver);
        let upload_handle = driver
            .connection_upload_stream_begin(conn_handle, "PUT file://x @s".into(), None)
            .await
            .unwrap();

        driver
            .connection_upload_stream_abort(upload_handle)
            .await
            .unwrap();

        assert!(
            driver.upload_streams.get_obj(upload_handle).is_none(),
            "session must be deregistered after abort"
        );
        // Aborting twice must fail — the session is already gone.
        assert!(
            driver
                .connection_upload_stream_abort(upload_handle)
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn connection_release_reaps_only_that_connections_upload_sessions() {
        let driver = DatabaseDriverV1::new();
        let released_conn = register_bare_connection(&driver);
        let other_conn = register_bare_connection(&driver);
        let released_upload = driver
            .connection_upload_stream_begin(released_conn, "PUT file://x @s".into(), None)
            .await
            .unwrap();
        let other_upload = driver
            .connection_upload_stream_begin(other_conn, "PUT file://x @s".into(), None)
            .await
            .unwrap();

        driver.connection_release(released_conn).unwrap();

        assert!(driver.upload_streams.get_obj(released_upload).is_none());
        assert!(driver.upload_streams.get_obj(other_upload).is_some());
    }

    #[tokio::test]
    async fn upload_stream_finish_rejects_unknown_handle() {
        let driver = DatabaseDriverV1::new();
        let result = driver
            .connection_upload_stream_finish(None, bogus_handle())
            .await;
        assert!(result.is_err(), "unknown upload handle must be rejected");
    }

    // Calls `connection_upload_stream_chunk` below — requires a multi-thread
    // runtime (see `block_in_place` above).
    #[tokio::test(flavor = "multi_thread")]
    async fn upload_stream_finish_deregisters_the_session_even_on_failure() {
        // A bare `Connection::new()` has no transport, so the upload is
        // guaranteed to fail — this only checks that `finish` still
        // deregisters the handle regardless.
        let driver = DatabaseDriverV1::new();
        let conn_handle = register_bare_connection(&driver);
        let upload_handle = driver
            .connection_upload_stream_begin(conn_handle, "PUT file://x @s".into(), None)
            .await
            .unwrap();
        driver
            .connection_upload_stream_chunk(upload_handle, b"payload".to_vec())
            .await
            .unwrap();

        let result = driver
            .connection_upload_stream_finish(None, upload_handle)
            .await;
        assert!(
            result.is_err(),
            "a never-connected Connection cannot complete the GS round trip"
        );
        assert!(
            driver.upload_streams.get_obj(upload_handle).is_none(),
            "session must be deregistered by finish even when the upload itself fails"
        );
    }

    // Sequential version of the race test below. Can't distinguish fixed vs.
    // buggy code by itself (get_obj already returns None either way by the
    // second call) — it just pins the exact "handle not found" message.
    #[tokio::test(flavor = "multi_thread")]
    async fn upload_stream_finish_rejects_a_second_finish_on_the_same_handle() {
        let driver = DatabaseDriverV1::new();
        let conn_handle = register_bare_connection(&driver);
        let upload_handle = driver
            .connection_upload_stream_begin(conn_handle, "PUT file://x @s".into(), None)
            .await
            .unwrap();
        driver
            .connection_upload_stream_chunk(upload_handle, b"payload".to_vec())
            .await
            .unwrap();

        // Fails for lack of transport, but still deregisters the session.
        let _ = driver
            .connection_upload_stream_finish(None, upload_handle)
            .await;

        let second = driver
            .connection_upload_stream_finish(None, upload_handle)
            .await;
        // `ResultSetInfo` (the `Ok` type) isn't `Debug`, so match rather than
        // `expect_err`.
        let err = match second {
            Ok(_) => panic!("a second finish on an already-finished handle must fail"),
            Err(e) => e,
        };
        assert!(
            err.to_string().contains("Upload stream handle not found"),
            "expected the same \"handle not found\" rejection abort gives its \
             loser, got: {err}"
        );
    }

    // Regression test: concurrent `finish` calls on the same handle must not
    // all fall through to drain-and-upload. `delete_handle` is
    // first-caller-wins, so at most one racer can see `true`; losers must
    // bail with "handle not found" instead of draining an already-taken buffer.
    //
    // Many racers + a `Barrier` best-effort widen the race window on a real
    // multi-thread runtime, without adding a synchronization seam to
    // production code (rule 1, code-review-design-discipline.md). The
    // invariant asserted — at most one racer proceeds past delete_handle —
    // holds regardless of whether the window is actually hit on a given run.
    #[tokio::test(flavor = "multi_thread")]
    async fn upload_stream_finish_race_only_one_caller_proceeds_past_delete() {
        const RACERS: usize = 16;

        let driver = Arc::new(DatabaseDriverV1::new());
        let conn_handle = register_bare_connection(&driver);
        let upload_handle = driver
            .connection_upload_stream_begin(conn_handle, "PUT file://x @s".into(), None)
            .await
            .unwrap();
        driver
            .connection_upload_stream_chunk(upload_handle, b"payload".to_vec())
            .await
            .unwrap();

        let barrier = Arc::new(tokio::sync::Barrier::new(RACERS));
        let mut tasks = Vec::with_capacity(RACERS);
        for _ in 0..RACERS {
            let driver = Arc::clone(&driver);
            let barrier = Arc::clone(&barrier);
            tasks.push(tokio::spawn(async move {
                barrier.wait().await;
                driver
                    .connection_upload_stream_finish(None, upload_handle)
                    .await
            }));
        }

        let mut errors = Vec::with_capacity(RACERS);
        for task in tasks {
            // `ResultSetInfo` (the `Ok` type) isn't `Debug`, so match rather
            // than `expect_err`.
            match task.await.expect("racer task must not panic") {
                Ok(_) => panic!("a never-connected Connection cannot complete the GS round trip"),
                Err(e) => errors.push(e.to_string()),
            }
        }

        let proceeded = errors
            .iter()
            .filter(|e| !e.contains("Upload stream handle not found"))
            .count();
        assert_eq!(
            proceeded, 1,
            "exactly one of {RACERS} racing finishes may proceed past the \
             delete_handle check to attempt the upload (the rest must be \
             rejected as \"handle not found\"); got {proceeded} that \
             proceeded: {errors:?}"
        );
    }
    /// Feeds `items` into a fresh mpsc channel one at a time, standing in for
    /// the real cloud producer/pipeline task, so the bookkeeping tests below
    /// (leftover splitting, eof detection, error propagation) run without a
    /// live GS + cloud round trip.
    fn spawn_fake_download_producer(
        items: Vec<Result<Vec<u8>, file_manager::FileManagerError>>,
    ) -> (
        tokio::sync::mpsc::Receiver<Result<Vec<u8>, file_manager::FileManagerError>>,
        tokio::task::JoinHandle<()>,
    ) {
        let (tx, rx) = tokio::sync::mpsc::channel(8);
        let task = tokio::spawn(async move {
            for item in items {
                if tx.send(item).await.is_err() {
                    break;
                }
            }
        });
        (rx, task)
    }

    /// Registers a `DownloadStream` backed by `spawn_fake_download_producer`,
    /// mirroring what `download_stream_begin` does after a successful
    /// `open_s3_download_stream`. `conn_handle` need not be registered with
    /// `driver.connections` — most callers here don't look it up. Unlike
    /// production's two tasks, one fake task's abort handle backs both
    /// `DownloadAborter` slots, which is harmless since aborting an
    /// already-finished task is a no-op.
    fn register_download_session(
        driver: &DatabaseDriverV1,
        conn_handle: Handle,
        items: Vec<Result<Vec<u8>, file_manager::FileManagerError>>,
    ) -> Handle {
        let (rx, task) = spawn_fake_download_producer(items);
        let abort_handle = task.abort_handle();
        let stream = DownloadStream::new(
            conn_handle,
            DownloadAborter {
                producer: Some(abort_handle.clone()),
                pipeline: abort_handle,
            },
            rx,
            crate::governor::Governor::new().register_command(32),
        );
        driver.download_streams.add_handle(stream)
    }

    #[tokio::test]
    async fn download_stream_begin_rejects_unknown_connection() {
        let driver = DatabaseDriverV1::new();
        let result = driver
            .download_stream_begin(
                None,
                bogus_handle(),
                "@my_stage".into(),
                "data.csv".into(),
                false,
            )
            .await;
        assert!(
            result.is_err(),
            "unknown connection handle must be rejected before any GS round trip"
        );
    }

    #[tokio::test]
    async fn xp_download_stream_reads_the_stage_file_an_xp_get_names() {
        use crate::apis::database_driver_v1::xp_stage_test_support::{
            StageBackend, xp_stage_driver,
        };
        let backend = Arc::new(StageBackend::new("[]", b"bytes"));
        let (driver, conn) = xp_stage_driver(Default::default(), Arc::clone(&backend));
        for stage_name in ["'@st/dir'", "st/dir", "@st/dir/", "'@st/it\\'s'"] {
            let (handle, total_len) = driver
                .download_stream_begin(None, conn, stage_name.into(), "f.csv".into(), false)
                .await
                .expect("open an XP download stream");
            assert_eq!(total_len, Some(5));
            driver
                .download_stream_close(handle)
                .await
                .expect("close the stream");
        }
        assert_eq!(
            backend.download_sources(),
            [
                "@st/dir/f.csv",
                "@st/dir/f.csv",
                "@st/dir/f.csv",
                "@st/it's/f.csv"
            ]
        );
    }

    #[tokio::test]
    async fn cancelling_while_the_xp_backend_reads_reports_cancelled() {
        use crate::apis::database_driver_v1::xp_stage_test_support::{
            StageBackend, xp_stage_driver,
        };
        let backend = Arc::new(StageBackend {
            hang_downloads: true,
            ..StageBackend::new("[]", b"")
        });
        let (driver, conn) = xp_stage_driver(Default::default(), Arc::clone(&backend));
        let token = tokio_util::sync::CancellationToken::new();
        let operation_ctx = OperationCtx::from_registered(1, token.clone());

        let begin = driver.download_stream_begin(
            Some(&operation_ctx),
            conn,
            "@st".into(),
            "f.csv".into(),
            false,
        );
        let cancel_once_the_backend_reads = async {
            while backend.download_sources().is_empty() {
                tokio::task::yield_now().await;
            }
            token.cancel();
        };
        let (result, ()) = tokio::join!(begin, cancel_once_the_backend_reads);

        let err = result.expect_err("a cancelled open must not return a stream");
        assert_eq!(err.kind(), super::super::ErrorKind::Cancelled);
        assert!(
            driver.download_streams.drain_matching(|_| true).is_empty(),
            "a cancelled open must register no session"
        );
    }

    #[tokio::test]
    async fn download_stream_chunk_rejects_unknown_handle() {
        let driver = DatabaseDriverV1::new();
        let result = driver.download_stream_chunk(bogus_handle(), 16).await;
        assert!(result.is_err(), "unknown download handle must be rejected");
    }

    #[tokio::test]
    async fn download_stream_close_rejects_unknown_handle() {
        let driver = DatabaseDriverV1::new();
        let result = driver.download_stream_close(bogus_handle()).await;
        assert!(result.is_err(), "unknown download handle must be rejected");
    }

    #[tokio::test]
    async fn download_stream_chunk_splits_a_single_chunk_across_calls() {
        let driver = DatabaseDriverV1::new();
        let handle =
            register_download_session(&driver, bogus_handle(), vec![Ok(b"hello world".to_vec())]);

        // First call asks for fewer bytes than the chunk holds — the
        // remainder must be buffered in `leftover`, not dropped, and `eof`
        // must not fire while bytes remain.
        let (first, eof) = driver.download_stream_chunk(handle, 5).await.unwrap();
        assert_eq!(first, b"hello");
        assert!(!eof, "bytes remain in leftover; eof must not fire yet");

        // Second call drains the leftover plus observes the channel close.
        let (second, eof) = driver.download_stream_chunk(handle, 100).await.unwrap();
        assert_eq!(second, b" world");
        assert!(
            eof,
            "channel closed with no leftover remaining; eof must fire"
        );
    }

    #[tokio::test]
    async fn download_stream_chunk_reassembles_multiple_producer_chunks() {
        let driver = DatabaseDriverV1::new();
        let handle = register_download_session(
            &driver,
            bogus_handle(),
            vec![
                Ok(b"foo".to_vec()),
                Ok(b"bar".to_vec()),
                Ok(b"baz".to_vec()),
            ],
        );

        // A single call with a generous max_len must pull chunks off the
        // channel until it hits eof, not stop at the first one.
        let (all, eof) = driver.download_stream_chunk(handle, 100).await.unwrap();
        assert_eq!(all, b"foobarbaz");
        assert!(eof);
    }

    #[tokio::test]
    async fn download_stream_chunk_non_positive_max_len_is_a_no_op_peek() {
        let driver = DatabaseDriverV1::new();
        let handle =
            register_download_session(&driver, bogus_handle(), vec![Ok(b"hello".to_vec())]);

        let (out, eof) = driver.download_stream_chunk(handle, 0).await.unwrap();
        assert!(out.is_empty(), "max_len <= 0 must consume no bytes");
        assert!(!eof, "nothing has been pulled off the channel yet");
    }

    #[tokio::test]
    async fn download_stream_chunk_propagates_a_terminal_producer_error() {
        let driver = DatabaseDriverV1::new();
        let io_err = file_manager::FileManagerError::Io {
            source: std::io::Error::other("simulated producer failure"),
            location: snafu::Location::default(),
        };
        let handle = register_download_session(
            &driver,
            bogus_handle(),
            vec![Ok(b"partial".to_vec()), Err(io_err)],
        );

        // The good chunk ahead of the error is delivered first...
        let (first, eof) = driver.download_stream_chunk(handle, 7).await.unwrap();
        assert_eq!(first, b"partial");
        assert!(!eof);

        // ...then the terminal error surfaces on the next call, and the
        // session is marked done so a caller that retries doesn't hang.
        let result = driver.download_stream_chunk(handle, 100).await;
        assert!(
            result.is_err(),
            "a terminal producer error must surface as an Err, not a truncated Ok"
        );
    }

    #[tokio::test]
    async fn download_stream_close_deregisters_and_aborts_the_task() {
        let driver = DatabaseDriverV1::new();
        // Both the producer and the pipeline are made to never finish on
        // their own — `close` must abort both rather than waiting either
        // out, since aborting only one would leave the other parked forever
        // (see `DownloadAborter`'s doc comment).
        let (_tx_keep_alive, rx) =
            tokio::sync::mpsc::channel::<Result<Vec<u8>, file_manager::FileManagerError>>(8);
        let producer_task = tokio::spawn(async {
            std::future::pending::<()>().await;
        });
        let pipeline_task = tokio::spawn(async {
            std::future::pending::<()>().await;
        });
        let producer_abort = producer_task.abort_handle();
        let pipeline_abort = pipeline_task.abort_handle();
        let stream = DownloadStream::new(
            bogus_handle(),
            DownloadAborter {
                producer: Some(producer_abort.clone()),
                pipeline: pipeline_abort.clone(),
            },
            rx,
            crate::governor::Governor::new().register_command(32),
        );
        let handle = driver.download_streams.add_handle(stream);

        driver.download_stream_close(handle).await.unwrap();

        assert!(
            driver.download_streams.get_obj(handle).is_none(),
            "session must be deregistered after close"
        );
        // `abort()` schedules cancellation; give the runtime a bounded number
        // of yields to actually observe it rather than asserting instantly.
        for _ in 0..1000 {
            if producer_abort.is_finished() && pipeline_abort.is_finished() {
                break;
            }
            tokio::task::yield_now().await;
        }
        assert!(
            producer_abort.is_finished(),
            "close must abort the still-pending producer task, not just deregister it"
        );
        assert!(
            pipeline_abort.is_finished(),
            "close must abort the still-pending pipeline task, not just deregister it"
        );
        // Closing twice must fail — the session is already gone.
        assert!(driver.download_stream_close(handle).await.is_err());
    }

    async fn wait_until(mut cond: impl FnMut() -> bool) {
        let start = tokio::time::Instant::now();
        while !cond() {
            assert!(
                start.elapsed() < std::time::Duration::from_secs(2),
                "timed out waiting for governor condition"
            );
            tokio::task::yield_now().await;
        }
    }

    fn pending_download_stream(
        conn_handle: Handle,
        transfer: TransferOp,
        producer: tokio::task::AbortHandle,
        pipeline: tokio::task::AbortHandle,
    ) -> DownloadStream {
        let (_tx, rx) =
            tokio::sync::mpsc::channel::<Result<Vec<u8>, file_manager::FileManagerError>>(8);
        DownloadStream::new(
            conn_handle,
            DownloadAborter {
                producer: Some(producer),
                pipeline,
            },
            rx,
            transfer,
        )
    }

    #[tokio::test]
    async fn download_stream_close_releases_registration() {
        use crate::governor::{AcquireError, Governor, RequestKind};

        let governor = Governor::try_with_capacity(1).expect("test capacity");
        let driver = DatabaseDriverV1::new();
        let holder = governor.register_command(32);
        let stream_op = governor.register_command(32);
        let _hold = holder.acquire(RequestKind::WholeObjectPut).await.unwrap();
        let queued = tokio::spawn(stream_op.acquire(RequestKind::WholeObjectPut));
        wait_until(|| governor.queued() == 1).await;

        let producer = tokio::spawn(std::future::pending::<()>());
        let pipeline = tokio::spawn(std::future::pending::<()>());
        let handle = driver.download_streams.add_handle(pending_download_stream(
            bogus_handle(),
            stream_op,
            producer.abort_handle(),
            pipeline.abort_handle(),
        ));
        driver.download_stream_close(handle).await.unwrap();

        assert_eq!(queued.await.expect("join").map(|_| ()), Err(AcquireError));
        assert_eq!(governor.queued(), 0);
    }

    #[tokio::test]
    async fn download_stream_close_aborts_producer_so_queued_permits_progress() {
        use crate::governor::{Governor, RequestKind};

        let governor = Governor::try_with_capacity(1).expect("test capacity");
        let driver = DatabaseDriverV1::new();
        let stream_op = governor.register_command(32);
        let permit = stream_op
            .acquire(RequestKind::WholeObjectPut)
            .await
            .unwrap();
        let producer = tokio::spawn(async move {
            let _permit = permit;
            std::future::pending::<()>().await;
        });
        let pipeline = tokio::spawn(std::future::pending::<()>());
        let other = governor.register_command(32);
        let queued = tokio::spawn(other.acquire(RequestKind::WholeObjectPut));
        wait_until(|| governor.queued() == 1).await;

        let handle = driver.download_streams.add_handle(pending_download_stream(
            bogus_handle(),
            stream_op,
            producer.abort_handle(),
            pipeline.abort_handle(),
        ));
        driver.download_stream_close(handle).await.unwrap();

        let granted = tokio::time::timeout(std::time::Duration::from_millis(200), queued)
            .await
            .expect("queued acquire must complete after close aborts the producer")
            .expect("join")
            .expect("granted");
        assert_eq!(governor.in_flight(), 1);
        drop(granted);
        assert_eq!(governor.in_flight(), 0);
    }

    #[tokio::test]
    async fn reap_aborts_download_so_queued_permits_progress() {
        use crate::governor::{Governor, RequestKind};

        let governor = Governor::try_with_capacity(1).expect("test capacity");
        let driver = DatabaseDriverV1::new();
        let conn = bogus_handle();
        let stream_op = governor.register_command(32);
        let permit = stream_op
            .acquire(RequestKind::WholeObjectPut)
            .await
            .unwrap();
        let producer = tokio::spawn(async move {
            let _permit = permit;
            std::future::pending::<()>().await;
        });
        let pipeline = tokio::spawn(std::future::pending::<()>());
        let other = governor.register_command(32);
        let queued = tokio::spawn(other.acquire(RequestKind::WholeObjectPut));
        wait_until(|| governor.queued() == 1).await;

        let _handle = driver.download_streams.add_handle(pending_download_stream(
            conn,
            stream_op,
            producer.abort_handle(),
            pipeline.abort_handle(),
        ));
        driver.reap_connection_streams(conn);

        let granted = tokio::time::timeout(std::time::Duration::from_millis(200), queued)
            .await
            .expect("queued acquire must complete after reap aborts the producer")
            .expect("join")
            .expect("granted");
        assert_eq!(governor.in_flight(), 1);
        drop(granted);
        assert_eq!(governor.in_flight(), 0);
    }

    type ChunkSender = tokio::sync::mpsc::Sender<Result<Vec<u8>, file_manager::FileManagerError>>;

    /// Registers a session whose producer and pipeline never finish on their
    /// own, returning the handle, the sender feeding it, and the pipeline's
    /// abort handle.
    fn register_open_download_session(
        driver: &DatabaseDriverV1,
    ) -> (Handle, ChunkSender, tokio::task::AbortHandle) {
        let (tx, rx) = tokio::sync::mpsc::channel(8);
        let producer = tokio::spawn(std::future::pending::<()>()).abort_handle();
        let pipeline = tokio::spawn(std::future::pending::<()>()).abort_handle();
        let stream = DownloadStream::new(
            bogus_handle(),
            DownloadAborter {
                producer: Some(producer),
                pipeline: pipeline.clone(),
            },
            rx,
            crate::governor::Governor::new().register_command(32),
        );
        (driver.download_streams.add_handle(stream), tx, pipeline)
    }

    #[tokio::test]
    async fn a_read_dropped_while_holding_the_session_ends_the_stream() {
        let driver = DatabaseDriverV1::new();
        let (handle, tx, pipeline) = register_open_download_session(&driver);
        tx.send(Ok(b"lost".to_vec())).await.unwrap();

        let dropped = tokio::time::timeout(
            std::time::Duration::from_millis(50),
            driver.download_stream_chunk(handle, 100),
        )
        .await;
        assert!(
            dropped.is_err(),
            "the read must still be waiting for more bytes when it is dropped"
        );

        tx.send(Ok(b"after".to_vec())).await.unwrap();
        let error = driver
            .download_stream_chunk(handle, 100)
            .await
            .expect_err("a read after an interrupted one must fail rather than skip bytes");
        assert!(
            error
                .to_string()
                .contains("an earlier read stopped before it finished"),
            "unexpected error: {error}"
        );
        for _ in 0..1000 {
            if pipeline.is_finished() {
                break;
            }
            tokio::task::yield_now().await;
        }
        assert!(
            pipeline.is_finished(),
            "an interrupted read must abort the download"
        );
        driver.download_stream_close(handle).await.unwrap();
    }

    #[tokio::test]
    async fn a_read_dropped_while_waiting_for_the_session_leaves_the_stream_readable() {
        let driver = DatabaseDriverV1::new();
        let (handle, tx, _pipeline) = register_open_download_session(&driver);
        let stream = driver.download_streams.get_obj(handle).unwrap();

        let held = stream.session.lock().await;
        let dropped = tokio::time::timeout(
            std::time::Duration::from_millis(50),
            driver.download_stream_chunk(handle, 100),
        )
        .await;
        assert!(dropped.is_err(), "the read must be waiting for the session");
        drop(held);

        tx.send(Ok(b"intact".to_vec())).await.unwrap();
        drop(tx);
        let (data, eof) = driver.download_stream_chunk(handle, 100).await.unwrap();
        assert_eq!(data, b"intact");
        assert!(eof);
    }

    #[tokio::test]
    async fn download_stream_chunk_reassembles_across_many_small_round_trips() {
        let driver = DatabaseDriverV1::new();
        let handle = register_download_session(
            &driver,
            bogus_handle(),
            vec![
                Ok(b"ab".to_vec()),
                Ok(b"cde".to_vec()),
                Ok(b"f".to_vec()),
                Ok(b"ghij".to_vec()),
            ],
        );

        // Pull "abcdefghij" back out via small, irregular max_len calls that
        // never line up with the producer's chunk boundaries above — unlike
        // the single-split test, this exercises `leftover` surviving more
        // than one carry-over within a single payload.
        let mut collected = Vec::new();
        let mut eof = false;
        for max_len in [1, 3, 2, 100] {
            assert!(!eof, "must not need another call after eof already fired");
            let (bytes, hit_eof) = driver.download_stream_chunk(handle, max_len).await.unwrap();
            collected.extend_from_slice(&bytes);
            eof = hit_eof;
        }
        assert_eq!(collected, b"abcdefghij");
        assert!(eof, "the full payload must be drained by the last call");
    }

    #[test]
    fn resolve_download_target_rejects_a_server_side_failure_with_the_gs_message() {
        let response = query_response::Response {
            success: false,
            code: None,
            message: Some("Stage 'MISSING_STAGE' does not exist".to_string()),
            data: query_response::Data::default(),
        };

        match resolve_download_target(
            response,
            "data.csv",
            PutGetResultsetFlavor::Python,
            false,
            false,
            &file_manager::StageTransport::for_test(),
        ) {
            Err(ApiError::InvalidArgument { argument, .. }) => {
                assert_eq!(argument, "Stage 'MISSING_STAGE' does not exist");
            }
            other => panic!("expected InvalidArgument echoing the GS message, got {other:?}"),
        }
    }

    #[test]
    fn resolve_download_target_defaults_the_rejection_message_when_gs_omits_one() {
        let response = query_response::Response {
            success: false,
            code: None,
            message: None,
            data: query_response::Data::default(),
        };

        match resolve_download_target(
            response,
            "data.csv",
            PutGetResultsetFlavor::Python,
            false,
            false,
            &file_manager::StageTransport::for_test(),
        ) {
            Err(ApiError::InvalidArgument { argument, .. }) => {
                assert_eq!(argument, "GET command rejected by server");
            }
            other => panic!("expected the default rejection message, got {other:?}"),
        }
    }

    #[test]
    fn resolve_download_target_rejects_a_response_with_no_source_locations() {
        // Hits `to_file_download_data`'s `MissingParameter("source locations")` check,
        // which `is_missing_source_locations()` maps to `RemoteFileNotFound`. The no-match
        // arm of `select_requested_source` maps to the same error but is unreachable through
        // this entry point, since the check above fires first.
        let response = query_response::Response {
            success: true,
            code: None,
            message: None,
            data: query_response::Data::default(),
        };

        match resolve_download_target(
            response,
            "data.csv",
            PutGetResultsetFlavor::Python,
            false,
            false,
            &file_manager::StageTransport::for_test(),
        ) {
            Err(ApiError::QueryResponseProcess { source, .. }) => {
                assert!(
                    matches!(
                        source.as_ref(),
                        QueryResponseProcessingError::RemoteFileNotFound { .. }
                    ),
                    "missing src_locations must map to RemoteFileNotFound, got {source:?}"
                );
            }
            other => panic!("expected QueryResponseProcess(RemoteFileNotFound), got {other:?}"),
        }
    }

    fn locations(names: &[&str]) -> Vec<String> {
        names.iter().map(|name| name.to_string()).collect()
    }

    #[test]
    fn select_requested_source_picks_the_exact_file_among_prefix_siblings() {
        let sources = locations(&[
            "dir/test_file",
            "dir/test_file.csv",
            "dir/test_file.gz",
            "dir/test_file.csv.gz",
        ]);

        for (index, requested) in [
            "dir/test_file",
            "dir/test_file.csv",
            "dir/test_file.gz",
            "dir/test_file.csv.gz",
        ]
        .into_iter()
        .enumerate()
        {
            assert_eq!(
                select_requested_source(&sources, requested).unwrap(),
                index,
                "{requested}"
            );
        }
    }

    #[test]
    fn select_requested_source_matches_by_file_name_when_directories_differ() {
        let sources = locations(&["branches/main/data.csv"]);

        assert_eq!(select_requested_source(&sources, "data.csv").unwrap(), 0);
    }

    #[test]
    fn select_requested_source_reports_not_found_when_only_prefix_siblings_exist() {
        let sources = locations(&["dir/data.csv.gz", "dir/data.csv.bak", "dir/DATA.CSV"]);

        let error = select_requested_source(&sources, "dir/data.csv").unwrap_err();

        assert!(
            matches!(
                error,
                QueryResponseProcessingError::RemoteFileNotFound { .. }
            ),
            "expected RemoteFileNotFound, got {error:?}"
        );
    }

    #[test]
    fn select_requested_source_rejects_more_than_one_file_with_the_requested_name() {
        let sources = locations(&["a/data.csv", "b/data.csv.gz", "b/data.csv"]);

        let error = select_requested_source(&sources, "data.csv").unwrap_err();

        match &error {
            QueryResponseProcessingError::AmbiguousRemoteFile {
                file_name, matches, ..
            } => {
                assert_eq!(file_name, "data.csv");
                assert_eq!(matches, &locations(&["a/data.csv", "b/data.csv"]));
            }
            other => panic!("expected AmbiguousRemoteFile, got {other:?}"),
        }
        assert_eq!(
            error.to_string(),
            "There are more than one file matching data.csv: a/data.csv,b/data.csv"
        );
    }

    #[test]
    fn resolve_download_target_uses_the_presigned_url_of_the_selected_file() {
        let data: query_response::Data = serde_json::from_value(serde_json::json!({
            "src_locations": ["dir/f.csv.gz", "dir/f.csv"],
            "stageInfo": {
                "locationType": "GCS",
                "location": "bucket/prefix/",
                "creds": {},
                "region": "us-central1"
            },
            "localLocation": "/tmp/dl",
            "presignedUrls": ["url-for-gz", "url-for-csv"]
        }))
        .unwrap();
        let response = query_response::Response {
            success: true,
            code: None,
            message: None,
            data,
        };

        let resolved = resolve_download_target(
            response,
            "dir/f.csv",
            PutGetResultsetFlavor::Python,
            false,
            false,
            &file_manager::StageTransport::for_test(),
        )
        .unwrap();

        assert_eq!(resolved.src_location, "dir/f.csv");
        assert_eq!(resolved.presigned_url.as_deref(), Some("url-for-csv"));
    }

    fn gcs_http_download(status_code: u16) -> file_manager::FileManagerError {
        file_manager::FileManagerError::GcsDownload {
            source: file_manager::GcsDownloadError::GcsHttp {
                status_code,
                body: "Not Found".to_owned(),
                location: snafu::Location::new(file!(), line!(), 0),
            },
            location: snafu::Location::new(file!(), line!(), 0),
        }
    }

    #[test]
    fn open_download_stream_maps_gcs_404_to_remote_file_not_found() {
        match map_open_download_stream_error(gcs_http_download(404)) {
            ApiError::QueryResponseProcess { source, .. } => {
                assert!(
                    matches!(
                        source.as_ref(),
                        QueryResponseProcessingError::RemoteFileNotFound { .. }
                    ),
                    "GCS download HTTP 404 must map to RemoteFileNotFound, got {source:?}"
                );
            }
            other => panic!("expected QueryResponseProcess(RemoteFileNotFound), got {other:?}"),
        }
    }

    #[test]
    fn open_download_stream_maps_gcs_403_to_invalid_argument() {
        match map_open_download_stream_error(gcs_http_download(403)) {
            ApiError::InvalidArgument { argument, .. } => {
                assert!(
                    argument.starts_with("Failed to open download stream:"),
                    "GCS download HTTP 403 must stay InvalidArgument, got {argument}"
                );
            }
            other => panic!("expected InvalidArgument for GCS 403, got {other:?}"),
        }
    }
}
