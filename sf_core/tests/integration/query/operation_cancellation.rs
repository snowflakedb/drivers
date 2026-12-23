//! End-to-end proof that an operation handle cancels an in-flight RPC across
//! threads, now that cancellation is observed inside the per-RPC dispatch rather
//! than raced at the protobuf transport.
//!
//! What this pins that the unit tests cannot:
//!
//! * the cancel arrives from a **plain OS thread** with no tokio runtime, the
//!   way `SQLCancel` / `Statement.cancel()` / a signal handler would;
//! * it reaches an RPC genuinely parked on network I/O (`login-request`), not a
//!   ready-made future;
//! * the caller gets `ERROR_KIND_CANCELLED` **without** waiting for the server,
//!   which is the whole point of cancelling.
//!
//! Every wait here is bounded: the mock deliberately never answers, so an
//! unbounded wait would hang the suite rather than fail it.

use prost::Message as _;
use proto_utils::{CancellableTransport, ProtoError, Transport};
use sf_core::config::ParamKey;
use sf_core::config::param_names;
use sf_core::protobuf::apis::RustTransport;
use sf_core::protobuf::generated::database_driver_v1::{
    CancellationAbortOutcome, ChunkFormat, ConfigSetting, ConnectionAbortQueryRequest,
    ConnectionCloseRequest, ConnectionCloseResponse, ConnectionCommitRequest,
    ConnectionDownloadStreamBeginRequest, ConnectionDownloadStreamBeginResponse,
    ConnectionDownloadStreamChunkRequest, ConnectionDownloadStreamCloseRequest,
    ConnectionDownloadStreamCloseResponse, ConnectionGetObjectsRequest,
    ConnectionGetQueryResultRequest, ConnectionGetQueryStatusRequest,
    ConnectionGetResultSetRequest, ConnectionHandle, ConnectionHeartbeatRequest,
    ConnectionInitRequest, ConnectionInitResponse, ConnectionIsClosedRequest,
    ConnectionIsClosedResponse, ConnectionNewRequest, ConnectionNewResponse,
    ConnectionRollbackRequest, ConnectionSendHttpRequest, ConnectionSetAutocommitRequest,
    ConnectionSetOptionsRequest, ConnectionSetOptionsResponse, ConnectionStageUploadRequest,
    ConnectionTokenRequest, ConnectionUploadStreamBeginRequest,
    ConnectionUploadStreamBeginResponse, ConnectionUploadStreamChunkRequest,
    ConnectionUploadStreamChunkResponse, ConnectionUploadStreamFinishRequest,
    ConnectionUseDatabaseRequest, ConnectionUseSchemaRequest, DatabaseFetchChunkRequest,
    DatabaseInitRequest, DatabaseInitResponse, DatabaseNewRequest, DatabaseNewResponse,
    DriverException, ErrorKind, ExecuteQueryResponse, RemoteChunk, ResultChunk,
    ResultSetGetStreamRequest, StatementExecuteAsyncRequest, StatementExecuteQueryRequest,
    StatementHandle, StatementNewRequest, StatementNewResponse, StatementPrepareRequest,
    StatementSetSqlQueryRequest, StatementSetSqlQueryResponse, TokenRequestType,
    UploadStreamHandle, config_setting, connection_upload_stream_begin_request,
    execute_query_response, result_chunk,
};
use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

/// Upper bound on any wait in this file. Generous enough not to be timing
/// sensitive, small enough that a genuine hang fails the test instead of the
/// suite.
const BOUND: Duration = Duration::from_secs(20);

/// A mock that accepts the login request and then **never answers**, so the only
/// way the call can finish is cancellation.
struct HangingLogin {
    /// Signalled once a request has been read off the wire, so the canceller
    /// knows the operation is genuinely in flight. A plain `std` channel, not a
    /// tokio primitive: the canceller is a bare OS thread with no runtime, which
    /// is exactly the situation being tested.
    request_received: Mutex<SyncSender<()>>,
    /// Every per-connection task spawned by the accept loop, so [`MockServer`]
    /// can abort them too. Each one parks on `pending()` forever and would
    /// otherwise only be reaped when the test's runtime is dropped.
    connections: Mutex<Vec<tokio::task::JoinHandle<()>>>,
}

/// Owns the mock's tasks and aborts **all** of them on drop: the accept loop and
/// every per-connection task it spawned.
///
/// Drop rather than an explicit `abort()` call at the end of each test, so
/// teardown does not depend on the assertions passing — a panicking assertion
/// still unwinds through this. Aborting the accept-loop handle alone would leave
/// the per-connection tasks parked on `pending()`.
struct MockServer {
    listener: tokio::task::JoinHandle<()>,
    state: Arc<HangingLogin>,
}

impl Drop for MockServer {
    fn drop(&mut self) {
        self.listener.abort();
        for conn in self.state.connections.lock().unwrap().drain(..) {
            conn.abort();
        }
    }
}

async fn spawn_hanging_login(state: Arc<HangingLogin>) -> (SocketAddr, MockServer) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let accept_state = state.clone();
    let handle = tokio::spawn(async move {
        loop {
            let Ok((mut stream, _)) = listener.accept().await else {
                break;
            };
            let state = accept_state.clone();
            let conn = tokio::spawn({
                let state = state.clone();
                async move {
                    read_request_head(&mut stream).await;
                    // `try_send` on a rendezvous-free buffered channel never blocks
                    // the runtime; a full/closed channel just means the canceller
                    // already got its signal.
                    let _ = state.request_received.lock().unwrap().try_send(());
                    // Hold the connection open, writing nothing.
                    std::future::pending::<()>().await;
                }
            });
            state.connections.lock().unwrap().push(conn);
        }
    });
    (
        addr,
        MockServer {
            listener: handle,
            state,
        },
    )
}

const SLOW_QUERY: &str = "SELECT COUNT(*) FROM huge_table";
const LOGIN_OK: &str = r#"{"success":true,"data":{"token":"mock_token","masterToken":"mock_master_token","sessionId":12345}}"#;
const ABORT_OK: &str = r#"{"success":true,"data":{}}"#;
const EMPTY_RESULT: &str = r#"{"success":true,"data":{"rowtype":[],"rowset":[],"total":0,"queryId":"01b2-cancel-test","queryResultFormat":"json"}}"#;
/// A query-request answer that GS accepted but which carries no `queryId`, so the
/// caller has nothing to name the query it created with.
const RESULT_WITHOUT_QUERY_ID: &str =
    r#"{"success":true,"data":{"rowtype":[],"rowset":[],"total":0,"queryResultFormat":"json"}}"#;
const CATCH_ALL_OK: &str = r#"{"success":true,"data":{}}"#;

/// A query-request answer with no `rowsetBase64`, so opening its stream has to
/// download the remote chunk before it can return.
fn remote_chunk_result(addr: SocketAddr) -> String {
    format!(
        r#"{{"success":true,"data":{{"rowtype":[],"total":1,"queryId":"01b2-cancel-test","queryResultFormat":"arrow","chunks":[{{"url":"http://{addr}/chunk-hang","rowCount":1,"uncompressedSize":64,"compressedSize":64}}]}}}}"#
    )
}
/// A GET answer for a GCS stage whose presigned URL is `/chunk-hang` on this
/// mock, so opening a download stream parks on the cloud GET.
fn gcs_download_result(addr: SocketAddr) -> String {
    format!(
        r#"{{"success":true,"data":{{"command":"DOWNLOAD","src_locations":["{DOWNLOAD_FILE}"],"stageInfo":{{"locationType":"GCS","location":"test-bucket/prefix/","path":"prefix/","region":"us-central1","creds":{{"GCS_ACCESS_TOKEN":null}},"presignedUrl":null,"endPoint":null}},"localLocation":"/tmp","presignedUrls":["http://{addr}/chunk-hang"]}}}}"#
    )
}
const DOWNLOAD_STAGE: &str = "@cancel_stage";
const DOWNLOAD_FILE: &str = "data.csv";

const UPLOAD_FILE: &str = "data.bin";
const UPLOAD_SQL: &str =
    "PUT file:///tmp/data.bin @cancel_stage AUTO_COMPRESS=FALSE OVERWRITE=TRUE";
/// Bucket of [`s3_upload_result`]'s stage. The S3 client addresses the IP
/// endpoint path-style, so every S3 request target starts with this segment.
const UPLOAD_BUCKET: &str = "cancel-bucket";
const S3_CREATE_MULTIPART_OK: &str = r#"<?xml version="1.0" encoding="UTF-8"?><InitiateMultipartUploadResult xmlns="http://s3.amazonaws.com/doc/2006-03-01/"><Bucket>cancel-bucket</Bucket><Key>data.bin</Key><UploadId>cancel-upload-id</UploadId></InitiateMultipartUploadResult>"#;

/// A PUT answer for an unencrypted S3 stage whose endpoint is this mock. The
/// one-byte `threshold` sends any non-empty upload down the multipart path.
fn s3_upload_result(addr: SocketAddr, src_location: &str) -> String {
    let src_location = serde_json::to_string(src_location).expect("a string encodes as JSON");
    format!(
        r#"{{"success":true,"data":{{"command":"UPLOAD","src_locations":[{src_location}],"stageInfo":{{"locationType":"S3","location":"{UPLOAD_BUCKET}/","path":"","region":"us-east-1","endPoint":"http://{addr}","isClientSideEncrypted":false,"creds":{{"AWS_KEY_ID":"AKIAIOSFODNN7EXAMPLE","AWS_SECRET_KEY":"wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY","AWS_TOKEN":""}}}},"autoCompress":false,"overwrite":true,"sourceCompression":"NONE","threshold":1}}}}"#
    )
}
/// Query id for the finished-query lookups (`connection_get_result_set`,
/// `connection_get_query_status`, `connection_get_query_result`). Must be a
/// syntactically valid UUID: `snowflake_get_query_result` parses it with
/// `Uuid::parse_str(..).expect(..)`, so a placeholder like `"not-a-uuid"` would
/// panic in core rather than reach the network.
const FINISHED_QUERY_ID: &str = "01b2c3d4-0000-4000-8000-000000000001";

/// Relative path the `connection_send_http` test asks for. That RPC forwards
/// whatever path the caller passes, so this is an arbitrary one chosen not to
/// collide with any endpoint the mock matches above it.
const SEND_HTTP_PROBE_PATH: &str = "/api/cancellation-probe";

/// Which request the mock parks on, so the operation under test is genuinely
/// blocked on the network when the cancel arrives.
#[derive(Clone, Copy, PartialEq, Eq)]
enum HangOn {
    /// `POST /queries/v1/query-request` — the execute and prepare paths.
    QueryRequest,
    /// A lookup of an **already-finished** query: `GET /queries/{id}/result`
    /// (`connection_get_result_set`, `connection_get_query_result`) or
    /// `GET /monitoring/queries/{id}` (`connection_get_query_status`). One
    /// variant for all three because each test wants the same thing: park so
    /// only cancellation can end the call.
    FinishedQueryLookup,
    /// [`SEND_HTTP_PROBE_PATH`] — the caller-directed request `connection_send_http`
    /// forwards.
    SendHttpRequest,
    /// `POST /session/token-request` — `connection_request_token`.
    TokenRequest,
    /// `POST /session/heartbeat` — `connection_heartbeat`.
    Heartbeat,
    /// `GET /chunk-hang` — the remote chunk `database_fetch_chunk` downloads.
    ChunkDownload,
    /// `GET /chunk-hang`, answered with headers and [`PARTIAL_BODY`] of a
    /// longer body and then held, so a download stream opens and its reader
    /// parks waiting for the rest.
    ChunkBody,
    /// S3 `UploadPart` — a `PUT` carrying `uploadId` to [`UPLOAD_BUCKET`].
    UploadPart,
    /// `POST /session?delete=true` — `connection_close`. The first one parks; a
    /// later one is answered so a retried close can finish.
    Logout,
    /// `POST /queries/{id}/abort-request` — `connection_abort_query`. Distinct
    /// from `/queries/v1/abort-request`, which is the cancellation cleanup and
    /// is always answered.
    QueryAbort,
    /// [`SEND_HTTP_PROBE_PATH`], parked *after* the response headers are written,
    /// so the caller's `send()` resolves and it blocks reading the body instead.
    /// That is the shape a server which accepted the request and then went quiet
    /// actually produces.
    SendHttpBody,
    /// Nothing — every request is answered, for the no-cancellation control case.
    Nothing,
}

