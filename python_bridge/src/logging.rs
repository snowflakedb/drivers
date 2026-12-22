use std::time::Duration;

use pyo3::prelude::*;
use sf_core::logging::NormalizedEvent;

use crate::Bridge;

const DEFAULT_FLUSH_LOGS_TIMEOUT_MS: u64 = 5_000;

/// Forwards a core tracing event to the Python logger callable from [`crate::init`].
///
/// Level encoding: 0=ERROR, 1=WARN, 2=INFO, 3 or higher=DEBUG.
/// `logger_name` is empty for core-originated events (Python uses
/// `snowflake.connector._core`); set for wrapper round-trip events.
///
/// Uses `eprintln` on failure — must not use tracing here (would recurse into this sink).
pub(crate) fn python_log_callback(logger_callback: &Py<PyAny>, event: NormalizedEvent) {
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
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

/// Emit a wrapper-originated log event through the tracing pipeline.
///
/// Uses the same level encoding as the inbound wrapper log callback:
/// 0=ERROR, 1=WARN, 2=INFO, 3 or higher=DEBUG.
///
/// Returns `0` on success, `1` when the pipeline is uninitialised, and `2` if the body panics.
// TODO(SNOW-4778072): replace integer status code with PyO3 return/error;
// early-import Python logging currently calls this before `init`.
#[pyfunction]
pub fn log_event(
    level: u32,
    message: &str,
    file: &str,
    line: u32,
    function: &str,
    logger_name: &str,
) -> u32 {
    std::panic::catch_unwind(|| {
        if Bridge::get().is_err() {
            return 1;
        }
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

/// Block until all previously enqueued core and wrapper logs have been delivered
/// to the Python logger callback, or `timeout_ms` elapses.
///
/// Releases the GIL while waiting so the background drain thread can acquire it
/// to invoke Python logging handlers. Returns `True` when drained within the
/// timeout (or when core logging is not yet initialized).
#[pyfunction]
#[pyo3(signature = (timeout_ms = None))]
pub(crate) fn flush_logs(py: Python, timeout_ms: Option<u64>) -> bool {
    let timeout = Duration::from_millis(timeout_ms.unwrap_or(DEFAULT_FLUSH_LOGS_TIMEOUT_MS));
    py.detach(|| {
        std::panic::catch_unwind(|| {
            Bridge::get()
                .map(|bridge| bridge.log_flush_handle.flush(timeout))
                .unwrap_or(true)
        })
        .unwrap_or(false)
    })
}
