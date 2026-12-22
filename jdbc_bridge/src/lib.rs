// This crate reaches `sf_core`'s RPC dispatch through its own async layers, so
// rustc computes the layout of each operation's future from several frames
// deeper than `sf_core` does. An operation's `await` chain (settings → HTTP →
// TLS → auth/rest) is ~130 levels on its own, which clears the default
// `recursion_limit` of 128 from here and fails with
// `error: queries overflow the depth limit!`.
//
// Raising the ceiling is compile-time only and costs nothing at runtime. It is
// preferred over `Box::pin`ning individual operations in `sf_core`, because
// which operation is deepest varies by target — Linux overflows on
// `connection_get_query_result` where macOS overflows on `connection_init` — so
// boxing one arm fixes only the platform it was measured on.
//
// Two things that make this class of error easy to miss: clippy never reports it
// (it does no codegen), and dev-profile incremental builds cache the layout
// queries, so it can compile fine locally after an earlier successful build.
// Reproduce with `CARGO_INCREMENTAL=0` on a cleaned crate.
#![recursion_limit = "256"]

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{LazyLock, Mutex, OnceLock};

use java_functions::JavaFunctions;
use jni::JNIEnv;
use jni::objects::{JByteArray, JClass, JLongArray, JObject, JObjectArray, JString, JValue};
use jni::sys::{jboolean, jint, jlong, jobject, jstring};
use proto_utils::{CancellableTransport, ProtoError, Transport};
use sf_core::logging::{AsyncCallbackLayer, LogFlushHandle, LogManager};
use sf_core::protobuf::apis::RustTransport;
use sf_core::protobuf::apis::database_driver_v1::{DriverProviders, WrapperPresets};
use sf_core::telemetry::snowflake_exporter::SessionRegistry;
use sf_core::utils::sync::MutexRecoverExt;
use sf_core::wrapper_event;

mod arrow_stream;
mod java_functions;
mod native_buffer;

static JDBC_LOG_MANAGER: Mutex<Option<LogManager>> = Mutex::new(None);
static JDBC_JAVA_FUNCTIONS: Mutex<Option<JavaFunctions>> = Mutex::new(None);

fn jstring_to_string(env: &mut JNIEnv, s: &JString) -> String {
    if s.is_null() {
        return String::new();
    }
    env.get_string(s)
        .map(|js| js.to_string_lossy().into_owned())
        .unwrap_or_default()
}

struct JdbcBridge {
    runtime: tokio::runtime::Runtime,
    transport: RustTransport,
    native_buffers: native_buffer::NativeBufferRegistry,
    arrow_streams: arrow_stream::ArrowStreamRegistry,
    java_functions: Option<JavaFunctions>,
}

impl JdbcBridge {
    pub fn new() -> Self {
        let lm = JDBC_LOG_MANAGER
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
        let java_functions = JDBC_JAVA_FUNCTIONS.lock_recover().take();
        let providers = DriverProviders {
            log_manager: lm,
            wrapper_presets: WrapperPresets::jdbc(),
            ..Default::default()
        };
        Self {
            runtime: tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .build()
                .expect("Failed to create tokio runtime"),
            transport: RustTransport::new_with(providers),
            native_buffers: native_buffer::NativeBufferRegistry::new(),
            arrow_streams: arrow_stream::ArrowStreamRegistry::new(),
            java_functions,
        }
    }

    pub fn handle_message_sync(
        &self,
        service_name: &str,
        method_name: &str,
        request_bytes: Vec<u8>,
    ) -> Result<Vec<u8>, ProtoError<Vec<u8>>> {
        self.runtime.block_on(self.transport.handle_message(
            service_name,
            method_name,
            request_bytes,
        ))
    }