/// True if `target` is a lookup of an already-finished query. Distinct prefixes
/// from `/queries/v1/query-request` and `/queries/v1/abort-request`, so this
/// cannot swallow either.
fn is_finished_query_lookup(target: &str) -> bool {
    target.starts_with("/monitoring/queries/")
        || (target.starts_with("/queries/") && target.ends_with("/result"))
}

/// A mock that logs in successfully and then, unlike [`HangingLogin`], parks on a
/// configurable later request while recording any abort-request that arrives.
///
/// Separate from `HangingLogin` because these tests need the session to exist
/// before the operation under test starts: every one of them acts on a query,
/// which requires a completed login.
struct HangingServer {
    /// Signalled once the request the test is waiting on has been read off the
    /// wire, so the canceller knows the operation is genuinely in flight — and,
    /// for the query-request, that its `requestId` has been published into the
    /// statement's in-flight slot.
    request_received: Mutex<SyncSender<()>>,
    /// The `requestId` query parameter the execute used, so the abort can be
    /// matched against it.
    query_request_id: Mutex<Option<String>>,
    /// Bodies of every `POST /queries/v1/abort-request` received. Asserting on
    /// the count is what pins "exactly one abort per cancelled query".
    abort_bodies: Mutex<Vec<String>>,
    /// Answer the query-request with [`RESULT_WITHOUT_QUERY_ID`] instead of
    /// [`EMPTY_RESULT`]. Orthogonal to [`HangOn`]: this is about *what* is answered,
    /// not where the mock parks.
    omit_query_id: AtomicBool,
    /// Answer the query-request with [`remote_chunk_result`]: an Arrow result with
    /// no inline rows whose only chunk is `/chunk-hang` on this mock. Takes
    /// precedence over [`Self::omit_query_id`].
    remote_chunk_result: AtomicBool,
    /// Answer the query-request with [`gcs_download_result`]: a GET whose
    /// presigned URL is `/chunk-hang` on this mock. Takes precedence over
    /// [`Self::remote_chunk_result`].
    gcs_download_result: AtomicBool,
    /// Answer the query-request with [`s3_upload_result`]. Takes precedence over
    /// [`Self::gcs_download_result`].
    s3_upload_result: AtomicBool,
    /// Local path the [`Self::s3_upload_result`] answer names as its source.
    /// Unset, it is [`UPLOAD_FILE`], which the stream finish needs because it
    /// has no file on disk.
    s3_upload_source: Mutex<Option<String>>,
    /// Targets of every S3 `AbortMultipartUpload` (`DELETE` with `uploadId`).
    s3_multipart_aborts: Mutex<Vec<String>>,
    /// Record each S3 `AbortMultipartUpload` and then never answer it, so the
    /// cleanup that issued it stays in flight for as long as the caller's
    /// `cleanup_wait` allows.
    hang_multipart_abort: AtomicBool,
    /// Record the cancellation cleanup's `POST /queries/v1/abort-request` and
    /// then never answer it. Orthogonal to [`HangOn`], which parks the request
    /// the operation itself is waiting on.
    hang_cleanup_abort: AtomicBool,
    /// Request target the mock actually parked on. `HangOn::FinishedQueryLookup`
    /// matches two different endpoints, so without recording this a test could
    /// pass having hung the wrong one.
    hung_target: Mutex<Option<String>>,
    /// How many logout requests have been seen. Only the first parks when
    /// [`HangOn::Logout`] is set.
    logout_seen: AtomicUsize,
    connections: Mutex<Vec<tokio::task::JoinHandle<()>>>,
}

/// Owns the [`HangingServer`] mock's tasks and aborts all of them on drop — see
/// [`MockServer`] for why teardown is `Drop`-based rather than an explicit call.
struct HangingServerHandle {
    listener: tokio::task::JoinHandle<()>,
    state: Arc<HangingServer>,
}

impl Drop for HangingServerHandle {
    fn drop(&mut self) {
        self.listener.abort();
        for conn in self.state.connections.lock().unwrap().drain(..) {
            conn.abort();
        }
    }
}

/// Spawn a mock whose query-request never answers, so only cancellation can end
/// the call.
async fn spawn_hanging_query(state: Arc<HangingServer>) -> (SocketAddr, HangingServerHandle) {
    spawn_hanging_server(state, HangOn::QueryRequest).await
}

/// Spawn a mock that logs in, then never answers a finished-query lookup, so
/// only cancellation can end `connection_get_result_set` /
/// `connection_get_query_status`.
async fn spawn_hanging_lookup(state: Arc<HangingServer>) -> (SocketAddr, HangingServerHandle) {
    spawn_hanging_server(state, HangOn::FinishedQueryLookup).await
}

/// Spawn a mock that logs in, then never answers a request to
/// [`SEND_HTTP_PROBE_PATH`], so only cancellation can end `connection_send_http`.
async fn spawn_hanging_send_http(state: Arc<HangingServer>) -> (SocketAddr, HangingServerHandle) {
    spawn_hanging_server(state, HangOn::SendHttpRequest).await
}

/// Spawn a mock that answers [`SEND_HTTP_PROBE_PATH`]'s headers and then never
/// sends the body, so `connection_send_http` parks reading the response.
async fn spawn_hanging_send_http_body(
    state: Arc<HangingServer>,
) -> (SocketAddr, HangingServerHandle) {
    spawn_hanging_server(state, HangOn::SendHttpBody).await
}

/// Spawn a mock that logs in, then never answers `POST /session/token-request`,
/// so only cancellation can end `connection_request_token`.
async fn spawn_hanging_token_request(
    state: Arc<HangingServer>,
) -> (SocketAddr, HangingServerHandle) {
    spawn_hanging_server(state, HangOn::TokenRequest).await
}

/// Spawn a mock that logs in, then never answers `POST /session/heartbeat`, so
/// only cancellation can end `connection_heartbeat`.
async fn spawn_hanging_heartbeat(state: Arc<HangingServer>) -> (SocketAddr, HangingServerHandle) {
    spawn_hanging_server(state, HangOn::Heartbeat).await
}

/// Spawn a mock that logs in, then never answers `GET /chunk-hang`, so only
/// cancellation can end `database_fetch_chunk`.
async fn spawn_hanging_chunk_download(
    state: Arc<HangingServer>,
) -> (SocketAddr, HangingServerHandle) {
    spawn_hanging_server(state, HangOn::ChunkDownload).await
}

/// Spawn a mock that logs in, then never answers the first `POST /session`,
/// so only cancellation can end `connection_close`. A later logout is answered.
async fn spawn_hanging_logout(state: Arc<HangingServer>) -> (SocketAddr, HangingServerHandle) {
    spawn_hanging_server(state, HangOn::Logout).await
}

/// Spawn a mock that logs in, then never answers `POST /queries/{id}/abort-request`,
/// so only cancellation can end `connection_abort_query`.
async fn spawn_hanging_query_abort(state: Arc<HangingServer>) -> (SocketAddr, HangingServerHandle) {
    spawn_hanging_server(state, HangOn::QueryAbort).await
}

/// Spawn a mock that answers the query-request immediately, for the
/// no-cancellation control case.
async fn spawn_answering_query(state: Arc<HangingServer>) -> (SocketAddr, HangingServerHandle) {
    spawn_hanging_server(state, HangOn::Nothing).await
}

async fn spawn_hanging_server(
    state: Arc<HangingServer>,
    hang_on: HangOn,
) -> (SocketAddr, HangingServerHandle) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let accept_state = state.clone();
    let handle = tokio::spawn(async move {
        loop {
            let Ok((mut stream, _)) = listener.accept().await else {
                break;
            };
            let state = accept_state.clone();
            let conn_state = state.clone();
            // One task per connection so the abort-request is accepted and
            // handled while the query-request task is still parked.
            let conn = tokio::spawn(async move {
                let state = conn_state;
                let (head, body) = read_http_request(&mut stream).await;
                let target = request_target(&head);

                let response = if target.contains("/session/v1/login-request") {
                    LOGIN_OK.to_string()
                } else if target.contains("/queries/v1/query-request") {
                    *state.query_request_id.lock().unwrap() = query_param(&target, "requestId");
                    if hang_on == HangOn::QueryRequest {
                        *state.hung_target.lock().unwrap() = Some(target.clone());
                        // A full/closed channel just means the canceller already
                        // has its signal.
                        let _ = state.request_received.lock().unwrap().try_send(());
                        // Hold the query open, writing nothing: the only way out
                        // is cancellation.
                        std::future::pending::<()>().await;
                    }
                    if state.s3_upload_result.load(Ordering::SeqCst) {
                        let src = state
                            .s3_upload_source
                            .lock()
                            .unwrap()
                            .clone()
                            .unwrap_or_else(|| UPLOAD_FILE.to_string());
                        s3_upload_result(addr, &src)
                    } else if state.gcs_download_result.load(Ordering::SeqCst) {
                        gcs_download_result(addr)
                    } else if state.remote_chunk_result.load(Ordering::SeqCst) {
                        remote_chunk_result(addr)
                    } else if state.omit_query_id.load(Ordering::SeqCst) {
                        RESULT_WITHOUT_QUERY_ID.to_string()
                    } else {
                        EMPTY_RESULT.to_string()
                    }
                } else if target.contains("/queries/v1/abort-request") {
                    state.abort_bodies.lock().unwrap().push(body);
                    if state.hang_cleanup_abort.load(Ordering::SeqCst) {
                        std::future::pending::<()>().await;
                    }
                    ABORT_OK.to_string()
                } else if target.contains("/abort-request") {
                    if hang_on == HangOn::QueryAbort {
                        *state.hung_target.lock().unwrap() = Some(target.clone());
                        let _ = state.request_received.lock().unwrap().try_send(());
                        std::future::pending::<()>().await;
                    }
                    CATCH_ALL_OK.to_string()
                } else if is_finished_query_lookup(&target) {
                    if hang_on == HangOn::FinishedQueryLookup {
                        *state.hung_target.lock().unwrap() = Some(target.clone());
                    }
                    let _ = state.request_received.lock().unwrap().try_send(());
                    if hang_on == HangOn::FinishedQueryLookup {
                        std::future::pending::<()>().await;
                    }
                    // Same body the catch-all served before this branch existed,
                    // so no pre-existing test changes behaviour.
                    CATCH_ALL_OK.to_string()
                } else if target.starts_with(SEND_HTTP_PROBE_PATH) {
                    if hang_on == HangOn::SendHttpRequest || hang_on == HangOn::SendHttpBody {
                        *state.hung_target.lock().unwrap() = Some(target.clone());
                    }
                    let _ = state.request_received.lock().unwrap().try_send(());
                    if hang_on == HangOn::SendHttpRequest {
                        std::future::pending::<()>().await;
                    }
                    if hang_on == HangOn::SendHttpBody {
                        write_headers_only(&mut stream, CATCH_ALL_OK.len()).await;
                        std::future::pending::<()>().await;
                    }
                    CATCH_ALL_OK.to_string()
                } else if target.starts_with("/session/token-request") {
                    if hang_on == HangOn::TokenRequest {
                        *state.hung_target.lock().unwrap() = Some(target.clone());
                    }
                    let _ = state.request_received.lock().unwrap().try_send(());
                    if hang_on == HangOn::TokenRequest {
                        std::future::pending::<()>().await;
                    }
                    CATCH_ALL_OK.to_string()
                } else if target.starts_with("/session/heartbeat") {
                    if hang_on == HangOn::Heartbeat {
                        *state.hung_target.lock().unwrap() = Some(target.clone());
                    }
                    let _ = state.request_received.lock().unwrap().try_send(());
                    if hang_on == HangOn::Heartbeat {
                        std::future::pending::<()>().await;
                    }
                    CATCH_ALL_OK.to_string()
                } else if target.starts_with("/session?") {
                    let first = state.logout_seen.fetch_add(1, Ordering::SeqCst) == 0;
                    if hang_on == HangOn::Logout && first {
                        *state.hung_target.lock().unwrap() = Some(target.clone());
                        let _ = state.request_received.lock().unwrap().try_send(());
                        std::future::pending::<()>().await;
                    }
                    CATCH_ALL_OK.to_string()
                } else if target.starts_with("/chunk-hang") {
                    if hang_on == HangOn::ChunkDownload || hang_on == HangOn::ChunkBody {
                        *state.hung_target.lock().unwrap() = Some(target.clone());
                    }
                    if hang_on == HangOn::ChunkBody {
                        write_partial_body(&mut stream).await;
                        std::future::pending::<()>().await;
                    }
                    let _ = state.request_received.lock().unwrap().try_send(());
                    if hang_on == HangOn::ChunkDownload {
                        std::future::pending::<()>().await;
                    }
                    CATCH_ALL_OK.to_string()
                } else if target.starts_with(&format!("/{UPLOAD_BUCKET}/")) {
                    let method = request_method(&head);
                    if method == "POST" && target.contains("uploads") {
                        write_response(&mut stream, "application/xml", S3_CREATE_MULTIPART_OK)
                            .await;
                        return;
                    }
                    if method == "PUT" && target.contains("uploadId=") {
                        if hang_on == HangOn::UploadPart {
                            *state.hung_target.lock().unwrap() = Some(target.clone());
                        }
                        let _ = state.request_received.lock().unwrap().try_send(());
                        if hang_on == HangOn::UploadPart {
                            std::future::pending::<()>().await;
                        }
                    }
                    if method == "DELETE" && target.contains("uploadId=") {
                        state
                            .s3_multipart_aborts
                            .lock()
                            .unwrap()
                            .push(target.clone());
                        if state.hang_multipart_abort.load(Ordering::SeqCst) {
                            std::future::pending::<()>().await;
                        }
                    }
                    write_response(&mut stream, "application/xml", "").await;
                    return;
                } else {
                    CATCH_ALL_OK.to_string()
                };

                write_json_response(&mut stream, &response).await;
            });
            state.connections.lock().unwrap().push(conn);
        }
    });
    (
        addr,
        HangingServerHandle {
            listener: handle,
            state,
        },
    )
}

