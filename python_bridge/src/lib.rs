#[cfg(feature = "native-arrow")]
mod arrow;
mod runtime;
mod token_cache;

use std::path::PathBuf;
use std::sync::atomic::AtomicUsize;
use std::sync::{Arc, OnceLock, mpsc};
use std::time::Duration;

use futures::FutureExt;
use proto_utils::{CancellableTransport, ProtoError};
use pyo3::exceptions::PyException;
use pyo3::prelude::*;
use pyo3::types::{PyAny, PyBytes};
use pyo3_async_runtimes::tokio::future_into_py;
use sf_core::apis::database_driver_v1::{DatabaseDriverV1, DriverProviders, WrapperPresets};
use sf_core::config::rest_parameters::{
    BrowserOpenFn, RedirectInputError, RedirectInputFlow, RedirectInputFn, RedirectInputRequest,
};
use sf_core::config::toml_loader::FilePermissionCheck;
use sf_core::handle_manager::Handle;
use sf_core::logging::{CallbackLayer, LogManager, LoggingConfig, NormalizedEvent};
use sf_core::perf_timing;
use sf_core::protobuf::apis::RustTransport;
use sf_core::sensitive::SensitiveString;
use sf_core::telemetry::snowflake_exporter::SessionRegistry;
use sf_core::token_cache::{BackendTokenCache, TokenCache};
use tokio_util::sync::CancellationToken;
use tracing::instrument::WithSubscriber;

use crate::token_cache::{
    BACKEND_CALL_TIMEOUT, CallLimits, MAX_BACKEND_CALLS_IN_FLIGHT, PyBackend,
};

#[cfg(feature = "native-arrow")]
use crate::arrow::{ArrowStreamIterator, ArrowStreamTableIterator, AsyncArrowStreamIterator};
use crate::runtime::{BUILD_FAILED, RuntimeUnavailable, runtime};

static BRIDGE: OnceLock<Bridge> = OnceLock::new();

#[cfg(feature = "native-arrow")]
pub(crate) fn initialized_bridge() -> Option<&'static Bridge> {
    BRIDGE.get()
}

fn bridge_log_guard() -> Option<tracing::dispatcher::DefaultGuard> {
    BRIDGE
        .get()
        .map(|bridge| tracing::dispatcher::set_default(&bridge.dispatch))
}

pub(crate) struct Bridge {
    pub(crate) transport: RustTransport,
    pub(crate) dispatch: tracing::dispatcher::Dispatch,
    token_cache_calls_in_flight: Arc<AtomicUsize>,
}

impl Bridge {
    fn new(logger_callback: Py<PyAny>) -> Self {
        let layer = CallbackLayer::new(move |event| python_log_callback(&logger_callback, event));
        let sessions = SessionRegistry::default();
        let lm = LogManager::with_app_sink(LoggingConfig::default(), layer, sessions)
            .expect("Failed to initialize logging");
        let dispatch = lm.dispatch().clone();
        let providers = DriverProviders {
            log_manager: Some(lm),
            wrapper_presets: WrapperPresets::python(),
            ..Default::default()
        };
        Self {
            transport: RustTransport::new_with(providers),
            dispatch,
            token_cache_calls_in_flight: Arc::new(AtomicUsize::new(0)),
        }
    }
}

/// Forwards a core tracing event to the Python logger callable from [`init`].
///
/// Level encoding: 0=ERROR, 1=WARN, 2=INFO, 3 or higher=DEBUG.
/// `logger_name` is empty for core-originated events (Python uses
/// `snowflake.connector._core`); set for wrapper round-trip events.
///
/// Uses `eprintln` on failure — must not use tracing here (would recurse into this sink).
fn python_log_callback(logger_callback: &Py<PyAny>, event: NormalizedEvent) {
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        // `try_attach` returns `None` only when the interpreter cannot be attached
        // (e.g. finalizing or finalized); panics inside the closure still unwind to `catch_unwind`.
        let _ = Python::try_attach(|py| {
            if let Err(e) = logger_callback.call(
                py,
                (
                    event.level,
                    event.message,
                    event.file,
                    event.line,
                    event.function,
                    event.logger_name,
                ),
                None,
            ) {
                eprintln!("python log callback failed: {e}");
            }
        });
    }))
    .inspect_err(|_| eprintln!("python log callback panicked"));
}

/// How often a blocking [`call_proto`] re-enters Python to run pending signal
/// handlers and caller-thread jobs. Python runs handlers only on the main
/// thread between bytecodes, so without this a `KeyboardInterrupt` or a
/// raising `SIGALRM` handler waits for the whole call.
const SIGNAL_CHECK_INTERVAL: Duration = Duration::from_millis(100);

/// How long a blocking [`call_proto`] keeps waiting after an interrupt has
/// cancelled the operation. Longer than core's own wait for cancellation
/// cleanup, so a submitted query's abort-request is sent before the caller
/// returns; operations that do not observe the token are abandoned once it
/// passes.
const CANCEL_WAIT: Duration = Duration::from_secs(10);