    fn handle_message_async<F>(
        &self,
        service_name: String,
        method_name: String,
        request_bytes: Vec<u8>,
        on_complete: F,
    ) -> u64
    where
        F: FnOnce(i32, Vec<u8>) + Send + 'static,
    {
        let (handle, _token) = self.transport.register();
        self.runtime.spawn(async move {
            let guard = java_functions::CompletionGuard::new(on_complete);
            let result = JDBC_BRIDGE
                .transport
                .handle_message_cancellable(&service_name, &method_name, request_bytes, handle)
                .await;
            let (code, bytes) = encode_result(result);
            guard.complete(code, bytes);
        });
        handle
    }
}

/// Map a transport result to the `(code, bytes)` pair the Java side decodes:
/// 0 = success, 1 = application error (proto-encoded), 2 = transport error.
fn encode_result(result: Result<Vec<u8>, ProtoError<Vec<u8>>>) -> (i32, Vec<u8>) {
    match result {
        Ok(response) => (0, response),
        Err(ProtoError::Application(error)) => (1, error),
        Err(ProtoError::Transport(message)) => (2, message.into_bytes()),
    }
}

/// Build a `CoreTransport$TransportResponse` Java object; null on any JNI error.
/// Build a `CoreTransport$TransportResponse` Java object; null on any JNI error.
fn build_transport_response(env: &mut JNIEnv, code: i32, bytes: &[u8]) -> jobject {
    let response_class = match env
        .find_class("net/snowflake/client/internal/unicore/CoreTransport$TransportResponse")
    {
        Ok(c) => c,
        Err(_) => return std::ptr::null_mut(),
    };
    let response_array = match env.byte_array_from_slice(bytes) {
        Ok(arr) => arr,
        Err(_) => return std::ptr::null_mut(),
    };
    match env.new_object(
        response_class,
        "(I[B)V",
        &[
            JValue::Int(code),
            JValue::Object(&JObject::from(response_array)),
        ],
    ) {
        Ok(obj) => obj.into_raw(),
        Err(_) => std::ptr::null_mut(),
    }
}

/// Runs a JNI entry-point body, catching any panic so it never unwinds across
/// the JNI boundary (a panic escaping an `extern "system"` fn aborts the
/// process). On panic, logs and returns `fallback`. Mirrors the `catch_unwind`
/// guarding the C API uses.
fn ffi_guard<T>(fallback: T, body: impl FnOnce() -> T) -> T {
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(body)) {
        Ok(value) => value,
        Err(_) => {
            tracing::error!("panic caught at JNI boundary");
            fallback
        }
    }
}

fn ffi_catch<T>(body: impl FnOnce() -> T) -> Option<T> {
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(body)) {
        Ok(value) => Some(value),
        Err(_) => {
            tracing::error!("panic caught at JNI boundary");
            None
        }
    }
}

fn throw_jni_panic(env: &mut JNIEnv) {
    let _ = env.throw_new(
        "java/lang/IllegalStateException",
        "panic caught at JNI boundary",
    );
}

static JDBC_BRIDGE: LazyLock<JdbcBridge> = LazyLock::new(JdbcBridge::new);

mod sflogger_layer;

static LOGGING_INITIALIZED: AtomicBool = AtomicBool::new(false);
static LOG_FLUSH_HANDLE: OnceLock<LogFlushHandle> = OnceLock::new();