/// Write the status line and headers, leaving the body unsent, so the caller's
/// `send()` resolves and it then parks reading the body.
async fn write_headers_only(stream: &mut TcpStream, content_length: usize) {
    let head = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {content_length}\r\nConnection: close\r\n\r\n"
    );
    let _ = stream.write_all(head.as_bytes()).await;
    let _ = stream.flush().await;
}

/// The part of a [`FULL_BODY_LEN`]-byte body that [`HangOn::ChunkBody`] sends.
const PARTIAL_BODY: &[u8] = b"first part";
const FULL_BODY_LEN: usize = 64;

async fn write_partial_body(stream: &mut TcpStream) {
    let head = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\nContent-Length: {FULL_BODY_LEN}\r\n\r\n"
    );
    let _ = stream.write_all(head.as_bytes()).await;
    let _ = stream.write_all(PARTIAL_BODY).await;
    let _ = stream.flush().await;
}

async fn write_json_response(stream: &mut TcpStream, body: &str) {
    write_response(stream, "application/json", body).await;
}

async fn write_response(stream: &mut TcpStream, content_type: &str, body: &str) {
    let response = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        body.len(),
        body
    );
    let _ = stream.write_all(response.as_bytes()).await;
    let _ = stream.shutdown().await;
}

/// Read a full HTTP/1.1 request: headers up to the blank line, then the body as
/// sized by `Content-Length`.
async fn read_http_request(stream: &mut TcpStream) -> (String, String) {
    let mut buf = Vec::new();
    let mut tmp = [0u8; 4096];

    let header_end = loop {
        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break pos + 4;
        }
        match stream.read(&mut tmp).await {
            Ok(0) | Err(_) => {
                return (String::from_utf8_lossy(&buf).into_owned(), String::new());
            }
            Ok(n) => buf.extend_from_slice(&tmp[..n]),
        }
    };

    let head = String::from_utf8_lossy(&buf[..header_end]).into_owned();
    let content_length = head
        .lines()
        .filter_map(|line| line.split_once(':'))
        .find(|(name, _)| name.trim().eq_ignore_ascii_case("content-length"))
        .and_then(|(_, value)| value.trim().parse().ok())
        .unwrap_or(0);

    let mut body = buf[header_end..].to_vec();
    while body.len() < content_length {
        match stream.read(&mut tmp).await {
            Ok(0) | Err(_) => break,
            Ok(n) => body.extend_from_slice(&tmp[..n]),
        }
    }

    (head, String::from_utf8_lossy(&body).into_owned())
}

fn request_method(head: &str) -> &str {
    head.split_whitespace().next().unwrap_or("")
}

/// Extract the request target (path + query) from the request line.
fn request_target(head: &str) -> String {
    head.lines()
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .unwrap_or("")
        .to_string()
}

fn query_param(target: &str, key: &str) -> Option<String> {
    let query = target.split_once('?')?.1;
    query.split('&').find_map(|pair| {
        let (k, v) = pair.split_once('=')?;
        (k == key).then(|| v.to_string())
    })
}

/// Read just enough of the request to know it arrived.
async fn read_request_head(stream: &mut TcpStream) {
    let mut buf = Vec::new();
    let mut tmp = [0u8; 4096];
    loop {
        if buf.windows(4).any(|w| w == b"\r\n\r\n") {
            return;
        }
        match stream.read(&mut tmp).await {
            Ok(0) | Err(_) => return,
            Ok(n) => buf.extend_from_slice(&tmp[..n]),
        }
    }
}

fn setting(value: &str) -> ConfigSetting {
    ConfigSetting {
        value: Some(config_setting::Value::StringValue(value.to_string())),
    }
}

/// Mirrors the option set the other integration tests use (see
/// `SnowflakeTestClient::with_int_tests_params`) so `connection_init` gets as far
/// as the network instead of failing validation.
fn mock_options(addr: SocketAddr) -> HashMap<String, ConfigSetting> {
    [
        (param_names::ACCOUNT, "test_account"),
        (param_names::USER, "test_user"),
        (param_names::PASSWORD, "test_password"),
        (param_names::DATABASE, "test_database"),
        (param_names::SCHEMA, "test_schema"),
        (param_names::WAREHOUSE, "test_warehouse"),
        (param_names::ROLE, "test_role"),
        (param_names::HOST, "localhost"),
        (param_names::PROTOCOL, "http"),
    ]
    .into_iter()
    .map(|(k, v)| (String::from(k), setting(v)))
    .chain(std::iter::once((
        param_names::SERVER_URL.into(),
        setting(&format!("http://{addr}")),
    )))
    .collect()
}

/// Issue a non-cancellable RPC through the transport, the way a blocking bridge
/// does. Only the setup calls use this; the call under test goes through
/// `handle_message_cancellable`.
async fn call<Req: prost::Message, Resp: prost::Message + Default>(
    transport: &RustTransport,
    method: &str,
    request: Req,
) -> Resp {
    let bytes = transport
        .handle_message("DatabaseDriver", method, request.encode_to_vec())
        .await
        .unwrap_or_else(|_| panic!("{method} should succeed"));
    Resp::decode(&bytes[..]).expect("response decodes")
}

/// Drive `database_new` → `database_init` → `connection_new` →
/// `connection_set_options` against the mock, returning the init request.
async fn connected(transport: &RustTransport, addr: SocketAddr) -> ConnectionInitRequest {
    connected_with(transport, addr, &[]).await
}

/// [`connected`] with `extra` connection options on top of [`mock_options`].
async fn connected_with(
    transport: &RustTransport,
    addr: SocketAddr,
    extra: &[(ParamKey, &str)],
) -> ConnectionInitRequest {
    let db = call::<_, DatabaseNewResponse>(transport, "database_new", DatabaseNewRequest {})
        .await
        .db_handle
        .expect("db handle");
    let _: DatabaseInitResponse = call(
        transport,
        "database_init",
        DatabaseInitRequest {
            db_handle: Some(db),
        },
    )
    .await;

    let conn =
        call::<_, ConnectionNewResponse>(transport, "connection_new", ConnectionNewRequest {})
            .await
            .conn_handle
            .expect("conn handle");
    let _: ConnectionSetOptionsResponse = call(
        transport,
        "connection_set_options",
        ConnectionSetOptionsRequest {
            conn_handle: Some(conn),
            options: mock_options(addr)
                .into_iter()
                .chain(extra.iter().map(|(k, v)| (String::from(*k), setting(v))))
                .collect(),
            no_connection_details: false,
            connections_file_path: None,
        },
    )
    .await;

    ConnectionInitRequest {
        conn_handle: Some(conn),
        db_handle: Some(db),
        wrapper_identity: None,
    }
}

/// Drive the whole setup a submitted-query test needs — connect, open a
/// statement, and set [`SLOW_QUERY`] on it — returning the statement handle.
///
/// Shared by every test that cancels a query so they cannot drift in how the
/// statement was set up, which is what would let one of them silently stop
/// exercising a submitted query.
/// Drive [`connected`] and then `connection_init`, returning the open
/// connection handle. Shared by the statement setup and by the tests that act on
/// a query id directly and need no statement at all.
async fn open_connection(transport: &RustTransport, addr: SocketAddr) -> ConnectionHandle {
    open_connection_with(transport, addr, &[]).await
}

async fn open_connection_with(
    transport: &RustTransport,
    addr: SocketAddr,
    extra: &[(ParamKey, &str)],
) -> ConnectionHandle {
    let init = connected_with(transport, addr, extra).await;
    let conn = init.conn_handle.expect("conn handle");
    let _: ConnectionInitResponse = call(transport, "connection_init", init).await;
    conn
}

async fn statement_with_slow_query(transport: &RustTransport, addr: SocketAddr) -> StatementHandle {
    statement_with_slow_query_with(transport, addr, &[]).await
}

async fn statement_with_slow_query_with(
    transport: &RustTransport,
    addr: SocketAddr,
    extra: &[(ParamKey, &str)],
) -> StatementHandle {
    let conn = open_connection_with(transport, addr, extra).await;

    let stmt = call::<_, StatementNewResponse>(
        transport,
        "statement_new",
        StatementNewRequest {
            conn_handle: Some(conn),
        },
    )
    .await
    .stmt_handle
    .expect("stmt handle");
    let _: StatementSetSqlQueryResponse = call(
        transport,
        "statement_set_sql_query",
        StatementSetSqlQueryRequest {
            stmt_handle: Some(stmt),
            query: SLOW_QUERY.to_string(),
        },
    )
    .await;
    stmt
}

/// A fresh [`HangingServer`] mock state, plus the receiver the canceller thread
/// waits on to learn that the request under test has reached the server.
fn hanging_server_state() -> (Arc<HangingServer>, Receiver<()>) {
    let (tx, request_received) = sync_channel(1);
    (
        Arc::new(HangingServer {
            request_received: Mutex::new(tx),
            query_request_id: Mutex::new(None),
            abort_bodies: Mutex::new(Vec::new()),
            omit_query_id: AtomicBool::new(false),
            remote_chunk_result: AtomicBool::new(false),
            gcs_download_result: AtomicBool::new(false),
            s3_upload_result: AtomicBool::new(false),
            s3_upload_source: Mutex::new(None),
            s3_multipart_aborts: Mutex::new(Vec::new()),
            hang_multipart_abort: AtomicBool::new(false),
            hang_cleanup_abort: AtomicBool::new(false),
            hung_target: Mutex::new(None),
            logout_seen: AtomicUsize::new(0),
            connections: Mutex::new(Vec::new()),
        }),
        request_received,
    )
}