type CallerThreadJob = Box<dyn FnOnce(Python<'_>) -> Option<PyErr> + Send>;

thread_local! {
    static CALLER_THREAD_JOBS: (mpsc::Sender<CallerThreadJob>, mpsc::Receiver<CallerThreadJob>) =
        mpsc::channel();
}

fn run_caller_thread_jobs(py: Python<'_>) -> Option<PyErr> {
    let jobs: Vec<CallerThreadJob> = CALLER_THREAD_JOBS.with(|(_, jobs)| jobs.try_iter().collect());
    let mut interrupt = None;
    for job in jobs {
        if let Some(err) = job(py) {
            interrupt.get_or_insert(err);
        }
    }
    interrupt
}

fn pending_signal_exception() -> Option<PyErr> {
    Python::attach(|py| run_caller_thread_jobs(py).or_else(|| py.check_signals().err()))
}

/// Waits for `task` on the calling thread, calling `check` between waits with
/// the runtime context released so a signal handler may re-enter the driver.
///
/// The first exception from `check` cancels `cancel_token`; the wait continues
/// for up to [`CANCEL_WAIT`] so core can abort the server-side query, and the
/// exception is returned with the task's result. A second exception, or
/// reaching [`CANCEL_WAIT`], abandons the task and returns `None` in place of
/// its result. An abandoned task keeps running detached.
fn await_interruptibly<T>(
    runtime: &tokio::runtime::Runtime,
    mut task: tokio::task::JoinHandle<T>,
    cancel_token: &CancellationToken,
    mut check: impl FnMut() -> Option<PyErr>,
) -> (Option<Result<T, tokio::task::JoinError>>, Option<PyErr>) {
    let mut interrupt = None;
    let mut waited_since_cancel = Duration::ZERO;
    loop {
        let waited = runtime
            .block_on(async { tokio::time::timeout(SIGNAL_CHECK_INTERVAL, &mut task).await });
        if let Ok(joined) = waited {
            return (Some(joined), interrupt);
        }
        if interrupt.is_some() {
            waited_since_cancel += SIGNAL_CHECK_INTERVAL;
            if waited_since_cancel >= CANCEL_WAIT {
                return (None, interrupt);
            }
        }
        if let Some(err) = check() {
            if interrupt.is_some() {
                return (None, interrupt);
            }
            cancel_token.cancel();
            interrupt = Some(err);
        }
    }
}

/// Initialize the core state: logging and transport.
///
/// Called by the Python connector at import time, before any proto call. Starts
/// no threads: the tokio runtime is built by the first call that needs it.
///
/// Returns `(status, troubleshooting_enabled)` where:
/// - `status`: `0` = success, non-zero = failure
/// - `troubleshooting_enabled`: whether troubleshooting mode is active at init time
///
/// If already initialised, returns success with the current troubleshooting flag
/// without creating another [`Bridge`].
#[pyfunction]
pub fn init(_py: Python, logger_callback: Py<PyAny>) -> (u32, bool) {
    // Prevent unwinding across the FFI boundary; any panic becomes status 1.
    // Detail stays on stderr via expect messages; Python raises from the status.
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let bridge = BRIDGE.get_or_init(|| Bridge::new(logger_callback));
        (0, bridge.transport.is_troubleshooting())
    }))
    .unwrap_or_else(|_| {
        eprintln!("Failed to initialize core");
        (1, false)
    })
}

/// Emit a wrapper-originated log event through the tracing pipeline.
///
/// Uses the same level encoding as the inbound wrapper log callback:
/// 0=ERROR, 1=WARN, 2=INFO, 3 or higher=DEBUG.
///
/// Returns `0` on success, `1` when the pipeline is uninitialised, and `2` if the body panics.
#[pyfunction]
pub fn log_event(
    level: u32,
    message: &str,
    file: &str,
    line: u32,
    function: &str,
    logger_name: &str,
) -> u32 {
    // Prevent unwinding across the FFI boundary; any panic becomes status 2.
    std::panic::catch_unwind(|| {
        let Some(bridge) = BRIDGE.get() else {
            return 1;
        };
        let _logging_guard = tracing::dispatcher::set_default(&bridge.dispatch);
        sf_core::wrapper_event!(
            level,
            message = message,
            file = file,
            function = function,
            line = line,
            logger_name = logger_name,
        );
        0
    })
    .unwrap_or(2)
}

fn spawn_call(
    runtime: &tokio::runtime::Runtime,
    bridge: &'static Bridge,
    api: String,
    method: String,
    request: Vec<u8>,
    handle: u64,
) -> tokio::task::JoinHandle<Result<Vec<u8>, ProtoError<Vec<u8>>>> {
    runtime.spawn(
        async move {
            std::panic::AssertUnwindSafe(
                bridge
                    .transport
                    .handle_message_cancellable(&api, &method, request, handle),
            )
            .catch_unwind()
            .await
            .unwrap_or_else(|_| Err(ProtoError::Transport("sf_core panic in async task".into())))
        }
        .with_subscriber(bridge.dispatch.clone()),
    )
}