#[unsafe(no_mangle)]
#[allow(non_snake_case)]
pub extern "system" fn JNI_OnLoad(jvm: *mut jni::sys::JavaVM, _: *mut u8) -> jint {
    // The tracing pipeline does not exist until initialization succeeds, so bootstrap failures
    // use stderr.
    let java_functions = match JavaFunctions::from_jvm(jvm) {
        Ok(fns) => fns,
        Err(e) => {
            eprintln!("Failed to initialize Java callback bridge: {e:?}");
            return -1;
        }
    };
    *JDBC_JAVA_FUNCTIONS.lock_recover() = Some(java_functions);
    let layer = match sflogger_layer::SFLoggerLayer::new(jvm) {
        Ok(layer) => layer,
        Err(e) => {
            eprintln!("Failed to initialize JVM logging bridge: {e:?}");
            return -1;
        }
    };
    let (layer, flush_handle) = AsyncCallbackLayer::new(move |event| layer.deliver_event(event));
    let sessions = SessionRegistry::default();
    match LogManager::with_app_sink(sf_core::logging::LoggingConfig::default(), layer, sessions) {
        Ok(lm) => {
            let dispatch = lm.dispatch().clone();
            let _ = LOG_FLUSH_HANDLE.set(flush_handle);
            *JDBC_LOG_MANAGER.lock().unwrap_or_else(|e| e.into_inner()) = Some(lm);
            match tracing::dispatcher::set_global_default(dispatch) {
                Ok(()) => LOGGING_INITIALIZED.store(true, Ordering::Release),
                Err(e) => {
                    // Logging bootstrap failure: tracing pipeline is unavailable, so report to stderr.
                    eprintln!("jdbc_bridge: log dispatcher not installed: {e}");
                }
            }
            jni::sys::JNI_VERSION_1_2
        }
        Err(e) => {
            eprintln!("Failed to initialize logging: {e:?}");
            -1
        }
    }
}

#[unsafe(no_mangle)]
#[allow(non_snake_case)]
pub extern "system" fn JNI_OnUnload(_jvm: *mut jni::sys::JavaVM, _: *mut u8) -> jint {
    0
}

/// Handle a protobuf message
///
/// # Arguments
/// * `env` - JNI environment
/// * `_class` - The calling Java class
/// * `service_name` - The service name
/// * `method_name` - The method name
/// * `request_bytes` - The request bytes
///
/// # Returns
/// A TransportResponse object containing the status code and response bytes
///
/// # Safety
/// Called from Java, so we need to be careful with the pointer.
#[unsafe(no_mangle)]
#[allow(non_snake_case)]
pub unsafe extern "system" fn Java_net_snowflake_client_internal_unicore_JNICoreTransport_nativeHandleMessage(
    mut env: JNIEnv,
    _class: JClass,
    service_name: JString,
    method_name: JString,
    request_bytes: JByteArray,
) -> jobject {
    ffi_guard(std::ptr::null_mut(), move || {
        // Convert Java strings and byte array to Rust types
        let service_name_str = match env.get_string(&service_name) {
            Ok(s) => s,
            Err(_) => return std::ptr::null_mut(),
        };
        let method_name_str = match env.get_string(&method_name) {
            Ok(s) => s,
            Err(_) => return std::ptr::null_mut(),
        };
        let request_bytes_vec = match env.convert_byte_array(&request_bytes) {
            Ok(b) => b,
            Err(_) => return std::ptr::null_mut(),
        };

        let result = JDBC_BRIDGE.handle_message_sync(
            &service_name_str.to_string_lossy(),
            &method_name_str.to_string_lossy(),
            request_bytes_vec,
        );

        let (code, bytes) = encode_result(result);
        build_transport_response(&mut env, code, &bytes)
    })
}

#[unsafe(no_mangle)]
#[allow(non_snake_case)]
pub extern "system" fn Java_net_snowflake_client_internal_unicore_JNICoreTransport_nativeHandleMessageAsync(
    mut env: JNIEnv,
    _class: JClass,
    service_name: JString,
    method_name: JString,
    request_bytes: JByteArray,
    future: JObject,
) -> jlong {
    ffi_guard(0, move || {
        let service = match env.get_string(&service_name) {
            Ok(s) => s.to_string_lossy().into_owned(),
            Err(_) => return 0,
        };
        let method = match env.get_string(&method_name) {
            Ok(s) => s.to_string_lossy().into_owned(),
            Err(_) => return 0,
        };
        let request = match env.convert_byte_array(&request_bytes) {
            Ok(b) => b,
            Err(_) => return 0,
        };
        let future_ref = match env.new_global_ref(&future) {
            Ok(r) => r,
            Err(_) => return 0,
        };
        let Some(java_functions) = JDBC_BRIDGE.java_functions.as_ref() else {
            tracing::error!("JavaFunctions not initialized; cannot submit async RPC");
            return 0;
        };
        JDBC_BRIDGE.handle_message_async(service, method, request, move |code, bytes| {
            java_functions.complete_async_message(future_ref, code, &bytes);
        }) as jlong
    })
}