/// Dispatch `method` under a fresh operation handle, cancelling it from a plain
/// OS thread as soon as the mock reports that the request under test is on the
/// wire.
///
/// The `method` stays at the call site so each test still names the RPC it
/// covers, and `awaited` names the request the mock parks on so the panic below
/// says which one never arrived. Panics if the mock never saw it: without that
/// check a test could pass having cancelled an operation that never reached the
/// network, which is the precise false pass this file exists to rule out.
async fn cancel_once_the_request_is_on_the_wire(
    transport: &Arc<RustTransport>,
    request_received: Receiver<()>,
    method: &str,
    awaited: &str,
    request: Vec<u8>,
) -> Result<Vec<u8>, ProtoError<Vec<u8>>> {
    let (operation, _token) = transport.register();

    let canceller = std::thread::spawn({
        let transport = transport.clone();
        move || {
            let saw_request = request_received.recv_timeout(BOUND).is_ok();
            transport.cancel(operation);
            saw_request
        }
    });

    let result = tokio::time::timeout(
        BOUND,
        transport.handle_message_cancellable("DatabaseDriver", method, request, operation),
    )
    .await
    .unwrap_or_else(|_| panic!("cancelling must unblock {method} well inside the bound"));

    let saw_request = canceller.join().expect("canceller thread panicked");
    assert!(
        saw_request,
        "the mock never received a {awaited}, so this did not test cancelling an in-flight {method}"
    );
    result
}

/// Decode `result` as the cancelled application error, asserting on `kind`
/// rather than on a message substring.
fn decode_cancelled(result: Result<Vec<u8>, ProtoError<Vec<u8>>>) -> DriverException {
    match result {
        Err(ProtoError::Application(bytes)) => {
            let ex = DriverException::decode(&bytes[..]).expect("decodes as DriverException");
            assert_eq!(
                ex.kind,
                ErrorKind::Cancelled as i32,
                "a cancelled operation must report ERROR_KIND_CANCELLED, got {ex:?}"
            );
            ex
        }
        other => panic!("expected a cancelled application error, got {other:?}"),
    }
}

/// Assert that `result` is the cancelled application error.
fn assert_cancelled(result: Result<Vec<u8>, ProtoError<Vec<u8>>>) {
    decode_cancelled(result);
}

/// Assert that `result` is the cancelled application error *and* that it carries
/// `expected` as the acknowledgement of the abort fired on cancellation.
/// `expected: None` asserts that no abort was issued.
fn assert_cancelled_with_abort(
    result: Result<Vec<u8>, ProtoError<Vec<u8>>>,
    expected: Option<CancellationAbortOutcome>,
) {
    let ex = decode_cancelled(result);
    assert_eq!(
        ex.cancellation_abort_outcome,
        expected.map(|e| e as i32),
        "expected cancellation_abort_outcome {expected:?}, got {ex:?}"
    );
}

/// Assert that cancellation emitted exactly one abort-request, and that it
/// targeted the `requestId` the mock actually saw on the query-request.
///
/// Matching against the observed `requestId` (rather than any well-formed UUID)
/// is what makes this an abort *of the cancelled query* instead of an abort of
/// something. The count pins at-most-one-abort-per-cancelled-query.
fn assert_aborted_the_submitted_query(state: &HangingServer) {
    assert_aborted_sql(state, SLOW_QUERY);
}

/// Assert that cancellation emitted exactly one abort-request, and that it
/// targeted the `requestId` the mock saw on the query-request and echoed `sql`.
fn assert_aborted_sql(state: &HangingServer, sql: &str) {
    assert_aborted_sql_text(state, &format!("{}\"", json_escape(sql)));
}

/// [`assert_aborted_sql`] for a statement known only by its leading text, such
/// as a GET whose local directory is a fresh temp path.
fn assert_aborted_sql_starting_with(state: &HangingServer, sql_prefix: &str) {
    assert_aborted_sql_text(state, &json_escape(sql_prefix));
}

fn json_escape(sql: &str) -> String {
    sql.replace('\\', "\\\\").replace('"', "\\\"")
}