/// Synchronous proto API call. Releases the GIL and blocks until complete.
///
/// Returns `(status_code, response_bytes)` where status is:
/// - `0` — success
/// - `1` — application error (response holds the error payload)
/// - `2` — transport error (including panics / missing init caught at this boundary)
///
/// Raises `ProgrammingError` in a process forked after the core was first used.
///
/// Raises the exception of a Python signal handler that runs during the call
/// (`KeyboardInterrupt`, or whatever a `SIGALRM` handler raises). The operation
/// is cancelled first, which aborts a submitted query server-side, and the call
/// waits up to 10 seconds for that cleanup. A second exception or the end of
/// that wait abandons the call, which keeps running detached; operations that
/// do not observe cancellation are abandoned this way. The exception is raised
/// even when the operation completed during the wait, so the caller cannot tell
/// whether a state-changing call took effect.
#[pyfunction]
fn call_proto<'py>(
    py: Python<'py>,
    api: &str,
    method: &str,
    request: &[u8],
) -> PyResult<(u32, Bound<'py, PyBytes>)> {
    let Some(bridge) = BRIDGE.get() else {
        return Ok((2, PyBytes::new(py, b"init was not called")));
    };
    let runtime = match runtime() {
        Ok(runtime) => runtime,
        Err(RuntimeUnavailable::BuildFailed) => {
            return Ok((2, PyBytes::new(py, BUILD_FAILED.as_bytes())));
        }
        Err(unavailable) => return Err(unavailable.into_py_err(py)),
    };
    let api = api.to_owned();
    let method = method.to_owned();
    let request = request.to_vec();
    let (code, bytes) = py.detach(|| {
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _logging_guard = tracing::dispatcher::set_default(&bridge.dispatch);
            let (handle, cancel_token) = bridge.transport.register();
            let task = spawn_call(runtime, bridge, api, method, request, handle);
            let (joined, interrupt) =
                await_interruptibly(runtime, task, &cancel_token, pending_signal_exception);
            if let Some(interrupt) = interrupt {
                return Err(interrupt);
            }
            let result = match joined {
                Some(Ok(result)) => result,
                Some(Err(e)) => Err(ProtoError::Transport(format!("task join error: {e}"))),
                None => Err(ProtoError::Transport("call abandoned".into())),
            };
            Ok(match result {
                Ok(bytes) => (0, bytes),
                Err(ProtoError::Application(e)) => (1, e),
                Err(ProtoError::Transport(e)) => (2, e.into_bytes()),
            })
        }))
        .unwrap_or_else(|_| Ok((2, b"sf_core panic in call_proto".to_vec())))
    })?;
    Ok((code, PyBytes::new(py, &bytes)))
}

/// Async proto API call. Returns a Python awaitable → `(status_code, response)`.
///
/// Same status-code contract as [`call_proto`]: protocol-level failures return
/// `(u32, bytes)`. Raises `ProgrammingError` in a process forked after the core
/// was first used, and `RuntimeError` when the tokio runtime could not be
/// built. Signal handlers are Python's event loop's concern, so no signal
/// exception is raised from here.
///
/// Python cancel drops the awaitable which fires the CancellationToken.
#[pyfunction]
fn call_proto_async<'py>(
    py: Python<'py>,
    api: &str,
    method: &str,
    request: &[u8],
) -> PyResult<Bound<'py, PyAny>> {
    let runtime = runtime().map_err(|unavailable| unavailable.into_py_err(py))?;
    // No bridge → return a ready future with status 2, same as the sync path
    let Some(bridge) = BRIDGE.get() else {
        return future_into_py(py, async { Ok((2, b"init was not called".to_vec())) });
    };

    let api = api.to_owned();
    let method = method.to_owned();
    let request = request.to_vec();

    let (handle, cancel_token) = bridge.transport.register();

    let join_handle = spawn_call(runtime, bridge, api, method, request, handle);

    // Waiter: what Python actually awaits; dropping it fires the cancel token
    future_into_py(py, async move {
        let _cancel_guard = cancel_token.drop_guard();
        let result = join_handle
            .await
            .unwrap_or_else(|e| Err(ProtoError::Transport(format!("task join error: {e}"))));
        Ok(match result {
            Ok(bytes) => (0, bytes),
            Err(ProtoError::Application(e)) => (1, e),
            Err(ProtoError::Transport(e)) => (2, e.into_bytes()),
        })
    })
}

/// Register `opener` as the connection's browser opener for EXTERNALBROWSER and
/// OAUTH_AUTHORIZATION_CODE logins, replacing the system browser launch.
///
/// Core calls `opener(url)` from a worker thread, never the thread that called
/// `connection_init`. The return value is ignored; a raised exception fails the
/// login with the exception text.
///
/// Returns `0` on success, `1` for an unknown connection handle, `2` when
/// `init` was not called, and `3` when the tokio runtime could not be built.
/// Raises `ProgrammingError` in a process forked after the core was first used.
#[pyfunction]
fn connection_set_browser_opener(
    py: Python,
    conn_id: i64,
    conn_magic: i64,
    opener: Py<PyAny>,
) -> PyResult<u32> {
    let opener: BrowserOpenFn = Arc::new(move |url: &str| {
        Python::attach(|py| {
            opener
                .call1(py, (url,))
                .map(|_| ())
                .map_err(|e| e.to_string())
        })
    });
    set_connection_hook(py, conn_id, conn_magic, |driver, handle| {
        driver.connection_set_browser_opener(handle, opener)
    })
}

