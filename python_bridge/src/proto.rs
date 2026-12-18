use futures::FutureExt;
use proto_utils::{CancellableTransport, ProtoError};
use pyo3::exceptions::PyRuntimeError;
use pyo3::prelude::*;
use pyo3::types::{PyAny, PyBytes};
use pyo3_async_runtimes::tokio::future_into_py;

use crate::runtime::{await_interruptibly, pending_signal_exception, runtime};
use crate::{BRIDGE, Bridge};

fn spawn_call(
    runtime: &tokio::runtime::Runtime,
    bridge: &'static Bridge,
    api: String,
    method: String,
    request: Vec<u8>,
    handle: u64,
) -> tokio::task::JoinHandle<Result<Vec<u8>, ProtoError<Vec<u8>>>> {
    runtime.spawn(async move {
        std::panic::AssertUnwindSafe(
            bridge
                .transport
                .handle_message_cancellable(&api, &method, request, handle),
        )
        .catch_unwind()
        .await
        .unwrap_or_else(|_| Err(ProtoError::Transport("sf_core panic in async task".into())))
    })
}

// TODO(SNOW-4778072): replace `(0 | 1 | 2, bytes)` status tuple with direct
// PyO3 exceptions once generated Python transport callers are updated.
fn encode_proto_result(result: Result<Vec<u8>, ProtoError<Vec<u8>>>) -> (u32, Vec<u8>) {
    match result {
        Ok(bytes) => (0, bytes),
        Err(ProtoError::Application(e)) => (1, e),
        Err(ProtoError::Transport(e)) => (2, e.into_bytes()),
    }
}

/// Synchronous proto API call. Releases the GIL and blocks until complete.
///
/// Returns `(status_code, response_bytes)` where status is:
/// - `0` — success
/// - `1` — application error (response holds the error payload)
/// - `2` — transport error (including panics caught at this boundary)
///
/// Raises `RuntimeError` when `init` has not been called or the tokio runtime
/// could not be built, and `ProgrammingError` in a process forked after the
/// core was first used.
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
pub(crate) fn call_proto<'py>(
    py: Python<'py>,
    api: &str,
    method: &str,
    request: &[u8],
) -> PyResult<(u32, Bound<'py, PyBytes>)> {
    let bridge = BRIDGE
        .get()
        .ok_or_else(|| PyRuntimeError::new_err("init was not called"))?;
    let runtime = runtime().map_err(|unavailable| unavailable.into_py_err(py))?;
    let api = api.to_owned();
    let method = method.to_owned();
    let request = request.to_vec();
    let (code, bytes) = py.detach(|| {
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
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
            Ok(encode_proto_result(result))
        }))
        .unwrap_or_else(|_| Ok((2, b"sf_core panic in call_proto".to_vec())))
    })?;
    Ok((code, PyBytes::new(py, &bytes)))
}

/// Async proto API call. Returns a Python awaitable → `(status_code, response)`.
///
/// Same status-code contract as [`call_proto`]: protocol-level failures return
/// `(u32, bytes)`. Raises `RuntimeError` when `init` has not been called or the
/// tokio runtime could not be built, and `ProgrammingError` in a process forked
/// after the core was first used. Signal handlers are Python's event loop's
/// concern, so no signal exception is raised from here.
///
/// Python cancel drops the awaitable which fires the CancellationToken.
#[pyfunction]
pub(crate) fn call_proto_async<'py>(
    py: Python<'py>,
    api: &str,
    method: &str,
    request: &[u8],
) -> PyResult<Bound<'py, PyAny>> {
    let bridge = BRIDGE
        .get()
        .ok_or_else(|| PyRuntimeError::new_err("init was not called"))?;
    let runtime = runtime().map_err(|unavailable| unavailable.into_py_err(py))?;

    let api = api.to_owned();
    let method = method.to_owned();
    let request = request.to_vec();

    let (handle, cancel_token) = bridge.transport.register();
    let join_handle = spawn_call(runtime, bridge, api, method, request, handle);

    future_into_py(py, async move {
        let _cancel_guard = cancel_token.drop_guard();
        let result = join_handle
            .await
            .unwrap_or_else(|e| Err(ProtoError::Transport(format!("task join error: {e}"))));
        Ok(encode_proto_result(result))
    })
}