/// Assert one abort-request for the observed `requestId` whose `sqlText` value
/// starts with the already JSON-escaped `sql_text_json`.
fn assert_aborted_sql_text(state: &HangingServer, sql_text_json: &str) {
    let query_request_id = state
        .query_request_id
        .lock()
        .unwrap()
        .clone()
        .expect("query-request should have been received");
    let abort_bodies = state.abort_bodies.lock().unwrap();
    assert_eq!(
        abort_bodies.len(),
        1,
        "cancelling must emit exactly one abort-request; got {abort_bodies:?}"
    );
    assert!(
        abort_bodies[0].contains(&format!(r#""requestId":"{query_request_id}""#)),
        "abort body must target the cancelled query's requestId {query_request_id}; body: {}",
        abort_bodies[0]
    );
    assert!(
        abort_bodies[0].contains(&format!(r#""sqlText":"{sql_text_json}"#)),
        "abort body must echo the cancelled query's sqlText; body: {}",
        abort_bodies[0]
    );
}

/// Assert that cancellation emitted **no** abort-request.
///
/// The inverse of [`assert_aborted_the_submitted_query`], and the whole point of
/// the tests that use it: the finished-query lookups read a query that has
/// already completed, and `connection_send_http` is not a query at all, so in
/// neither case is there anything of ours still running to abort. Without this
/// assertion those tests would pass just as well if a stray abort were fired,
/// which would mean cancelling a status poll could cancel someone else's query.
fn assert_no_abort_requests(state: &HangingServer) {
    let abort_bodies = state.abort_bodies.lock().unwrap();
    assert!(
        abort_bodies.is_empty(),
        "cancelling this operation must not abort anything; got {abort_bodies:?}"
    );
}

/// Assert which request the mock actually parked on.
///
/// [`HangOn::FinishedQueryLookup`] deliberately serves three RPCs across two
/// different endpoints, so a test that only checked "something hung" would still
/// pass if the RPC under test started talking to the other one.
///
/// `expected` is compared against the request path with the query string removed
/// and repeated slashes collapsed. The collapsing is not cosmetic tidying: the
/// monitoring URL really is sent as `/monitoring/queries//{id}`, because
/// `MONITORING_QUERIES_PATH` ends in `/` and `snowflake_get_query_status` then
/// appends the id with `path_segments_mut().push(..)`, which lands after the
/// empty trailing segment (`rest/snowflake/mod.rs:2063`, `:2085`). The server
/// accepts it, so this normalizes rather than asserting the stray segment.
fn assert_hung_on(state: &HangingServer, expected: &str) {
    let hung = state
        .hung_target
        .lock()
        .unwrap()
        .clone()
        .expect("the mock should have parked on a request");
    let path = hung.split('?').next().unwrap_or(&hung);
    let mut normalized = String::with_capacity(path.len());
    for ch in path.chars() {
        if ch == '/' && normalized.ends_with('/') {
            continue;
        }
        normalized.push(ch);
    }
    assert_eq!(
        normalized, expected,
        "expected the mock to park on {expected}; it parked on {hung}"
    );
}

/// Dispatch `connection_init` under `operation`, as the C API and JDBC bridges do.
async fn init_cancellable(
    transport: &RustTransport,
    init: ConnectionInitRequest,
    operation: u64,
) -> Result<Vec<u8>, ProtoError<Vec<u8>>> {
    transport
        .handle_message_cancellable(
            "DatabaseDriver",
            "connection_init",
            init.encode_to_vec(),
            operation,
        )
        .await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn cancelling_a_handle_from_another_thread_unblocks_an_in_flight_login() {
    let (tx, request_received) = sync_channel(1);
    let state = Arc::new(HangingLogin {
        request_received: Mutex::new(tx),
        connections: Mutex::new(Vec::new()),
    });
    // `_server` (a named binding, not a bare `_`) lives to the end of the test,
    // and its `Drop` aborts the mock — on the panicking path as well as this one.
    let (addr, _server) = spawn_hanging_login(state.clone()).await;

    let transport = Arc::new(RustTransport::new());
    let init = connected(&transport, addr).await;

    // Mint the handle before the call, so the canceller holds it up front.
    let (operation, _token) = transport.register();

    // Cancel from a plain OS thread: no tokio runtime, exactly like SQLCancel.
    // The wait is bounded so a `connection_init` that never reaches the network
    // fails the assertion below instead of deadlocking this join.
    let canceller = std::thread::spawn({
        let transport = transport.clone();
        move || {
            // Bounded so a `connection_init` that never reaches the network
            // fails an assertion instead of deadlocking this join.
            let saw_request = request_received.recv_timeout(BOUND).is_ok();
            transport.cancel(operation);
            saw_request
        }
    });

    let result = tokio::time::timeout(BOUND, init_cancellable(&transport, init, operation))
        .await
        .expect("cancelling must unblock the call well inside the bound");

    let saw_request = canceller.join().expect("canceller thread panicked");
    assert!(
        saw_request,
        "the mock never received a request, so this did not test cancelling in-flight network work"
    );

    assert_cancelled(result);
}

/// The crux of query cancellation: cancelling the operation handle for an
/// in-flight `statement_execute_query` must not merely drop the local future —
/// it must **abort the query on the server**.
///
/// This is what distinguishes the current design from the transport-level race it
/// replaced. The abort cannot happen on the unwind itself (there is no async
/// `Drop`), so it runs on a task registered via `OperationCtx::arm_cleanup`; this
/// test is the proof that the task actually fires, carries the right `requestId`,
/// and is awaited before the caller is told the operation was cancelled.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn cancelling_an_in_flight_query_aborts_it_server_side() {
    let (state, query_received) = hanging_server_state();
    let (addr, _server) = spawn_hanging_query(state.clone()).await;

    let transport = Arc::new(RustTransport::new());
    let stmt = statement_with_slow_query(&transport, addr).await;

    let result = cancel_once_the_request_is_on_the_wire(
        &transport,
        query_received,
        "statement_execute_query",
        "query-request",
        StatementExecuteQueryRequest {
            stmt_handle: Some(stmt),
            bindings: None,
            timeout_seconds: None,
        }
        .encode_to_vec(),
    )
    .await;

    // `ABORTED` rather than just "cancelled": the acknowledgement is only
    // trustworthy if it reflects what the server actually said, and no sleep is
    // needed before reading it because `OperationCtx::run` awaits the registered
    // cleanup before reporting.
    assert_cancelled_with_abort(result, Some(CancellationAbortOutcome::Aborted));
    assert_aborted_the_submitted_query(&state);
}

/// Cancels an in-flight `statement_execute_query` on a connection opened with
/// `options`, against a mock whose cancellation abort never answers. Returns
/// the result and how long the cancelled call took.
async fn cancel_query_whose_abort_hangs(
    options: &[(ParamKey, &str)],
) -> (
    Result<Vec<u8>, ProtoError<Vec<u8>>>,
    Duration,
    Arc<HangingServer>,
) {
    let (state, query_received) = hanging_server_state();
    state.hang_cleanup_abort.store(true, Ordering::SeqCst);
    let (addr, _server) = spawn_hanging_query(state.clone()).await;

    let transport = Arc::new(RustTransport::new());
    let stmt = statement_with_slow_query_with(&transport, addr, options).await;

    let started = std::time::Instant::now();
    let result = cancel_once_the_request_is_on_the_wire(
        &transport,
        query_received,
        "statement_execute_query",
        "query-request",
        StatementExecuteQueryRequest {
            stmt_handle: Some(stmt),
            bindings: None,
            timeout_seconds: None,
        }
        .encode_to_vec(),
    )
    .await;
    (result, started.elapsed(), state)
}

/// Waits, bounded by `BOUND`, until the mock has received an abort-request.
/// Used where the abort runs detached and may still be in flight when the
/// cancelled call returns.
async fn await_abort_request(state: &HangingServer) {
    tokio::time::timeout(BOUND, async {
        while state.abort_bodies.lock().unwrap().is_empty() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the detached cleanup never sent its abort-request");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn cleanup_wait_bounds_cancel_wait_for_hanging_abort() {
    let (result, elapsed, _state) =
        cancel_query_whose_abort_hangs(&[(param_names::CLEANUP_WAIT, "1")]).await;

    assert_cancelled_with_abort(result, Some(CancellationAbortOutcome::NotConfirmed));
    assert!(elapsed >= Duration::from_secs(1), "took {elapsed:?}");
    assert!(
        elapsed < Duration::from_secs(4),
        "took {elapsed:?}, so the default 5 s wait applied"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn negative_cleanup_wait_reports_cancel_without_waiting_for_abort() {
    let (result, elapsed, state) =
        cancel_query_whose_abort_hangs(&[(param_names::CLEANUP_WAIT, "-1")]).await;

    assert_cancelled_with_abort(result, Some(CancellationAbortOutcome::NotConfirmed));
    assert!(elapsed < Duration::from_secs(1), "took {elapsed:?}");
    await_abort_request(&state).await;
    assert_aborted_the_submitted_query(&state);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn abort_request_timeout_bounds_abort_under_unbounded_cleanup_wait() {
    let (result, elapsed, _state) = cancel_query_whose_abort_hangs(&[
        (param_names::CLEANUP_WAIT, "0"),
        (param_names::ABORT_REQUEST_TIMEOUT, "1"),
    ])
    .await;

    assert_cancelled_with_abort(result, Some(CancellationAbortOutcome::NotConfirmed));
    assert!(elapsed >= Duration::from_secs(1), "took {elapsed:?}");
    assert!(elapsed < Duration::from_secs(4), "took {elapsed:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn cleanup_wait_bounds_prepare_cancel_for_hanging_abort() {
    let (state, query_received) = hanging_server_state();
    state.hang_cleanup_abort.store(true, Ordering::SeqCst);
    let (addr, _server) = spawn_hanging_query(state.clone()).await;

    let transport = Arc::new(RustTransport::new());
    let stmt =
        statement_with_slow_query_with(&transport, addr, &[(param_names::CLEANUP_WAIT, "1")]).await;

    let started = std::time::Instant::now();
    let result = cancel_once_the_request_is_on_the_wire(
        &transport,
        query_received,
        "statement_prepare",
        "query-request",
        StatementPrepareRequest {
            stmt_handle: Some(stmt),
            bindings: None,
        }
        .encode_to_vec(),
    )
    .await;
    let elapsed = started.elapsed();

    assert_cancelled_with_abort(result, Some(CancellationAbortOutcome::NotConfirmed));
    assert!(elapsed >= Duration::from_secs(1), "took {elapsed:?}");
    assert!(
        elapsed < Duration::from_secs(4),
        "took {elapsed:?}, so the default 5 s wait applied"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn cleanup_wait_bounds_get_objects_cancel_for_hanging_abort() {
    let (state, request_received) = hanging_server_state();
    state.hang_cleanup_abort.store(true, Ordering::SeqCst);
    let (addr, _server) = spawn_hanging_query(state.clone()).await;

    let transport = Arc::new(RustTransport::new());
    let conn = open_connection_with(&transport, addr, &[(param_names::CLEANUP_WAIT, "1")]).await;

    let started = std::time::Instant::now();
    let result = cancel_once_the_request_is_on_the_wire(
        &transport,
        request_received,
        "connection_get_objects",
        "query-request",
        ConnectionGetObjectsRequest {
            conn_handle: Some(conn),
            depth: 1,
            catalog: None,
            db_schema: None,
            table_name: None,
            table_type: Vec::new(),
            column_name: None,
        }
        .encode_to_vec(),
    )
    .await;
    let elapsed = started.elapsed();

    assert_cancelled_with_abort(result, Some(CancellationAbortOutcome::NotConfirmed));
    assert!(elapsed >= Duration::from_secs(1), "took {elapsed:?}");
    assert!(
        elapsed < Duration::from_secs(4),
        "took {elapsed:?}, so the default 5 s wait applied"
    );
}

/// Within the `cleanup_wait=1` bound: at least the bound, and well under the 5 s
/// default that would apply if the setting were ignored.
fn assert_cleanup_wait_bound_applied(elapsed: Duration) {
    assert!(elapsed >= Duration::from_secs(1), "took {elapsed:?}");
    assert!(
        elapsed < Duration::from_secs(4),
        "took {elapsed:?}, so the default 5 s wait applied"
    );
}

/// Waits, bounded by `BOUND`, until the mock has recorded an S3 multipart abort.
async fn await_multipart_abort(state: &HangingServer) {
    tokio::time::timeout(BOUND, async {
        while state.s3_multipart_aborts.lock().unwrap().is_empty() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the detached cleanup never sent its multipart abort");
}

/// Mock state for a cancelled operation whose S3 multipart upload is parked on
/// `UploadPart` and whose cleanup `AbortMultipartUpload` never answers. A PUT
/// answer names `source` as its source location when one is given.
fn hanging_multipart_abort_state(
    source: Option<&std::path::Path>,
) -> (Arc<HangingServer>, Receiver<()>) {
    let (state, request_received) = hanging_server_state();
    state.s3_upload_result.store(true, Ordering::SeqCst);
    if let Some(source) = source {
        *state.s3_upload_source.lock().unwrap() = Some(source.display().to_string());
    }
    state.hang_multipart_abort.store(true, Ordering::SeqCst);
    (state, request_received)
}

/// The `file://` URL a PUT statement or stage upload takes for `path`. `Url`
/// produces the three-slash form for Windows drive paths.
fn file_url(path: &std::path::Path) -> String {
    url::Url::from_file_path(path)
        .expect("a temp file path is absolute")
        .to_string()
}

/// Write a local file named [`UPLOAD_FILE`], returning its path and the
/// directory that keeps it alive.
fn upload_source_file() -> (tempfile::TempDir, std::path::PathBuf) {
    let dir = tempfile::tempdir().expect("tempdir");
    let source = dir.path().join(UPLOAD_FILE);
    std::fs::write(&source, b"payload").expect("write upload source");
    (dir, source)
}

/// A cloud upload that `connection_upload_stream_finish` starts is registered
/// on the connection's cleanup scope, so `cleanup_wait` bounds the cancelled finish.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn cleanup_wait_bounds_upload_stream_finish_cancel_for_hanging_multipart_abort() {
    let (state, request_received) = hanging_multipart_abort_state(None);
    let (addr, _server) = spawn_hanging_server(state.clone(), HangOn::UploadPart).await;

    let transport = Arc::new(RustTransport::new());
    let conn = open_connection_with(&transport, addr, &[(param_names::CLEANUP_WAIT, "1")]).await;
    let upload_handle = upload_stream_with_data(&transport, conn).await;

    let started = std::time::Instant::now();
    let result = cancel_once_the_request_is_on_the_wire(
        &transport,
        request_received,
        "connection_upload_stream_finish",
        "S3 UploadPart",
        upload_stream_finish_request(upload_handle),
    )
    .await;
    let elapsed = started.elapsed();

    assert_cancelled_with_abort(result, None);
    assert_cleanup_wait_bound_applied(elapsed);
    await_multipart_abort(&state).await;
}

/// A PUT executed as a statement runs its upload under the statement's cleanup
/// scope, so `cleanup_wait` bounds the cancelled execute.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn cleanup_wait_bounds_put_cancel_for_hanging_multipart_abort() {
    let (_dir, source) = upload_source_file();
    let (state, request_received) = hanging_multipart_abort_state(Some(&source));
    let (addr, _server) = spawn_hanging_server(state.clone(), HangOn::UploadPart).await;

    let transport = Arc::new(RustTransport::new());
    let stmt =
        statement_with_slow_query_with(&transport, addr, &[(param_names::CLEANUP_WAIT, "1")]).await;
    let _: StatementSetSqlQueryResponse = call(
        &transport,
        "statement_set_sql_query",
        StatementSetSqlQueryRequest {
            stmt_handle: Some(stmt),
            query: format!(
                "PUT {} @cancel_stage AUTO_COMPRESS=FALSE OVERWRITE=TRUE",
                file_url(&source)
            ),
        },
    )
    .await;

    let started = std::time::Instant::now();
    let result = cancel_once_the_request_is_on_the_wire(
        &transport,
        request_received,
        "statement_execute_query",
        "S3 UploadPart",
        StatementExecuteQueryRequest {
            stmt_handle: Some(stmt),
            bindings: None,
            timeout_seconds: None,
        }
        .encode_to_vec(),
    )
    .await;
    let elapsed = started.elapsed();

    assert_cancelled_with_abort(result, None);
    assert_cleanup_wait_bound_applied(elapsed);
    await_multipart_abort(&state).await;
}

/// The XP `connection_stage_upload` runs its upload under its own cleanup scope,
/// so `cleanup_wait` bounds the cancelled stage upload.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn cleanup_wait_bounds_stage_upload_cancel_for_hanging_multipart_abort() {
    let (_dir, source) = upload_source_file();
    let (state, request_received) = hanging_multipart_abort_state(Some(&source));
    let (addr, _server) = spawn_hanging_server(state.clone(), HangOn::UploadPart).await;

    let transport = Arc::new(RustTransport::new());
    let conn = open_connection_with(&transport, addr, &[(param_names::CLEANUP_WAIT, "1")]).await;

    let started = std::time::Instant::now();
    let result = cancel_once_the_request_is_on_the_wire(
        &transport,
        request_received,
        "connection_stage_upload",
        "S3 UploadPart",
        ConnectionStageUploadRequest {
            conn_handle: Some(conn),
            local_file_name: format!("'{}'", file_url(&source)),
            stage_location: "@cancel_stage".to_string(),
            options: HashMap::new(),
        }
        .encode_to_vec(),
    )
    .await;
    let elapsed = started.elapsed();

    assert_cancelled_with_abort(result, None);
    assert_cleanup_wait_bound_applied(elapsed);
    await_multipart_abort(&state).await;
}

/// The same guarantee for `statement_prepare`, which submits a `describe_only`
/// query-request and so can park on the network exactly as an execute does.
///
/// Worth its own test rather than trusting the execute coverage: `statement_prepare`
/// reaches the wire through its own entry point, and it was the last query-submitting
/// RPC left unmarked — it passed `None` for the operation context, so a cancel could only drop the
/// local future and the described query kept running server-side. This pins that the
/// marker is wired all the way through: the context observed at the prepare boundary *and*
/// handed down so the abort is registered.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn cancelling_an_in_flight_prepare_aborts_it_server_side() {
    let (state, query_received) = hanging_server_state();
    let (addr, _server) = spawn_hanging_query(state.clone()).await;

    let transport = Arc::new(RustTransport::new());
    let stmt = statement_with_slow_query(&transport, addr).await;

    let result = cancel_once_the_request_is_on_the_wire(
        &transport,
        query_received,
        "statement_prepare",
        "query-request",
        StatementPrepareRequest {
            stmt_handle: Some(stmt),
            bindings: None,
        }
        .encode_to_vec(),
    )
    .await;

    assert_cancelled_with_abort(result, Some(CancellationAbortOutcome::Aborted));
    assert_aborted_the_submitted_query(&state);
}

/// A handle cancelled *before* dispatch leaves the acknowledgement unset, rather
/// than reporting one of the real abort outcomes.
///
/// This is the discrimination the acknowledgement exists to make: "cancelled, and
/// the server confirmed it stopped the query" must not look the same as
/// "cancelled before anything was submitted, so nothing was aborted". A caller
/// that cannot tell those apart learns nothing from the field.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn cancelling_before_dispatch_reports_no_abort_was_issued() {
    let (state, _query_received) = hanging_server_state();
    let (addr, _server) = spawn_hanging_query(state.clone()).await;

    let transport = Arc::new(RustTransport::new());
    let stmt = statement_with_slow_query(&transport, addr).await;

    let (operation, _token) = transport.register();
    // Cancelled before dispatch, so the operation body is never polled and no
    // abort cleanup is ever armed.
    transport.cancel(operation);

    let result = tokio::time::timeout(
        BOUND,
        transport.handle_message_cancellable(
            "DatabaseDriver",
            "statement_execute_query",
            StatementExecuteQueryRequest {
                stmt_handle: Some(stmt),
                bindings: None,
                timeout_seconds: None,
            }
            .encode_to_vec(),
            operation,
        ),
    )
    .await
    .expect("a pre-cancelled handle must resolve immediately");

    assert_cancelled_with_abort(result, None);
    assert!(
        state.abort_bodies.lock().unwrap().is_empty(),
        "a query that was never submitted must not be aborted"
    );
}

/// A query that completes normally must not emit an abort-request. Guards the
/// suppress path of the cleanup guard: an armed-then-completed query that still
/// aborted would cancel healthy work.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_query_that_completes_emits_no_abort_request() {
    let (state, _query_received) = hanging_server_state();
    // `hang: false` → the query-request is answered immediately.
    let (addr, _server) = spawn_answering_query(state.clone()).await;

    let transport = Arc::new(RustTransport::new());
    let stmt = statement_with_slow_query(&transport, addr).await;

    let (operation, _token) = transport.register();
    let _ = tokio::time::timeout(
        BOUND,
        transport.handle_message_cancellable(
            "DatabaseDriver",
            "statement_execute_query",
            StatementExecuteQueryRequest {
                stmt_handle: Some(stmt),
                bindings: None,
                timeout_seconds: None,
            }
            .encode_to_vec(),
            operation,
        ),
    )
    .await
    .expect("an answered query must return inside the bound");

    assert!(
        state.abort_bodies.lock().unwrap().is_empty(),
        "a query that was never cancelled must not be aborted"
    );
}

/// The same guarantee for `statement_execute_async`: an uncancelled submission
/// must not emit an abort-request.
///
/// The execute path has this above; the async path did not, and it is the one
/// where an accidental abort would be hardest to notice — the caller receives a
/// `query_id` and a success, so a spurious abort of that very query would only
/// show up later as a query that mysteriously stopped.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_completed_async_submission_emits_no_abort_request() {
    let (state, _request_received) = hanging_server_state();
    let (addr, _server) = spawn_answering_query(state.clone()).await;

    let transport = Arc::new(RustTransport::new());
    let stmt = statement_with_slow_query(&transport, addr).await;

    let (operation, _token) = transport.register();
    let _ = tokio::time::timeout(
        BOUND,
        transport.handle_message_cancellable(
            "DatabaseDriver",
            "statement_execute_async",
            StatementExecuteAsyncRequest {
                stmt_handle: Some(stmt),
                bindings: None,
            }
            .encode_to_vec(),
            operation,
        ),
    )
    .await
    .expect("an answered submission must return inside the bound");

    assert!(
        state.abort_bodies.lock().unwrap().is_empty(),
        "an async submission that was never cancelled must not be aborted"
    );
}

/// The same call with a handle that is never cancelled must not be short
/// circuited by the new observation point — it stays parked on the server.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_uncancelled_handle_does_not_short_circuit_the_operation() {
    let (tx, _request_received) = sync_channel(1);
    let state = Arc::new(HangingLogin {
        request_received: Mutex::new(tx),
        connections: Mutex::new(Vec::new()),
    });
    let (addr, _server) = spawn_hanging_login(state.clone()).await;

    let transport = RustTransport::new();
    let init = connected(&transport, addr).await;

    let (operation, _token) = transport.register();

    // The mock never answers and nothing cancels, so the call must still be
    // pending when the bound elapses.
    let outcome = tokio::time::timeout(
        Duration::from_secs(2),
        init_cancellable(&transport, init, operation),
    )
    .await;

    assert!(
        outcome.is_err(),
        "an uncancelled operation must not resolve on its own, got {:?}",
        outcome.map(|r| r.is_ok())
    );
}

/// Cancelling an in-flight `connection_get_result_set` must unblock the caller
/// with `ERROR_KIND_CANCELLED` rather than waiting for
/// `GET /queries/{id}/result` to answer.
///
/// Unlike the execute/prepare tests there is deliberately **no** abort here: the
/// query being fetched has already finished, so cancelling abandons only the
/// retrieval. [`assert_no_abort_requests`] pins that as intended behaviour — a
/// stray abort on this path would target a query the caller does not own.
///
/// What makes this worth an integration test even though cancellation already
/// worked before the RPC was marked: marking flips `observes_cancellation`, which
/// turns **off** the transport-level race. If the impl were marked without also
/// observing the operation context, nothing would watch the token and this call would park on
/// the mock forever — so the bounded wait below is what catches that trap.
/// Verified by removing the impl's `run_opt`: this test then fails on the bound
/// instead of passing.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn cancelling_an_in_flight_result_set_fetch_reports_cancelled_without_aborting() {
    let (state, request_received) = hanging_server_state();
    let (addr, _server) = spawn_hanging_lookup(state.clone()).await;

    let transport = Arc::new(RustTransport::new());
    let conn = open_connection(&transport, addr).await;

    let result = cancel_once_the_request_is_on_the_wire(
        &transport,
        request_received,
        "connection_get_result_set",
        "result lookup",
        ConnectionGetResultSetRequest {
            conn_handle: Some(conn),
            query_id: FINISHED_QUERY_ID.to_string(),
        }
        .encode_to_vec(),
    )
    .await;

    assert_cancelled(result);
    assert_hung_on(&state, &format!("/queries/{FINISHED_QUERY_ID}/result"));
    assert_no_abort_requests(&state);
}

/// The same guarantee for `connection_get_query_status`, which parks on
/// `GET /monitoring/queries/{id}`.
///
/// Worth its own test rather than trusting the result-set coverage: it is a
/// different endpoint reached through a different entry point, and it is the RPC
/// a wrapper polls in a loop while waiting on an async query — the case where a
/// caller most wants out without waiting for the server. Catches the same
/// marked-but-not-observing trap described on the result-set test above.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn cancelling_an_in_flight_query_status_poll_reports_cancelled_without_aborting() {
    let (state, request_received) = hanging_server_state();
    let (addr, _server) = spawn_hanging_lookup(state.clone()).await;

    let transport = Arc::new(RustTransport::new());
    let conn = open_connection(&transport, addr).await;

    let result = cancel_once_the_request_is_on_the_wire(
        &transport,
        request_received,
        "connection_get_query_status",
        "monitoring request",
        ConnectionGetQueryStatusRequest {
            conn_handle: Some(conn),
            query_id: FINISHED_QUERY_ID.to_string(),
        }
        .encode_to_vec(),
    )
    .await;

    assert_cancelled(result);
    assert_hung_on(&state, &format!("/monitoring/queries/{FINISHED_QUERY_ID}"));
    assert_no_abort_requests(&state);
}

/// The same guarantee for `connection_get_query_result`, which parks on the same
/// `GET /queries/{id}/result` as `connection_get_result_set`.
///
/// Worth its own test despite sharing that endpoint: it is a different entry
/// point that returns a full result rather than a result-set handle, and it is
/// the one of the three that reaches `extract_rowset_data` — so it is the only
/// finished-query lookup where the context it observes is also forwarded onward, to
/// abort an in-flight PUT/GET transfer. Catches the same
/// marked-but-not-observing trap described on the result-set test above.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn cancelling_an_in_flight_query_result_fetch_reports_cancelled_without_aborting() {
    let (state, request_received) = hanging_server_state();
    let (addr, _server) = spawn_hanging_lookup(state.clone()).await;

    let transport = Arc::new(RustTransport::new());
    let conn = open_connection(&transport, addr).await;

    let result = cancel_once_the_request_is_on_the_wire(
        &transport,
        request_received,
        "connection_get_query_result",
        "result lookup",
        ConnectionGetQueryResultRequest {
            conn_handle: Some(conn),
            query_id: FINISHED_QUERY_ID.to_string(),
        }
        .encode_to_vec(),
    )
    .await;

    assert_cancelled(result);
    assert_hung_on(&state, &format!("/queries/{FINISHED_QUERY_ID}/result"));
    assert_no_abort_requests(&state);
}

/// Cancelling an async *submission* aborts the query server-side, like the
/// execute and prepare paths — not drop-only like the finished-query lookups.
///
/// The reason is specific to this RPC: a cancelled submission never returns its
/// `query_id`, so a query left running is one the caller cannot poll, abort, or
/// even name. `assert_aborted_the_submitted_query` matches the abort against the
/// `requestId` the mock actually saw, which is what makes this an abort *of this
/// submission* rather than of something.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn cancelling_an_in_flight_async_submission_aborts_it_server_side() {
    let (state, request_received) = hanging_server_state();
    let (addr, _server) = spawn_hanging_query(state.clone()).await;

    let transport = Arc::new(RustTransport::new());
    let stmt = statement_with_slow_query(&transport, addr).await;

    let result = cancel_once_the_request_is_on_the_wire(
        &transport,
        request_received,
        "statement_execute_async",
        "query-request",
        StatementExecuteAsyncRequest {
            stmt_handle: Some(stmt),
            bindings: None,
        }
        .encode_to_vec(),
    )
    .await;

    assert_cancelled_with_abort(result, Some(CancellationAbortOutcome::Aborted));
    assert_aborted_the_submitted_query(&state);
}

/// `connection_request_token` exchanges the master token for a session token on
/// the same untimed client, so an unanswered `POST /session/token-request`
/// blocked the caller indefinitely before it was marked.
///
/// No abort is asserted because this is not a query: cancelling drops the
/// exchange, leaving the master token untouched and any session token the server
/// minted simply unused.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn cancelling_an_in_flight_token_request_reports_cancelled() {
    let (state, request_received) = hanging_server_state();
    let (addr, _server) = spawn_hanging_token_request(state.clone()).await;

    let transport = Arc::new(RustTransport::new());
    let conn = open_connection(&transport, addr).await;

    let result = cancel_once_the_request_is_on_the_wire(
        &transport,
        request_received,
        "connection_request_token",
        "token-request",
        ConnectionTokenRequest {
            conn_handle: Some(conn),
            request_type: TokenRequestType::Issue as i32,
        }
        .encode_to_vec(),
    )
    .await;

    assert_cancelled(result);
    assert_hung_on(&state, "/session/token-request");
    assert_no_abort_requests(&state);
}

/// `connection_heartbeat` posts `/session/heartbeat` and retries while the
/// session looks expired, so an unanswered server holds the caller until the
/// request timeout. Cancelling reports `ERROR_KIND_CANCELLED` and issues no
/// abort-request, because a heartbeat submits no query.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn cancelling_an_in_flight_heartbeat_reports_cancelled_without_aborting() {
    let (state, request_received) = hanging_server_state();
    let (addr, _server) = spawn_hanging_heartbeat(state.clone()).await;

    let transport = Arc::new(RustTransport::new());
    let conn = open_connection(&transport, addr).await;

    let result = cancel_once_the_request_is_on_the_wire(
        &transport,
        request_received,
        "connection_heartbeat",
        "heartbeat",
        ConnectionHeartbeatRequest {
            conn_handle: Some(conn),
            timeout_seconds: None,
        }
        .encode_to_vec(),
    )
    .await;

    assert_cancelled(result);
    assert_hung_on(&state, "/session/heartbeat");
    assert_no_abort_requests(&state);
}