/// Cancel an in-flight operation by handle. No-op for unknown/completed handles.
///
/// # Safety
/// Called from Java.
#[unsafe(no_mangle)]
#[allow(non_snake_case)]
pub extern "system" fn Java_net_snowflake_client_internal_unicore_JNICoreTransport_nativeCancel(
    _env: JNIEnv,
    _class: JClass,
    handle: jlong,
) {
    ffi_guard((), || {
        JDBC_BRIDGE.transport.cancel(handle as u64);
    });
}

#[unsafe(no_mangle)]
#[allow(non_snake_case)]
pub extern "system" fn Java_net_snowflake_client_internal_unicore_NativeArrowStream_nativeOpen(
    mut env: JNIEnv,
    _class: JClass,
    pointer: jlong,
) -> jlong {
    ffi_catch(|| match JDBC_BRIDGE.arrow_streams.open(pointer) {
        Ok(handle) => handle as jlong,
        Err(error) => {
            throw_arrow_stream_error(&mut env, &error);
            0
        }
    })
    .unwrap_or_else(|| {
        throw_jni_panic(&mut env);
        0
    })
}

#[unsafe(no_mangle)]
#[allow(non_snake_case)]
pub extern "system" fn Java_net_snowflake_client_internal_unicore_NativeArrowStream_nativeSchema(
    mut env: JNIEnv,
    _class: JClass,
    handle: jlong,
) -> jni::sys::jbyteArray {
    ffi_catch(|| match JDBC_BRIDGE.arrow_streams.schema(handle as u64) {
        Ok(schema) => match env.byte_array_from_slice(&schema) {
            Ok(array) => array.into_raw(),
            Err(error) => {
                let _ = env.throw_new("java/lang/IllegalStateException", error.to_string());
                std::ptr::null_mut()
            }
        },
        Err(error) => {
            throw_arrow_stream_error(&mut env, &error);
            std::ptr::null_mut()
        }
    })
    .unwrap_or_else(|| {
        throw_jni_panic(&mut env);
        std::ptr::null_mut()
    })
}

/// `nativeNextBatch` returns this instead of a row count when the stream is drained.
const ARROW_END_OF_STREAM: jint = -1;

/// Buffer slots each Arrow node occupies in the flat hand-off array, in this order:
/// validity, offsets, values. Matches `Column.BUFFERS_PER_NODE`.
const BUFFERS_PER_NODE: i32 = 3;

/// Fills `slots` with the next batch's buffers and returns its row count, or
/// [`ARROW_END_OF_STREAM`] at the end of the stream.
///
/// `slots` is allocated once per result set by `NativeBatchReader` and holds
/// [`BUFFERS_PER_NODE`] entries per Arrow node. Reusing it keeps the per-batch JNI
/// cost to the direct buffers themselves — no boxed row count, and no nested
/// `Object[]` graph for Java to walk and validate.
#[unsafe(no_mangle)]
#[allow(non_snake_case)]
pub extern "system" fn Java_net_snowflake_client_internal_unicore_NativeArrowStream_nativeNextBatch(
    mut env: JNIEnv,
    _class: JClass,
    handle: jlong,
    slots: JObjectArray,
) -> jint {
    ffi_catch(|| {
        let export_result = JDBC_BRIDGE
            .arrow_streams
            .export_next_batch(handle as u64, |batch| {
                let Some(batch) = batch else {
                    return Ok(ARROW_END_OF_STREAM);
                };
                fill_buffer_slots(&mut env, &slots, batch)
                    .map(|()| batch.row_count)
                    .map_err(|JniExportError(message)| message)
            });
        match export_result {
            Ok(row_count) => row_count,
            Err(error) => {
                throw_arrow_stream_error(&mut env, &error);
                ARROW_END_OF_STREAM
            }
        }
    })
    .unwrap_or_else(|| {
        throw_jni_panic(&mut env);
        ARROW_END_OF_STREAM
    })
}