/// Register `provider` as the connection's redirect-input provider for
/// EXTERNALBROWSER and OAUTH_AUTHORIZATION_CODE logins whose system browser
/// cannot be opened.
///
/// Core calls `provider(authorize_url, authenticator)`, where `authenticator`
/// is `"EXTERNALBROWSER"` or `"OAUTH_AUTHORIZATION_CODE"`, and waits for the
/// URL it returns with no time limit. With `on_calling_thread`, the call runs
/// on the thread that registered the provider while that thread is blocked in
/// `call_proto`, so `connection_init` must be called from it with
/// `call_proto`. Without it, the call runs on a blocking worker thread.
/// Returning `None` leaves the login waiting on the loopback listener; a raised
/// exception fails the login with the exception text. On the calling thread, an
/// exception that is not an `Exception` subclass, such as `KeyboardInterrupt`,
/// is also raised from `call_proto`.
///
/// Returns `0` on success, `1` for an unknown connection handle, `2` when
/// `init` was not called, and `3` when the tokio runtime could not be built.
/// Raises `ProgrammingError` in a process forked after the core was first used.
#[pyfunction]
fn connection_set_redirect_input_provider(
    py: Python,
    conn_id: i64,
    conn_magic: i64,
    provider: Py<PyAny>,
    on_calling_thread: bool,
) -> PyResult<u32> {
    let provider = Arc::new(provider);
    let provider = if on_calling_thread {
        redirect_input_on_calling_thread(
            provider,
            CALLER_THREAD_JOBS.with(|(jobs, _)| jobs.clone()),
        )
    } else {
        redirect_input_on_blocking_thread(provider)
    };
    set_connection_hook(py, conn_id, conn_magic, |driver, handle| {
        driver.connection_set_redirect_input_provider(handle, provider)
    })
}

fn set_connection_hook<F, Fut, E>(
    py: Python<'_>,
    conn_id: i64,
    conn_magic: i64,
    set: F,
) -> PyResult<u32>
where
    F: FnOnce(&'static DatabaseDriverV1, Handle) -> Fut + Send,
    Fut: Future<Output = Result<(), E>>,
{
    let Some(bridge) = BRIDGE.get() else {
        return Ok(2);
    };
    let runtime = match runtime() {
        Ok(runtime) => runtime,
        Err(RuntimeUnavailable::BuildFailed) => return Ok(3),
        Err(unavailable) => return Err(unavailable.into_py_err(py)),
    };
    let handle = Handle {
        id: conn_id as u64,
        magic: conn_magic as u64,
    };
    Ok(py.detach(|| {
        let _logging_guard = tracing::dispatcher::set_default(&bridge.dispatch);
        match runtime.block_on(set(bridge.transport.database_driver(), handle)) {
            Ok(()) => 0,
            Err(_) => 1,
        }
    }))
}

fn call_redirect_input(
    py: Python<'_>,
    provider: &Py<PyAny>,
    request: &RedirectInputRequest,
) -> PyResult<Option<SensitiveString>> {
    let authenticator = match request.flow {
        RedirectInputFlow::ExternalBrowser => "EXTERNALBROWSER",
        RedirectInputFlow::OAuthAuthorizationCode => "OAUTH_AUTHORIZATION_CODE",
    };
    provider
        .call1(py, (request.authorize_url.reveal().as_str(), authenticator))?
        .extract::<Option<String>>(py)
        .map(|answer| answer.map(SensitiveString::from))
}

fn redirect_input_failed(reason: impl ToString) -> RedirectInputError {
    RedirectInputError {
        reason: reason.to_string(),
    }
}

fn redirect_input_on_blocking_thread(provider: Arc<Py<PyAny>>) -> RedirectInputFn {
    Arc::new(move |request: RedirectInputRequest| {
        let provider = Arc::clone(&provider);
        Box::pin(async move {
            tokio::task::spawn_blocking(move || {
                Python::attach(|py| {
                    call_redirect_input(py, &provider, &request).map_err(redirect_input_failed)
                })
            })
            .await
            .unwrap_or_else(|e| Err(redirect_input_failed(e)))
        })
    })
}

fn redirect_input_on_calling_thread(
    provider: Arc<Py<PyAny>>,
    jobs: mpsc::Sender<CallerThreadJob>,
) -> RedirectInputFn {
    Arc::new(move |request: RedirectInputRequest| {
        let provider = Arc::clone(&provider);
        let jobs = jobs.clone();
        Box::pin(async move {
            let (answer_tx, answer_rx) = tokio::sync::oneshot::channel();
            let job: CallerThreadJob = Box::new(move |py| {
                if answer_tx.is_closed() {
                    return None;
                }
                match call_redirect_input(py, &provider, &request) {
                    Ok(answer) => {
                        let _ = answer_tx.send(Ok(answer));
                        None
                    }
                    Err(err) => {
                        let interrupt =
                            (!err.is_instance_of::<PyException>(py)).then(|| err.clone_ref(py));
                        let _ = answer_tx.send(Err(redirect_input_failed(&err)));
                        interrupt
                    }
                }
            });
            jobs.send(job).map_err(|_| {
                redirect_input_failed("the thread that started the login has exited")
            })?;
            answer_rx.await.unwrap_or_else(|_| {
                Err(redirect_input_failed(
                    "the thread that started the login exited before prompting",
                ))
            })
        })
    })
}

/// Send core token cache reads, writes, and removals to `backend`, or back to
/// the core's own cache when `backend` is `None`.
///
/// `backend` provides `read(key) -> str | None`, `write(key, token)`, and
/// `remove(key)`. Each call runs on its own thread and counts as failed after
/// 30 seconds. At most 32 calls run at once; further calls fail without
/// running. Raises `RuntimeError` when `init` has not been called.
#[pyfunction]
#[pyo3(signature = (backend=None))]
fn set_token_cache_backend(backend: Option<Bound<'_, PyAny>>) -> PyResult<()> {
    let bridge = BRIDGE.get().ok_or_else(|| {
        pyo3::exceptions::PyRuntimeError::new_err("sf_core_python.init has not been called")
    })?;
    let cache = backend.map(|backend| {
        let limits = CallLimits {
            timeout: BACKEND_CALL_TIMEOUT,
            max_in_flight: MAX_BACKEND_CALLS_IN_FLIGHT,
            in_flight: Arc::clone(&bridge.token_cache_calls_in_flight),
        };
        Arc::new(BackendTokenCache::new(
            PyBackend::new(backend.unbind(), limits),
            bridge.dispatch.clone(),
        )) as Arc<dyn TokenCache>
    });
    bridge
        .transport
        .database_driver()
        .set_token_cache_override(cache);
    Ok(())
}

/// Returns the service name the core stores cached tokens under.
#[pyfunction]
fn token_cache_service_name() -> &'static str {
    sf_core::token_cache::KEYRING_SERVICE_NAME
}