/// `connection_get_objects` runs its `SHOW` queries on `/queries/v1/query-request`.
/// Cancelling aborts the in-flight `SHOW` by the request id that request carried.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn cancelling_an_in_flight_get_objects_aborts_the_show() {
    let (state, request_received) = hanging_server_state();
    let (addr, _server) = spawn_hanging_query(state.clone()).await;

    let transport = Arc::new(RustTransport::new());
    let conn = open_connection(&transport, addr).await;

    let result = cancel_once_the_request_is_on_the_wire(
        &transport,
        request_received,
        "connection_get_objects",
        "query-request",
        ConnectionGetObjectsRequest {
            conn_handle: Some(conn),
            depth: 1,
            catalog: None,
            db_schema: None,
            table_name: None,
            table_type: Vec::new(),
            column_name: None,
        }
        .encode_to_vec(),
    )
    .await;

    assert_cancelled_with_abort(result, Some(CancellationAbortOutcome::Aborted));
    assert_hung_on(&state, "/queries/v1/query-request");
    assert_aborted_sql(&state, "SHOW DATABASES IN ACCOUNT");
}

/// `database_fetch_chunk` downloads a remote chunk over HTTP and waits for the
/// first one before returning. Cancelling drops that download and issues no
/// abort-request, because a chunk fetch submits no query.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn cancelling_an_in_flight_chunk_download_reports_cancelled_without_aborting() {
    let (state, request_received) = hanging_server_state();
    let (addr, _server) = spawn_hanging_chunk_download(state.clone()).await;

    let transport = Arc::new(RustTransport::new());
    let conn = open_connection(&transport, addr).await;

    let result = cancel_once_the_request_is_on_the_wire(
        &transport,
        request_received,
        "database_fetch_chunk",
        "chunk download",
        DatabaseFetchChunkRequest {
            conn_handle: Some(conn),
            chunks: vec![ResultChunk {
                format: ChunkFormat::ArrowIpc as i32,
                data: Some(result_chunk::Data::Remote(RemoteChunk {
                    url: format!("http://{addr}/chunk-hang"),
                    headers: HashMap::new(),
                    compressed_size: 64,
                    uncompressed_size: 64,
                })),
                row_count: Some(1),
            }],
            columns: Vec::new(),
        }
        .encode_to_vec(),
    )
    .await;

    assert_cancelled(result);
    assert_hung_on(&state, "/chunk-hang");
    assert_no_abort_requests(&state);
}