/// Writes every buffer of `batch` into `slots`, walking the columns and their
/// children in the same pre-order `Column.bind` walks the decoded schema: each node
/// takes [`BUFFERS_PER_NODE`] slots, a parent before its children.
///
/// The slot count is derived from the schema on both sides, so a mismatch means the
/// batch does not have the shape the schema promised; that is an error rather than a
/// partial fill, because Java would otherwise bind one node's buffers onto another.
fn fill_buffer_slots(
    env: &mut JNIEnv,
    slots: &JObjectArray,
    batch: &arrow_stream::BatchRef,
) -> Result<(), JniExportError> {
    let capacity = env.get_array_length(slots)?;
    let mut next = 0;
    for column in &batch.columns {
        next = fill_array_slots(env, slots, capacity, next, column)?;
    }
    if next != capacity {
        return Err(JniExportError(format!(
            "Arrow batch filled {next} of {capacity} buffer slots"
        )));
    }
    Ok(())
}

fn fill_array_slots(
    env: &mut JNIEnv,
    slots: &JObjectArray,
    capacity: i32,
    base: i32,
    array: &arrow_stream::ArrayRef,
) -> Result<i32, JniExportError> {
    if base > capacity - BUFFERS_PER_NODE {
        return Err(JniExportError(format!(
            "Arrow batch needs more than {capacity} buffer slots"
        )));
    }
    // Null every role first: a role this batch does not carry must not be left holding
    // the previous batch's freed buffer.
    for offset in 0..BUFFERS_PER_NODE {
        env.set_object_array_element(slots, base + offset, JObject::null())?;
    }
    let mut seen = 0u8;
    for buffer in &array.buffers {
        let offset = match buffer.role {
            arrow_stream::BUFFER_VALIDITY => 0,
            arrow_stream::BUFFER_OFFSETS => 1,
            arrow_stream::BUFFER_VALUES => 2,
            other => {
                return Err(JniExportError(format!("unknown Arrow buffer role {other}")));
            }
        };
        if seen & (1 << offset) != 0 {
            return Err(JniExportError(format!(
                "duplicate Arrow buffer role {} on column export",
                buffer.role
            )));
        }
        seen |= 1 << offset;
        if buffer.length == 0 {
            // An empty buffer has no address to export; the slot stays null and Java
            // binds its own empty buffer.
            continue;
        }
        let direct = wrap_buffer(env, buffer)?;
        env.set_object_array_element(slots, base + offset, &direct)?;
        // `slots` is the owning reference now. Releasing the local keeps the frame flat
        // for a wide batch instead of accumulating one reference per buffer.
        env.delete_local_ref(direct)?;
    }
    let mut next = base + BUFFERS_PER_NODE;
    for child in &array.children {
        next = fill_array_slots(env, slots, capacity, next, child)?;
    }
    Ok(next)
}

fn throw_arrow_stream_error(env: &mut JNIEnv, error: &arrow_stream::ArrowStreamError) {
    let _ = env.throw_new("java/lang/IllegalStateException", error.java_message());
}

struct JniExportError(String);

impl From<String> for JniExportError {
    fn from(message: String) -> Self {
        Self(message)
    }
}

impl From<jni::errors::Error> for JniExportError {
    fn from(error: jni::errors::Error) -> Self {
        Self(error.to_string())
    }
}