/// Returns True if perf_timing feature is compiled in.
#[pyfunction]
fn perf_enabled() -> bool {
    perf_timing::perf_enabled()
}

/// Read-and-reset perf counters. Returns (batch_wait_ns, chunk_download_ns, arrow_decode_ns).
#[pyfunction]
fn get_perf_data() -> (u64, u64, u64) {
    let d = perf_timing::get_perf_data();
    (
        d.core_batch_wait_ns,
        d.core_chunk_download_ns,
        d.core_arrow_decode_ns,
    )
}

/// Reset perf counters without reading.
#[pyfunction]
fn reset_perf_metrics() {
    perf_timing::reset_perf_counters();
}

/// Returns True if the ``native-arrow`` Cargo feature is compiled in.
#[pyfunction]
fn native_arrow_enabled() -> bool {
    cfg!(feature = "native-arrow")
}

/// Split a SQL script into statements.
///
/// Each item is the statement text and a PUT/GET flag: `True` for `PUT` and
/// `GET`, `False` for other statements and `!` commands, and `None` when the
/// text is empty or comment-only. The delimiter is rewritten as `;`.
///
/// An unterminated quote, block comment, or dollar quote keeps the rest of
/// the script in that statement. An empty delimiter raises `ValueError`.
#[pyfunction]
fn split_sql_script(
    sql: &str,
    delimiter: &str,
    remove_comments: bool,
) -> PyResult<Vec<(String, Option<bool>)>> {
    let options = sf_core::sql_script::SplitOptions {
        delimiter: delimiter.to_owned(),
        remove_comments,
    };
    sf_core::sql_script::split_sql_script(sql, &options)
        .map(|spans| {
            spans
                .into_iter()
                .map(|span| (span.text, span.is_file_transfer))
                .collect()
        })
        .map_err(|err| pyo3::exceptions::PyValueError::new_err(err.to_string()))
}

#[pyfunction]
fn config_get_paths() -> PyResult<(String, String)> {
    let _logging_guard = bridge_log_guard();
    let paths = sf_core::config::path_resolver::get_config_paths()
        .map_err(|e| pyo3::exceptions::PyRuntimeError::new_err(e.to_string()))?;
    let (Some(config_file), Some(connections_file)) = (paths.config_file, paths.connections_file)
    else {
        return Err(pyo3::exceptions::PyRuntimeError::new_err(
            "Configuration file paths are unavailable",
        ));
    };
    Ok((
        config_file.to_string_lossy().into_owned(),
        connections_file.to_string_lossy().into_owned(),
    ))
}