/// `result_set_get_stream` on a result with no inline rows downloads the first
/// remote chunk before returning. Cancelling drops that download and issues no
/// abort-request, because the query has already finished.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn cancelling_a_stream_open_waiting_on_its_first_chunk_reports_cancelled_without_aborting() {
    let (state, request_received) = hanging_server_state();
    state.remote_chunk_result.store(true, Ordering::SeqCst);
    let (addr, _server) = spawn_hanging_chunk_download(state.clone()).await;

    let transport = Arc::new(RustTransport::new());
    let stmt = statement_with_slow_query(&transport, addr).await;
    let executed: ExecuteQueryResponse = call(
        &transport,
        "statement_execute_query",
        StatementExecuteQueryRequest {
            stmt_handle: Some(stmt),
            bindings: None,
            timeout_seconds: None,
        },
    )
    .await;
    let Some(execute_query_response::Result::Single(single)) = executed.result else {
        panic!(
            "expected a single-statement result, got {:?}",
            executed.result
        );
    };

    let result = cancel_once_the_request_is_on_the_wire(
        &transport,
        request_received,
        "result_set_get_stream",
        "chunk download",
        ResultSetGetStreamRequest {
            result_set_handle: single.result_set_handle,
        }
        .encode_to_vec(),
    )
    .await;

    assert_cancelled(result);
    assert_hung_on(&state, "/chunk-hang");
    assert_no_abort_requests(&state);
}

fn download_stream_begin_request(conn: ConnectionHandle) -> Vec<u8> {
    ConnectionDownloadStreamBeginRequest {
        conn_handle: Some(conn),
        stage_name: DOWNLOAD_STAGE.to_string(),
        source_filename: DOWNLOAD_FILE.to_string(),
        decompress: false,
    }
    .encode_to_vec()
}

/// `connection_download_stream_begin` first runs a GET to resolve the stage
/// file. Cancelling while that GET is in flight aborts it on the server.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn cancelling_a_download_stream_begin_while_its_get_runs_aborts_the_get() {
    let (state, request_received) = hanging_server_state();
    let (addr, _server) = spawn_hanging_query(state.clone()).await;

    let transport = Arc::new(RustTransport::new());
    let conn = open_connection(&transport, addr).await;

    let result = cancel_once_the_request_is_on_the_wire(
        &transport,
        request_received,
        "connection_download_stream_begin",
        "query-request",
        download_stream_begin_request(conn),
    )
    .await;

    assert_cancelled_with_abort(result, Some(CancellationAbortOutcome::Aborted));
    assert_hung_on(&state, "/queries/v1/query-request");
    assert_aborted_sql_starting_with(
        &state,
        &format!("GET {DOWNLOAD_STAGE}/{DOWNLOAD_FILE} 'file://"),
    );
}

/// Once the GET has answered, `connection_download_stream_begin` opens the
/// cloud download and waits for its response. Cancelling then issues no
/// abort-request, because the GET has already finished.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn cancelling_a_download_stream_begin_while_the_cloud_get_opens_reports_cancelled_without_aborting()
 {
    let (state, request_received) = hanging_server_state();
    state.gcs_download_result.store(true, Ordering::SeqCst);
    let (addr, _server) = spawn_hanging_chunk_download(state.clone()).await;

    let transport = Arc::new(RustTransport::new());
    let conn = open_connection(&transport, addr).await;

    let result = cancel_once_the_request_is_on_the_wire(
        &transport,
        request_received,
        "connection_download_stream_begin",
        "cloud download",
        download_stream_begin_request(conn),
    )
    .await;

    assert_cancelled_with_abort(result, None);
    assert_hung_on(&state, "/chunk-hang");
    assert_no_abort_requests(&state);
}

/// How long the canceller waits after dispatching a `connection_download_stream_chunk`
/// call before cancelling it. The cloud body arrives during `begin`, so the mock
/// has no request to signal once the chunk call is waiting; this delay stands in.
/// Cancelling too early would leave the stream readable, and the follow-up read
/// would then hang past [`BOUND`] instead of failing, so a short delay fails the
/// test rather than passing it.
const CHUNK_CALL_SETTLE: Duration = Duration::from_millis(200);

/// Cancelling a `connection_download_stream_chunk` that waits on a stalled cloud
/// body reports `ERROR_KIND_CANCELLED` and ends the stream: the bytes the call had
/// already taken are lost, so the next read fails instead of skipping them. Close
/// still releases the session.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn cancelling_a_download_stream_chunk_ends_the_stream() {
    let (state, _request_received) = hanging_server_state();
    state.gcs_download_result.store(true, Ordering::SeqCst);
    let (addr, _server) = spawn_hanging_server(state.clone(), HangOn::ChunkBody).await;

    let transport = Arc::new(RustTransport::new());
    let conn = open_connection(&transport, addr).await;
    let begin = transport
        .handle_message(
            "DatabaseDriver",
            "connection_download_stream_begin",
            download_stream_begin_request(conn),
        )
        .await
        .expect("the stream should open once the cloud headers arrive");
    let download_handle = ConnectionDownloadStreamBeginResponse::decode(&begin[..])
        .expect("response decodes")
        .download_handle;
    let chunk_request = || {
        ConnectionDownloadStreamChunkRequest {
            download_handle,
            max_len: FULL_BODY_LEN as i64,
        }
        .encode_to_vec()
    };

    let (operation, _token) = transport.register();
    let canceller = std::thread::spawn({
        let transport = transport.clone();
        move || {
            std::thread::sleep(CHUNK_CALL_SETTLE);
            transport.cancel(operation);
        }
    });
    let result = tokio::time::timeout(
        BOUND,
        transport.handle_message_cancellable(
            "DatabaseDriver",
            "connection_download_stream_chunk",
            chunk_request(),
            operation,
        ),
    )
    .await
    .expect("cancelling must unblock connection_download_stream_chunk well inside the bound");
    canceller.join().expect("canceller thread panicked");

    assert_cancelled(result);
    assert_hung_on(&state, "/chunk-hang");
    assert_no_abort_requests(&state);

    let next = tokio::time::timeout(
        BOUND,
        transport.handle_message(
            "DatabaseDriver",
            "connection_download_stream_chunk",
            chunk_request(),
        ),
    )
    .await
    .expect("a read after a cancelled one must fail, not wait for the stalled body");
    let ex = match next {
        Err(ProtoError::Application(bytes)) => {
            DriverException::decode(&bytes[..]).expect("decodes as DriverException")
        }
        other => panic!("a read after a cancelled one must fail, got {other:?}"),
    };
    assert_eq!(
        ex.kind,
        ErrorKind::InvalidArgument as i32,
        "unexpected error: {ex:?}"
    );
    assert!(
        ex.message
            .contains("an earlier read stopped before it finished"),
        "unexpected error: {ex:?}"
    );

    let _: ConnectionDownloadStreamCloseResponse = call(
        &transport,
        "connection_download_stream_close",
        ConnectionDownloadStreamCloseRequest { download_handle },
    )
    .await;
}

/// Open an upload stream for [`UPLOAD_SQL`] and buffer a few bytes into it.
/// Neither call reaches the network.
async fn upload_stream_with_data(
    transport: &RustTransport,
    conn: ConnectionHandle,
) -> Option<UploadStreamHandle> {
    let upload_handle = call::<_, ConnectionUploadStreamBeginResponse>(
        transport,
        "connection_upload_stream_begin",
        ConnectionUploadStreamBeginRequest {
            conn_handle: Some(conn),
            target: Some(connection_upload_stream_begin_request::Target::Sql(
                UPLOAD_SQL.to_string(),
            )),
            query_tag: None,
        },
    )
    .await
    .upload_handle;
    let _: ConnectionUploadStreamChunkResponse = call(
        transport,
        "connection_upload_stream_chunk",
        ConnectionUploadStreamChunkRequest {
            upload_handle,
            data: b"payload".to_vec(),
        },
    )
    .await;
    upload_handle
}

fn upload_stream_finish_request(upload_handle: Option<UploadStreamHandle>) -> Vec<u8> {
    ConnectionUploadStreamFinishRequest { upload_handle }.encode_to_vec()
}

/// A cancelled finish has already consumed its session, so finishing it again
/// fails instead of uploading.
async fn assert_upload_session_is_gone(
    transport: &RustTransport,
    upload_handle: Option<UploadStreamHandle>,
) {
    let retry = transport
        .handle_message(
            "DatabaseDriver",
            "connection_upload_stream_finish",
            upload_stream_finish_request(upload_handle),
        )
        .await;
    let ex = match retry {
        Err(ProtoError::Application(bytes)) => {
            DriverException::decode(&bytes[..]).expect("decodes as DriverException")
        }
        other => panic!("finishing a cancelled upload again must fail, got {other:?}"),
    };
    assert_eq!(
        ex.kind,
        ErrorKind::InvalidArgument as i32,
        "unexpected error: {ex:?}"
    );
    assert!(
        ex.message.contains("Upload stream handle not found"),
        "unexpected error: {ex:?}"
    );
}

/// `connection_upload_stream_finish` first runs the PUT on the server.
/// Cancelling while that PUT is in flight aborts it there.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn cancelling_an_upload_stream_finish_while_its_put_runs_aborts_the_put() {
    let (state, request_received) = hanging_server_state();
    let (addr, _server) = spawn_hanging_query(state.clone()).await;

    let transport = Arc::new(RustTransport::new());
    let conn = open_connection(&transport, addr).await;
    let upload_handle = upload_stream_with_data(&transport, conn).await;

    let result = cancel_once_the_request_is_on_the_wire(
        &transport,
        request_received,
        "connection_upload_stream_finish",
        "query-request",
        upload_stream_finish_request(upload_handle),
    )
    .await;

    assert_cancelled_with_abort(result, Some(CancellationAbortOutcome::Aborted));
    assert_hung_on(&state, "/queries/v1/query-request");
    assert_aborted_sql(&state, UPLOAD_SQL);
    assert_upload_session_is_gone(&transport, upload_handle).await;
}

/// Once the PUT has answered, `connection_upload_stream_finish` uploads to the
/// cloud. Cancelling during an S3 multipart upload aborts that upload, so its
/// parts are not left behind, and sends no abort-request because the PUT has
/// already finished.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn cancelling_an_upload_stream_finish_during_an_s3_multipart_upload_aborts_the_upload() {
    let (state, request_received) = hanging_server_state();
    state.s3_upload_result.store(true, Ordering::SeqCst);
    let (addr, _server) = spawn_hanging_server(state.clone(), HangOn::UploadPart).await;

    let transport = Arc::new(RustTransport::new());
    let conn = open_connection(&transport, addr).await;
    let upload_handle = upload_stream_with_data(&transport, conn).await;

    let result = cancel_once_the_request_is_on_the_wire(
        &transport,
        request_received,
        "connection_upload_stream_finish",
        "S3 UploadPart",
        upload_stream_finish_request(upload_handle),
    )
    .await;

    assert_cancelled_with_abort(result, None);
    assert_hung_on(&state, &format!("/{UPLOAD_BUCKET}/{UPLOAD_FILE}"));
    assert_no_abort_requests(&state);
    let multipart_aborts = state.s3_multipart_aborts.lock().unwrap().clone();
    assert_eq!(
        multipart_aborts.len(),
        1,
        "cancelling must abort the multipart upload once; got {multipart_aborts:?}"
    );
    assert!(
        multipart_aborts[0].contains("uploadId=cancel-upload-id"),
        "the abort must name the upload that was created; got {multipart_aborts:?}"
    );
    assert_upload_session_is_gone(&transport, upload_handle).await;
}