fn wrap_buffer<'local>(
    env: &mut JNIEnv<'local>,
    buffer: &arrow_stream::BufferRef,
) -> Result<JObject<'local>, JniExportError> {
    if buffer.address == 0 {
        return Err(JniExportError(
            "arrow buffer has a null address".to_string(),
        ));
    }
    // Java `ByteBuffer.capacity()` is a signed `int`. A buffer whose length does not fit becomes
    // an error here, not a silently truncated direct view.
    if i32::try_from(buffer.length).is_err() {
        return Err(JniExportError(format!(
            "Arrow buffer length {} exceeds Java ByteBuffer capacity",
            buffer.length
        )));
    }
    // SAFETY: `buffer.address` is non-null and points into the `RecordBatch` that `StreamState`
    // owns for this handle. `export_next_batch` holds the stream mutex for this call. The direct
    // buffer aliases that memory until the next `next_batch` or `close` on this stream.
    let direct = unsafe { env.new_direct_byte_buffer(buffer.address as *mut u8, buffer.length)? };
    Ok(JObject::from(direct))
}

#[unsafe(no_mangle)]
#[allow(non_snake_case)]
pub extern "system" fn Java_net_snowflake_client_internal_unicore_NativeArrowStream_nativeClose(
    _env: JNIEnv,
    _class: JClass,
    handle: jlong,
) {
    ffi_guard((), || JDBC_BRIDGE.arrow_streams.close(handle as u64));
}

#[unsafe(no_mangle)]
#[allow(non_snake_case)]
pub extern "system" fn Java_net_snowflake_client_internal_unicore_NativeBuffer_nativeAllocate(
    mut env: JNIEnv,
    _class: JClass,
    bytes: JByteArray,
    out: JLongArray,
) -> jstring {
    ffi_guard(std::ptr::null_mut(), || {
        let bytes = match env.convert_byte_array(&bytes) {
            Ok(bytes) => bytes,
            Err(error) => return java_string(&mut env, &error.to_string()),
        };
        let (handle, address) = match JDBC_BRIDGE.native_buffers.allocate(bytes) {
            Ok(allocation) => allocation,
            Err(error) => return java_string(&mut env, &error),
        };
        if let Err(error) = env.set_long_array_region(&out, 0, &[handle as jlong, address as jlong])
        {
            JDBC_BRIDGE.native_buffers.release(handle);
            return java_string(&mut env, &error.to_string());
        }
        std::ptr::null_mut()
    })
}

fn java_string(env: &mut JNIEnv, message: &str) -> jstring {
    env.new_string(message)
        .map(|value| value.into_raw())
        .unwrap_or(std::ptr::null_mut())
}

#[unsafe(no_mangle)]
#[allow(non_snake_case)]
pub extern "system" fn Java_net_snowflake_client_internal_unicore_NativeBuffer_nativeRelease(
    _env: JNIEnv,
    _class: JClass,
    handle: jlong,
) {
    ffi_guard((), || JDBC_BRIDGE.native_buffers.release(handle as u64));
}

#[unsafe(no_mangle)]
#[allow(non_snake_case)]
pub extern "system" fn Java_net_snowflake_client_internal_unicore_NativeBuffer_nativeAllocatedBytes(
    _env: JNIEnv,
    _class: JClass,
) -> jlong {
    ffi_guard(0, || JDBC_BRIDGE.native_buffers.allocated_bytes() as jlong)
}

#[unsafe(no_mangle)]
#[allow(non_snake_case)]
pub extern "system" fn Java_net_snowflake_client_internal_unicore_NativeBuffer_nativeView(
    mut env: JNIEnv,
    _class: JClass,
    address: jlong,
    length: jint,
) -> jobject {
    ffi_guard(std::ptr::null_mut(), || {
        if address == 0 || length < 0 {
            return std::ptr::null_mut();
        }
        // SAFETY: the Java caller keeps `[address, address + length)` readable for the life of
        // the returned `ByteBuffer`; nothing here checks where that memory came from.
        match unsafe { env.new_direct_byte_buffer(address as *mut u8, length as usize) } {
            Ok(buffer) => buffer.into_raw(),
            Err(_) => std::ptr::null_mut(),
        }
    })
}

