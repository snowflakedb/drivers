use std::cell::Cell;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use pyo3::prelude::*;
use sf_core::logging::{AsyncCallbackLayer, CallbackLayer, LogFlushHandle, NormalizedEvent};
use tracing::{Event, Subscriber};
use tracing_subscriber::{Layer, layer::Context};

use crate::Bridge;

const DEFAULT_FLUSH_LOGS_TIMEOUT_MS: u64 = 5_000;

thread_local! {
    static IN_SYNC_DELIVERY: Cell<bool> = const { Cell::new(false) };
}

struct SyncDeliveryGuard;

impl SyncDeliveryGuard {
    fn enter() -> Option<Self> {
        IN_SYNC_DELIVERY.with(|active| (!active.replace(true)).then_some(Self))
    }
}

impl Drop for SyncDeliveryGuard {
    fn drop(&mut self) {
        IN_SYNC_DELIVERY.with(|active| active.set(false));
    }
}

pub(crate) struct PythonLogLayer {
    runtime_owner_pid: Arc<AtomicU32>,
    sync_layer: CallbackLayer,
    async_layer: AsyncCallbackLayer,
}

impl PythonLogLayer {
    pub(crate) fn new(
        callback: impl Fn(NormalizedEvent) + Send + Sync + 'static,
        runtime_owner_pid: Arc<AtomicU32>,
    ) -> (Self, LogFlushHandle) {
        let callback = Arc::new(callback);
        let sync_callback = Arc::clone(&callback);
        let (async_layer, flush_handle) = AsyncCallbackLayer::new(move |event| callback(event));
        let sync_layer = CallbackLayer::new(move |event| sync_callback(event));
        let layer = Self {
            runtime_owner_pid,
            sync_layer,
            async_layer,
        };
        (layer, flush_handle)
    }
}

impl<S: Subscriber> Layer<S> for PythonLogLayer {
    fn on_event(&self, event: &Event<'_>, context: Context<'_, S>) {
        match self.runtime_owner_pid.load(Ordering::Acquire) {
            0 => {
                // A same-thread event emitted while a synchronous delivery is running is
                // dropped so a Python log handler calling `log_event` cannot recurse.
                if let Some(_guard) = SyncDeliveryGuard::enter() {
                    self.sync_layer.on_event(event, context);
                }
            }
            owner if owner == std::process::id() => self.async_layer.on_event(event, context),
            _ => {}
        }
    }
}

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
/// Returns `0` on success, `1` when the pipeline is uninitialised or the process was forked after
/// the native runtime started, and `2` if the body panics.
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
        if Bridge::get().ok().is_none_or(Bridge::is_forked) {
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
/// timeout (or when core logging is not yet initialized), and `False`
/// immediately when called from a process forked after the native runtime started.
#[pyfunction]
#[pyo3(signature = (timeout_ms = None))]
pub(crate) fn flush_logs(py: Python, timeout_ms: Option<u64>) -> bool {
    let timeout = Duration::from_millis(timeout_ms.unwrap_or(DEFAULT_FLUSH_LOGS_TIMEOUT_MS));
    py.detach(|| {
        std::panic::catch_unwind(|| {
            Bridge::get().map_or(true, |bridge| {
                !bridge.is_forked() && bridge.log_flush_handle.flush(timeout)
            })
        })
        .unwrap_or(false)
    })
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;
    use std::thread::ThreadId;

    use tracing_subscriber::layer::SubscriberExt;

    use super::*;

    const FLUSH_TIMEOUT: Duration = Duration::from_secs(5);

    fn with_layer(
        owner_pid: u32,
        body: impl FnOnce(&AtomicU32, &LogFlushHandle, &dyn Fn() -> Vec<(String, ThreadId)>),
    ) {
        let owner = Arc::new(AtomicU32::new(owner_pid));
        let delivered = Arc::new(Mutex::new(Vec::new()));
        let sink = Arc::clone(&delivered);
        let record = move |event: NormalizedEvent| {
            sink.lock()
                .unwrap()
                .push((event.message, std::thread::current().id()));
        };
        let (layer, flush) = PythonLogLayer::new(record, Arc::clone(&owner));
        let take = || std::mem::take(&mut *delivered.lock().unwrap());
        tracing::subscriber::with_default(tracing_subscriber::registry().with(layer), || {
            body(&owner, &flush, &take);
        });
    }

    #[test]
    fn delivers_synchronously_before_runtime_starts_then_asynchronously_for_owner_pid() {
        let caller_tid = std::thread::current().id();
        with_layer(0, |owner, flush, take| {
            tracing::info!("sync_before_runtime");
            assert!(flush.flush(FLUSH_TIMEOUT));
            assert_eq!(take(), [("sync_before_runtime".into(), caller_tid)]);

            owner.store(std::process::id(), Ordering::Release);
            tracing::info!("async_after_runtime");
            assert!(flush.flush(FLUSH_TIMEOUT));
            let events = take();
            assert!(
                matches!(events.as_slice(), [(msg, tid)] if msg == "async_after_runtime" && *tid != caller_tid),
                "unexpected events: {events:?}"
            );
        });
    }

    #[test]
    fn drops_events_emitted_by_the_callback_before_runtime_starts() {
        let delivered = Arc::new(Mutex::new(Vec::new()));
        let sink = Arc::clone(&delivered);
        let record = move |event: NormalizedEvent| {
            let is_outer = event.message == "guard_outer";
            sink.lock().unwrap().push(event.message);
            if is_outer {
                tracing::info!("guard_emitted_by_callback");
            }
        };
        let (layer, _flush) = PythonLogLayer::new(record, Arc::new(AtomicU32::new(0)));
        tracing::subscriber::set_global_default(tracing_subscriber::registry().with(layer))
            .expect("no other global tracing subscriber is installed in this test binary");

        tracing::info!("guard_outer");
        tracing::info!("guard_after_outer");

        let guard_events: Vec<String> = delivered
            .lock()
            .unwrap()
            .iter()
            .filter(|message| message.starts_with("guard_"))
            .cloned()
            .collect();
        assert_eq!(guard_events, ["guard_outer", "guard_after_outer"]);
    }

    #[test]
    fn ignores_events_when_runtime_owner_pid_belongs_to_another_process() {
        let foreign_pid = std::process::id().wrapping_add(1).max(1);
        with_layer(foreign_pid, |_, flush, take| {
            tracing::info!("ignored_in_forked_child");
            assert!(flush.flush(FLUSH_TIMEOUT));
            assert!(take().is_empty());
        });
    }
}