/// `connection_send_http` forwards a caller-chosen request on the connection's
/// client, which carries no request timeout — so before it was marked, a server
/// that accepted the request and never answered blocked the calling wrapper
/// thread indefinitely with no way out. Cancelling must end it.
///
/// No abort is asserted for a different reason than the query lookups: this RPC
/// is not a query at all, so an abort-request here would target a query id the
/// caller never submitted.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn cancelling_an_in_flight_send_http_reports_cancelled() {
    let (state, request_received) = hanging_server_state();
    let (addr, _server) = spawn_hanging_send_http(state.clone()).await;

    let transport = Arc::new(RustTransport::new());
    let conn = open_connection(&transport, addr).await;

    let result = cancel_once_the_request_is_on_the_wire(
        &transport,
        request_received,
        "connection_send_http",
        SEND_HTTP_PROBE_PATH,
        ConnectionSendHttpRequest {
            conn_handle: Some(conn),
            method: "GET".to_string(),
            url: SEND_HTTP_PROBE_PATH.to_string(),
            headers: HashMap::new(),
            body: None,
        }
        .encode_to_vec(),
    )
    .await;

    assert_cancelled(result);
    assert_hung_on(&state, SEND_HTTP_PROBE_PATH);
    assert_no_abort_requests(&state);
}

/// The same guarantee once the response *headers* have already arrived, so the
/// cancel lands in `response.bytes()` rather than in `send()`.
///
/// Worth separating from the test above: a server that never answers at all is
/// the easy case — reqwest is still waiting on the first byte. The case the
/// changelog is actually about is a server that accepted the request, returned
/// `200`, and then went quiet holding the body open. Because the connection's
/// client carries no request timeout, that stalls the caller just as
/// indefinitely, and only cancellation ends it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn cancelling_send_http_while_reading_the_body_reports_cancelled() {
    let (state, request_received) = hanging_server_state();
    let (addr, _server) = spawn_hanging_send_http_body(state.clone()).await;

    let transport = Arc::new(RustTransport::new());
    let conn = open_connection(&transport, addr).await;

    let result = cancel_once_the_request_is_on_the_wire(
        &transport,
        request_received,
        "connection_send_http",
        SEND_HTTP_PROBE_PATH,
        ConnectionSendHttpRequest {
            conn_handle: Some(conn),
            method: "GET".to_string(),
            url: SEND_HTTP_PROBE_PATH.to_string(),
            headers: HashMap::new(),
            body: None,
        }
        .encode_to_vec(),
    )
    .await;

    assert_cancelled(result);
    assert_hung_on(&state, SEND_HTTP_PROBE_PATH);
    assert_no_abort_requests(&state);
}

/// A submission GS accepted but which came back without a usable `query_id` must
/// abort the query it cannot name, and report an internal error rather than
/// blaming the caller.
///
/// This is the same orphan a cancelled submission would leave, reached without any
/// cancellation: the submission's abort is disarmed once the submit future returns
/// `Ok`, so nothing covers a 200 that yields no id. Without the explicit abort the query keeps
/// running and the caller has no id to stop it with.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_async_submission_without_a_query_id_aborts_the_query_it_cannot_name() {
    let (state, _request_received) = hanging_server_state();
    state.omit_query_id.store(true, Ordering::SeqCst);
    let (addr, _server) = spawn_answering_query(state.clone()).await;

    let transport = Arc::new(RustTransport::new());
    let stmt = statement_with_slow_query(&transport, addr).await;

    let (operation, _token) = transport.register();
    let result = tokio::time::timeout(
        BOUND,
        transport.handle_message_cancellable(
            "DatabaseDriver",
            "statement_execute_async",
            StatementExecuteAsyncRequest {
                stmt_handle: Some(stmt),
                bindings: None,
            }
            .encode_to_vec(),
            operation,
        ),
    )
    .await
    .expect("an answered submission must return inside the bound");

    let ex = match result {
        Err(ProtoError::Application(bytes)) => {
            DriverException::decode(&bytes[..]).expect("decodes as DriverException")
        }
        other => panic!("a submission with no query id must fail, got {other:?}"),
    };
    assert_eq!(
        ex.kind,
        ErrorKind::InternalError as i32,
        "a missing query id is a driver/server fault, not the caller's: {ex:?}"
    );

    // The abort is the whole point: it names the query by the `requestId` the
    // submission was sent with, which is the only handle left once GS has
    // withheld the id.
    assert_aborted_the_submitted_query(&state);
}

const ABORT_QUERY_ID: &str = "00000000-0000-0000-0000-000000000001";

/// Cancelling `connection_close` drops the logout and leaves the connection
/// open. A second close can then finish, which is what shows the first one did
/// not stay in `Closing`.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn cancelling_an_in_flight_close_reopens_the_connection() {
    let (state, request_received) = hanging_server_state();
    let (addr, _server) = spawn_hanging_logout(state.clone()).await;

    let transport = Arc::new(RustTransport::new());
    let conn = open_connection(&transport, addr).await;

    let result = cancel_once_the_request_is_on_the_wire(
        &transport,
        request_received,
        "connection_close",
        "logout",
        ConnectionCloseRequest {
            conn_handle: Some(conn),
        }
        .encode_to_vec(),
    )
    .await;

    assert_cancelled(result);
    assert_hung_on(&state, "/session");
    assert_no_abort_requests(&state);

    let still_open = tokio::time::timeout(
        BOUND,
        call::<_, ConnectionIsClosedResponse>(
            &transport,
            "connection_is_closed",
            ConnectionIsClosedRequest {
                conn_handle: Some(conn),
            },
        ),
    )
    .await
    .expect("is_closed should answer");
    assert!(
        !still_open.is_closed,
        "a cancelled close must not report the connection closed"
    );

    tokio::time::timeout(
        BOUND,
        call::<_, ConnectionCloseResponse>(
            &transport,
            "connection_close",
            ConnectionCloseRequest {
                conn_handle: Some(conn),
            },
        ),
    )
    .await
    .expect("a retried close should finish once logout is answered");

    let closed = tokio::time::timeout(
        BOUND,
        call::<_, ConnectionIsClosedResponse>(
            &transport,
            "connection_is_closed",
            ConnectionIsClosedRequest {
                conn_handle: Some(conn),
            },
        ),
    )
    .await
    .expect("is_closed should answer");
    assert!(closed.is_closed, "the retried close should complete");
}

/// Cancelling `connection_abort_query` drops that abort-request and does not
/// send the cancellation cleanup's `/queries/v1/abort-request`.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn cancelling_an_in_flight_abort_query_reports_cancelled_without_a_second_abort() {
    let (state, request_received) = hanging_server_state();
    let (addr, _server) = spawn_hanging_query_abort(state.clone()).await;

    let transport = Arc::new(RustTransport::new());
    let conn = open_connection(&transport, addr).await;

    let result = cancel_once_the_request_is_on_the_wire(
        &transport,
        request_received,
        "connection_abort_query",
        "abort-request",
        ConnectionAbortQueryRequest {
            conn_handle: Some(conn),
            query_id: ABORT_QUERY_ID.to_string(),
        }
        .encode_to_vec(),
    )
    .await;

    assert_cancelled(result);
    assert_hung_on(&state, &format!("/queries/{ABORT_QUERY_ID}/abort-request"));
    assert_no_abort_requests(&state);
}

/// Cancelling `connection_commit` aborts the `COMMIT` it submitted. The session
/// cache is written only after that statement returns, so a cancel leaves it
/// unchanged.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn cancelling_an_in_flight_commit_aborts_it_server_side() {
    let (state, request_received) = hanging_server_state();
    let (addr, _server) = spawn_hanging_query(state.clone()).await;

    let transport = Arc::new(RustTransport::new());
    let conn = open_connection(&transport, addr).await;

    let result = cancel_once_the_request_is_on_the_wire(
        &transport,
        request_received,
        "connection_commit",
        "query-request",
        ConnectionCommitRequest {
            conn_handle: Some(conn),
        }
        .encode_to_vec(),
    )
    .await;

    assert_cancelled_with_abort(result, Some(CancellationAbortOutcome::Aborted));
    assert_aborted_sql(&state, "COMMIT");
    assert_hung_on(&state, "/queries/v1/query-request");
}

/// The same guarantee for `connection_rollback`. It shares
/// `execute_transaction_control` with commit, and reaches the wire through its
/// own entry point.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn cancelling_an_in_flight_rollback_aborts_it_server_side() {
    let (state, request_received) = hanging_server_state();
    let (addr, _server) = spawn_hanging_query(state.clone()).await;

    let transport = Arc::new(RustTransport::new());
    let conn = open_connection(&transport, addr).await;

    let result = cancel_once_the_request_is_on_the_wire(
        &transport,
        request_received,
        "connection_rollback",
        "query-request",
        ConnectionRollbackRequest {
            conn_handle: Some(conn),
        }
        .encode_to_vec(),
    )
    .await;

    assert_cancelled_with_abort(result, Some(CancellationAbortOutcome::Aborted));
    assert_aborted_sql(&state, "ROLLBACK");
    assert_hung_on(&state, "/queries/v1/query-request");
}

/// Cancelling `connection_set_autocommit` after connect aborts the
/// `ALTER SESSION` it submitted. The session cache is written only after that
/// statement returns.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn cancelling_an_in_flight_set_autocommit_aborts_it_server_side() {
    let (state, request_received) = hanging_server_state();
    let (addr, _server) = spawn_hanging_query(state.clone()).await;

    let transport = Arc::new(RustTransport::new());
    let conn = open_connection(&transport, addr).await;

    let result = cancel_once_the_request_is_on_the_wire(
        &transport,
        request_received,
        "connection_set_autocommit",
        "query-request",
        ConnectionSetAutocommitRequest {
            conn_handle: Some(conn),
            autocommit: true,
        }
        .encode_to_vec(),
    )
    .await;

    assert_cancelled_with_abort(result, Some(CancellationAbortOutcome::Aborted));
    assert_aborted_sql(&state, "ALTER SESSION SET AUTOCOMMIT = TRUE");
    assert_hung_on(&state, "/queries/v1/query-request");
}

/// Cancelling `connection_use_database` aborts the `USE DATABASE` it submitted.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn cancelling_an_in_flight_use_database_aborts_it_server_side() {
    let (state, request_received) = hanging_server_state();
    let (addr, _server) = spawn_hanging_query(state.clone()).await;

    let transport = Arc::new(RustTransport::new());
    let conn = open_connection(&transport, addr).await;

    let result = cancel_once_the_request_is_on_the_wire(
        &transport,
        request_received,
        "connection_use_database",
        "query-request",
        ConnectionUseDatabaseRequest {
            conn_handle: Some(conn),
            database: "OTHER".to_string(),
        }
        .encode_to_vec(),
    )
    .await;

    assert_cancelled_with_abort(result, Some(CancellationAbortOutcome::Aborted));
    assert_aborted_sql(&state, "USE DATABASE \"OTHER\"");
    assert_hung_on(&state, "/queries/v1/query-request");
}

/// Cancelling `connection_use_schema` aborts the `USE SCHEMA` it submitted.
/// The mock connection's database is `test_database`, so the statement names both.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn cancelling_an_in_flight_use_schema_aborts_it_server_side() {
    let (state, request_received) = hanging_server_state();
    let (addr, _server) = spawn_hanging_query(state.clone()).await;

    let transport = Arc::new(RustTransport::new());
    let conn = open_connection(&transport, addr).await;

    let result = cancel_once_the_request_is_on_the_wire(
        &transport,
        request_received,
        "connection_use_schema",
        "query-request",
        ConnectionUseSchemaRequest {
            conn_handle: Some(conn),
            schema: "SCH".to_string(),
            database: None,
        }
        .encode_to_vec(),
    )
    .await;

    assert_cancelled_with_abort(result, Some(CancellationAbortOutcome::Aborted));
    assert_aborted_sql(&state, "USE SCHEMA \"test_database\".\"SCH\"");
    assert_hung_on(&state, "/queries/v1/query-request");
}