#[unsafe(no_mangle)]
#[allow(non_snake_case)]
pub extern "system" fn Java_net_snowflake_client_internal_unicore_CoreLoggingBridge_nativeIsTroubleshooting(
    _env: JNIEnv,
    _class: JClass,
) -> jint {
    i32::from(JDBC_BRIDGE.transport.is_troubleshooting())
}

#[unsafe(no_mangle)]
#[allow(non_snake_case)]
pub extern "system" fn Java_net_snowflake_client_internal_unicore_CoreLoggingBridge_nativeLogEvent(
    mut env: JNIEnv,
    _class: JClass,
    level: jint,
    message: JString,
    file: JString,
    line: jint,
    function: JString,
    logger_name: JString,
) -> jint {
    // Prevent unwinding across the JNI boundary; any panic becomes status 2.
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        if !LOGGING_INITIALIZED.load(Ordering::Acquire) {
            return 1;
        }

        let message = jstring_to_string(&mut env, &message);
        let file = jstring_to_string(&mut env, &file);
        let function = jstring_to_string(&mut env, &function);
        let logger_name = jstring_to_string(&mut env, &logger_name);

        wrapper_event!(
            level,
            message = message,
            file = file,
            function = function,
            line = line,
            logger_name = logger_name,
        );
        0
    }))
    .unwrap_or(2)
}

#[unsafe(no_mangle)]
#[allow(non_snake_case)]
pub extern "system" fn Java_net_snowflake_client_internal_unicore_CoreLoggingBridge_nativeFlushLogs(
    _env: JNIEnv,
    _class: JClass,
    timeout_ms: jlong,
) -> jboolean {
    let millis = u64::try_from(timeout_ms).unwrap_or(0);
    let timeout = std::time::Duration::from_millis(millis);
    u8::from(ffi_guard(false, || {
        LOG_FLUSH_HANDLE.get().is_none_or(|h| h.flush(timeout))
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bridge_new_succeeds_without_log_manager() {
        // LogManager::get() returns None when not initialised; construction must not panic.
        let _bridge = JdbcBridge::new();
    }

    #[test]
    fn handle_message_async_invokes_completion_callback_with_encoded_result() {
        let (tx, rx) = std::sync::mpsc::channel();
        let handle = JDBC_BRIDGE.handle_message_async(
            "UnknownService".into(),
            "whatever".into(),
            vec![],
            move |code, bytes| {
                let _ = tx.send((code, bytes));
            },
        );
        assert_ne!(handle, 0);
        let (code, bytes) = rx
            .recv_timeout(std::time::Duration::from_secs(5))
            .expect("completion callback fired");
        assert_eq!(code, 2, "unknown service should map to a transport error");
        assert!(String::from_utf8_lossy(&bytes).contains("Unknown API"));
    }

    #[test]
    fn fips_status_matches_fips_feature() {
        assert_eq!(sf_core::tls::fips_status().is_fips, cfg!(feature = "fips"));
    }

    #[test]
    fn driver_get_fips_status_rpc_matches_fips_feature() {
        use sf_core::protobuf::apis::database_driver_v1::{
            DatabaseDriverClientBlockingExt, database_driver_client,
        };
        use sf_core::protobuf::generated::database_driver_v1::DriverGetFipsStatusRequest;

        let status = database_driver_client()
            .driver_get_fips_status_blocking(DriverGetFipsStatusRequest {})
            .expect("no-connection status RPC must succeed");
        assert_eq!(status.is_fips, cfg!(feature = "fips"));
    }
}
