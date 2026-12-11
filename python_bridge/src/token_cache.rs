use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc;
use std::time::Duration;

use pyo3::prelude::*;
use sf_core::token_cache::{BackendCallError, TokenCacheBackend};

pub(crate) const BACKEND_CALL_TIMEOUT: Duration = Duration::from_secs(30);
pub(crate) const MAX_BACKEND_CALLS_IN_FLIGHT: usize = 32;

pub(crate) struct CallLimits {
    pub(crate) timeout: Duration,
    pub(crate) max_in_flight: usize,
    pub(crate) in_flight: Arc<AtomicUsize>,
}

pub(crate) struct PyBackend {
    object: Arc<Py<PyAny>>,
    limits: CallLimits,
}

impl PyBackend {
    pub(crate) fn new(object: Py<PyAny>, limits: CallLimits) -> Self {
        Self {
            object: Arc::new(object),
            limits,
        }
    }

    fn call<T, F>(&self, operation: &'static str, call: F) -> Result<T, BackendCallError>
    where
        T: Send + 'static,
        F: FnOnce(Python<'_>, &Py<PyAny>) -> PyResult<T> + Send + 'static,
    {
        let object = Arc::clone(&self.object);
        run_bounded(&self.limits, operation, move || {
            Python::try_attach(|py| call(py, &object).map_err(|error| backend_error(py, &error)))
                .unwrap_or_else(|| Err(BackendCallError::new("PythonUnavailable")))
        })
    }
}

impl TokenCacheBackend for PyBackend {
    fn read(&self, key: &str) -> Result<Option<String>, BackendCallError> {
        let key = key.to_owned();
        self.call("read", move |py, object| {
            object
                .call_method1(py, "read", (key,))
                .and_then(|token| token.extract::<Option<String>>(py))
        })
    }

    fn write(&self, key: &str, token: &str) -> Result<(), BackendCallError> {
        let (key, token) = (key.to_owned(), token.to_owned());
        self.call("write", move |py, object| {
            object.call_method1(py, "write", (key, token)).map(drop)
        })
    }

    fn remove(&self, key: &str) -> Result<(), BackendCallError> {
        let key = key.to_owned();
        self.call("remove", move |py, object| {
            object.call_method1(py, "remove", (key,)).map(drop)
        })
    }
}

fn backend_error(py: Python<'_>, error: &PyErr) -> BackendCallError {
    let kind = error
        .get_type(py)
        .fully_qualified_name()
        .map_or_else(|_| "<unknown>".to_owned(), |name| name.to_string());
    BackendCallError::new(kind)
}

struct InFlight(Arc<AtomicUsize>);

impl InFlight {
    fn acquire(counter: &Arc<AtomicUsize>, max: usize) -> Option<Self> {
        counter
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, |n| {
                (n < max).then_some(n + 1)
            })
            .ok()
            .map(|_| Self(Arc::clone(counter)))
    }
}

impl Drop for InFlight {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

fn run_bounded<T, F>(
    limits: &CallLimits,
    _operation: &'static str,
    call: F,
) -> Result<T, BackendCallError>
where
    T: Send + 'static,
    F: FnOnce() -> Result<T, BackendCallError> + Send + 'static,
{
    let slot = InFlight::acquire(&limits.in_flight, limits.max_in_flight)
        .ok_or_else(|| BackendCallError::new("BackendCallLimitReached"))?;
    let (sender, receiver) = mpsc::sync_channel(1);
    std::thread::Builder::new()
        .name("sf-token-cache-backend".to_owned())
        .spawn(move || {
            let _slot = slot;
            sender.send(call()).ok();
        })
        .map_err(|_| BackendCallError::new("BackendThreadSpawnFailed"))?;
    match receiver.recv_timeout(limits.timeout) {
        Ok(result) => result,
        Err(mpsc::RecvTimeoutError::Timeout) => Err(BackendCallError::new("BackendCallTimeout")),
        Err(mpsc::RecvTimeoutError::Disconnected) => {
            Err(BackendCallError::new("BackendThreadStopped"))
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use super::*;

    fn limits(timeout_ms: u64, max_in_flight: usize) -> CallLimits {
        CallLimits {
            timeout: Duration::from_millis(timeout_ms),
            max_in_flight,
            in_flight: Arc::new(AtomicUsize::new(0)),
        }
    }

    fn wait_until_idle(counter: &AtomicUsize) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while counter.load(Ordering::Acquire) != 0 {
            assert!(
                Instant::now() < deadline,
                "backend call never released its slot"
            );
            std::thread::yield_now();
        }
    }

    #[test]
    fn should_return_the_call_result_and_release_the_slot() {
        let limits = limits(5_000, 1);

        let result = run_bounded(&limits, "read", || Ok(Some("token".to_owned())));

        assert_eq!(result.ok().flatten().as_deref(), Some("token"));
        wait_until_idle(&limits.in_flight);
    }

    #[test]
    fn should_time_out_and_keep_the_slot_until_the_call_returns() {
        let limits = limits(50, 1);
        let (release, released) = mpsc::channel::<()>();

        let result = run_bounded(&limits, "read", move || {
            released.recv().ok();
            Ok(None::<String>)
        });

        assert_eq!(
            result.err().as_ref().map(BackendCallError::kind),
            Some("BackendCallTimeout")
        );
        assert_eq!(limits.in_flight.load(Ordering::Acquire), 1);
        release.send(()).unwrap();
        wait_until_idle(&limits.in_flight);
    }

    #[test]
    fn should_reject_calls_over_the_in_flight_limit_without_running_them() {
        let limits = limits(50, 1);
        let (release, released) = mpsc::channel::<()>();
        run_bounded(&limits, "read", move || {
            released.recv().ok();
            Ok(())
        })
        .ok();
        let ran = Arc::new(AtomicUsize::new(0));
        let ran_in_call = Arc::clone(&ran);

        let result = run_bounded(&limits, "write", move || {
            ran_in_call.fetch_add(1, Ordering::Relaxed);
            Ok(())
        });

        assert_eq!(
            result.err().as_ref().map(BackendCallError::kind),
            Some("BackendCallLimitReached")
        );
        assert_eq!(ran.load(Ordering::Relaxed), 0);
        release.send(()).unwrap();
        wait_until_idle(&limits.in_flight);
    }

    #[test]
    fn should_report_a_panicking_call_as_stopped() {
        let limits = limits(5_000, 1);

        let result = run_bounded(&limits, "remove", || -> Result<(), BackendCallError> {
            panic!("backend thread panicked")
        });

        assert_eq!(
            result.err().as_ref().map(BackendCallError::kind),
            Some("BackendThreadStopped")
        );
        wait_until_idle(&limits.in_flight);
    }
}