#[pyfunction]
#[pyo3(signature = (config_file, connections_file, skip_permissions))]
fn config_load_all_sections(
    py: Python<'_>,
    config_file: Option<&str>,
    connections_file: Option<&str>,
    skip_permissions: bool,
) -> PyResult<String> {
    let permission_check = if skip_permissions {
        FilePermissionCheck::UnsafeDisabled
    } else {
        FilePermissionCheck::Enabled
    };
    let config_file = config_file.map(PathBuf::from);
    let connections_file = connections_file.map(PathBuf::from);
    py.detach(|| {
        let _logging_guard = bridge_log_guard();
        sf_core::config::config_manager::load_all_config_json(
            config_file,
            connections_file,
            permission_check,
        )
        .map(|config| config.to_string())
        .map_err(|e| e.to_string())
    })
    .map_err(pyo3::exceptions::PyRuntimeError::new_err)
}

#[pymodule(gil_used = false)]
fn sf_core_python(m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add_function(wrap_pyfunction!(init, m)?)?;
    m.add_function(wrap_pyfunction!(log_event, m)?)?;
    m.add_function(wrap_pyfunction!(call_proto, m)?)?;
    m.add_function(wrap_pyfunction!(call_proto_async, m)?)?;
    m.add_function(wrap_pyfunction!(connection_set_browser_opener, m)?)?;
    m.add_function(wrap_pyfunction!(connection_set_redirect_input_provider, m)?)?;
    m.add_function(wrap_pyfunction!(perf_enabled, m)?)?;
    m.add_function(wrap_pyfunction!(get_perf_data, m)?)?;
    m.add_function(wrap_pyfunction!(reset_perf_metrics, m)?)?;
    m.add_function(wrap_pyfunction!(native_arrow_enabled, m)?)?;
    m.add_function(wrap_pyfunction!(split_sql_script, m)?)?;
    m.add_function(wrap_pyfunction!(config_get_paths, m)?)?;
    m.add_function(wrap_pyfunction!(config_load_all_sections, m)?)?;
    m.add_function(wrap_pyfunction!(set_token_cache_backend, m)?)?;
    m.add_function(wrap_pyfunction!(token_cache_service_name, m)?)?;
    #[cfg(feature = "native-arrow")]
    m.add_class::<ArrowStreamIterator>()?;
    #[cfg(feature = "native-arrow")]
    m.add_class::<AsyncArrowStreamIterator>()?;
    #[cfg(feature = "native-arrow")]
    m.add_class::<ArrowStreamTableIterator>()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use tracing::Subscriber;
    use tracing::instrument::WithSubscriber;
    use tracing_subscriber::Layer;
    use tracing_subscriber::layer::{Context, SubscriberExt};

    struct CaptureLayer {
        messages: Arc<Mutex<Vec<String>>>,
    }

    impl<S: Subscriber> Layer<S> for CaptureLayer {
        fn on_event(&self, event: &tracing::Event<'_>, _ctx: Context<'_, S>) {
            let normalized = sf_core::logging::normalize_event(event);
            self.messages
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .push(normalized.message);
        }
    }

    fn hop_and_capture(use_with_subscriber: bool) -> Option<Vec<String>> {
        let messages = Arc::new(Mutex::new(Vec::new()));
        let dispatch =
            tracing::dispatcher::Dispatch::new(tracing_subscriber::registry().with(CaptureLayer {
                messages: Arc::clone(&messages),
            }));
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(4)
            .enable_all()
            .build()
            .expect("test runtime");
        let (tx, rx) = tokio::sync::oneshot::channel();
        let task = async move {
            let before = std::thread::current().id();
            let _ = rx.await;
            tracing::info!("after_await_on_possibly_other_worker");
            (before, std::thread::current().id())
        };
        let join = if use_with_subscriber {
            runtime.spawn(task.with_subscriber(dispatch))
        } else {
            runtime.spawn(async move {
                let _guard = tracing::dispatcher::set_default(&dispatch);
                task.await
            })
        };
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(20));
            let _ = tx.send(());
        });
        let (before, after) = runtime.block_on(join).expect("spawned task");
        if before == after {
            return None;
        }
        Some(messages.lock().unwrap_or_else(|e| e.into_inner()).clone())
    }

    fn capture_after_hop(use_with_subscriber: bool) -> Vec<String> {
        for _ in 0..40 {
            if let Some(captured) = hop_and_capture(use_with_subscriber) {
                return captured;
            }
        }
        panic!("could not force a tokio worker hop in 40 attempts");
    }

    #[test]
    fn set_default_across_await_drops_events_after_worker_hop() {
        let captured = capture_after_hop(false);
        assert!(
            !captured
                .iter()
                .any(|m| m.contains("after_await_on_possibly_other_worker")),
            "set_default is thread-local; a worker hop must drop the event; captured = {captured:?}"
        );
    }

    #[test]
    fn with_subscriber_keeps_events_after_worker_hop() {
        let captured = capture_after_hop(true);
        assert!(
            captured
                .iter()
                .any(|m| m.contains("after_await_on_possibly_other_worker")),
            "with_subscriber must keep the event after a worker hop; captured = {captured:?}"
        );
    }

    fn interrupt(message: &str) -> pyo3::PyErr {
        pyo3::exceptions::PyKeyboardInterrupt::new_err(message.to_owned())
    }

    fn err_message(err: &pyo3::PyErr) -> String {
        pyo3::Python::attach(|py| err.value(py).to_string())
    }

    fn paused_runtime() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .start_paused(true)
            .build()
            .expect("test runtime")
    }

    #[test]
    fn uninterrupted_task_returns_its_output() {
        pyo3::Python::initialize();
        let runtime = paused_runtime();
        let cancel_token = tokio_util::sync::CancellationToken::new();
        let task = runtime.spawn(async {
            tokio::time::sleep(3 * super::SIGNAL_CHECK_INTERVAL).await;
            42
        });

        let (joined, interrupt) =
            super::await_interruptibly(&runtime, task, &cancel_token, || None);

        assert_eq!(joined.expect("not abandoned").expect("joined"), 42);
        assert!(interrupt.is_none());
        assert!(!cancel_token.is_cancelled());
    }

    #[test]
    fn interrupt_cancels_the_task_and_waits_for_it() {
        pyo3::Python::initialize();
        let runtime = paused_runtime();
        let cancel_token = tokio_util::sync::CancellationToken::new();
        let observed = cancel_token.clone();
        let task = runtime.spawn(async move {
            observed.cancelled().await;
            "cancelled cleanly"
        });
        let mut pending = Some(interrupt("first"));

        let (joined, interrupt) =
            super::await_interruptibly(&runtime, task, &cancel_token, || pending.take());

        assert_eq!(
            joined.expect("not abandoned").expect("joined"),
            "cancelled cleanly"
        );
        assert!(cancel_token.is_cancelled());
        assert_eq!(err_message(&interrupt.expect("interrupt")), "first");
    }

    #[test]
    fn second_interrupt_abandons_the_task() {
        pyo3::Python::initialize();
        let runtime = paused_runtime();
        let cancel_token = tokio_util::sync::CancellationToken::new();
        let task = runtime.spawn(std::future::pending::<()>());
        let mut count = 0;

        let (joined, interrupt) = super::await_interruptibly(&runtime, task, &cancel_token, || {
            count += 1;
            Some(interrupt(&format!("signal {count}")))
        });

        assert!(joined.is_none());
        assert!(cancel_token.is_cancelled());
        assert_eq!(err_message(&interrupt.expect("interrupt")), "signal 1");
    }

    #[test]
    fn task_ignoring_cancellation_is_abandoned_after_the_cancel_wait() {
        pyo3::Python::initialize();
        let runtime = paused_runtime();
        let cancel_token = tokio_util::sync::CancellationToken::new();
        let task = runtime.spawn(std::future::pending::<()>());
        let mut pending = Some(interrupt("only"));
        let started = runtime.block_on(async { tokio::time::Instant::now() });

        let (joined, interrupt) =
            super::await_interruptibly(&runtime, task, &cancel_token, || pending.take());

        let waited = runtime.block_on(async { started.elapsed() });
        assert!(joined.is_none());
        assert!(cancel_token.is_cancelled());
        assert_eq!(err_message(&interrupt.expect("interrupt")), "only");
        assert!(waited >= super::CANCEL_WAIT, "waited {waited:?}");
        assert!(
            waited <= super::CANCEL_WAIT + 2 * super::SIGNAL_CHECK_INTERVAL,
            "waited {waited:?}"
        );
    }

    #[test]
    fn check_runs_outside_the_runtime_context() {
        pyo3::Python::initialize();
        let runtime = paused_runtime();
        let cancel_token = tokio_util::sync::CancellationToken::new();
        let task = runtime.spawn(std::future::pending::<()>());
        let mut inside_runtime = None;

        let _ = super::await_interruptibly(&runtime, task, &cancel_token, || {
            inside_runtime = Some(tokio::runtime::Handle::try_current().is_ok());
            Some(interrupt("stop"))
        });

        assert_eq!(inside_runtime, Some(false));
    }

    fn redirect_request(flow: super::RedirectInputFlow) -> super::RedirectInputRequest {
        super::RedirectInputRequest {
            flow,
            authorize_url: "https://snowflake.com/sso?session=s1".to_string().into(),
            redirect_uri: "http://localhost:50123/".to_string(),
        }
    }

    fn python_callable(source: &std::ffi::CStr) -> Arc<pyo3::Py<pyo3::PyAny>> {
        pyo3::Python::attach(|py| Arc::new(py.eval(source, None, None).expect("eval").unbind()))
    }

    fn ask_on_blocking_thread(
        source: &std::ffi::CStr,
    ) -> Result<Option<String>, super::RedirectInputError> {
        pyo3::Python::initialize();
        let provider = super::redirect_input_on_blocking_thread(python_callable(source));
        let runtime = tokio::runtime::Runtime::new().expect("runtime");
        let request = redirect_request(super::RedirectInputFlow::OAuthAuthorizationCode);
        let answer = pyo3::Python::attach(|py| py.detach(|| runtime.block_on(provider(request))));
        answer.map(|url| url.map(|url| url.reveal().to_string()))
    }

    #[test]
    fn blocking_thread_provider_passes_the_url_and_authenticator() {
        let answer = ask_on_blocking_thread(c"lambda url, authenticator: f'{url}|{authenticator}'");

        assert_eq!(
            answer.expect("answer").as_deref(),
            Some("https://snowflake.com/sso?session=s1|OAUTH_AUTHORIZATION_CODE")
        );
    }

    #[test]
    fn blocking_thread_provider_returning_none_is_no_url() {
        let answer = ask_on_blocking_thread(c"lambda url, authenticator: None");

        assert_eq!(answer.expect("answer"), None);
    }

    #[test]
    fn blocking_thread_provider_exception_is_the_failure_reason() {
        let err = ask_on_blocking_thread(c"lambda url, authenticator: int('closed')")
            .expect_err("a raised exception must fail");

        assert!(
            err.reason.starts_with("ValueError: "),
            "got {:?}",
            err.reason
        );
    }

    #[test]
    fn blocking_thread_provider_non_string_answer_fails() {
        let err = ask_on_blocking_thread(c"lambda url, authenticator: 5")
            .expect_err("a non-string answer must fail");

        assert!(
            err.reason.starts_with("TypeError: "),
            "got {:?}",
            err.reason
        );
    }

    fn ask_on_calling_thread(
        source: &std::ffi::CStr,
    ) -> (
        Option<Result<Option<String>, super::RedirectInputError>>,
        Option<pyo3::PyErr>,
    ) {
        pyo3::Python::initialize();
        let jobs = super::CALLER_THREAD_JOBS.with(|(jobs, _)| jobs.clone());
        let provider = super::redirect_input_on_calling_thread(python_callable(source), jobs);
        let runtime = tokio::runtime::Runtime::new().expect("runtime");
        let request = redirect_request(super::RedirectInputFlow::ExternalBrowser);
        let task = runtime.spawn(provider(request));
        let cancel_token = tokio_util::sync::CancellationToken::new();
        let (joined, interrupt) = pyo3::Python::attach(|py| {
            py.detach(|| {
                super::await_interruptibly(
                    &runtime,
                    task,
                    &cancel_token,
                    super::pending_signal_exception,
                )
            })
        });
        let answer = joined.map(|joined| {
            joined
                .expect("joined")
                .map(|url| url.map(|url| url.reveal().to_string()))
        });
        (answer, interrupt)
    }

    #[test]
    fn calling_thread_provider_runs_on_the_thread_waiting_in_call_proto() {
        let caller = pyo3::Python::attach(|py| {
            py.eval(c"__import__('threading').get_ident()", None, None)
                .expect("eval")
                .to_string()
        });

        let (answer, interrupt) = ask_on_calling_thread(
            c"lambda url, authenticator: f\"{__import__('threading').get_ident()}|{authenticator}\"",
        );

        assert!(interrupt.is_none());
        assert_eq!(
            answer.expect("not abandoned").expect("answer"),
            Some(format!("{caller}|EXTERNALBROWSER"))
        );
    }

    #[test]
    fn calling_thread_keyboard_interrupt_fails_the_prompt_and_interrupts_the_call() {
        let (answer, interrupt) = ask_on_calling_thread(
            c"lambda url, authenticator: (_ for _ in ()).throw(KeyboardInterrupt('stop'))",
        );

        let err = answer
            .expect("not abandoned")
            .expect_err("the prompt must fail");
        assert!(
            err.reason.starts_with("KeyboardInterrupt: "),
            "got {:?}",
            err.reason
        );
        let interrupt = interrupt.expect("interrupt");
        pyo3::Python::attach(|py| {
            assert!(interrupt.is_instance_of::<pyo3::exceptions::PyKeyboardInterrupt>(py));
        });
    }

    #[test]
    fn calling_thread_exception_fails_the_prompt_without_interrupting_the_call() {
        let (answer, interrupt) =
            ask_on_calling_thread(c"lambda url, authenticator: int('closed')");

        let err = answer
            .expect("not abandoned")
            .expect_err("the prompt must fail");
        assert!(
            err.reason.starts_with("ValueError: "),
            "got {:?}",
            err.reason
        );
        assert!(interrupt.is_none());
    }

    #[test]
    fn calling_thread_provider_fails_once_the_registering_thread_has_exited() {
        pyo3::Python::initialize();
        let jobs = std::thread::spawn(|| super::CALLER_THREAD_JOBS.with(|(jobs, _)| jobs.clone()))
            .join()
            .expect("thread");
        let provider = super::redirect_input_on_calling_thread(
            python_callable(c"lambda url, authenticator: url"),
            jobs,
        );
        let runtime = tokio::runtime::Runtime::new().expect("runtime");

        let err = runtime
            .block_on(provider(redirect_request(
                super::RedirectInputFlow::ExternalBrowser,
            )))
            .expect_err("no thread can run the prompt");

        assert_eq!(err.reason, "the thread that started the login has exited");
    }
}
