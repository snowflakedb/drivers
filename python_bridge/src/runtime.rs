use std::fmt;
use std::future::Future;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc;
use std::time::Duration;

use pyo3::exceptions::PyRuntimeError;
use pyo3::prelude::*;
use pyo3_async_runtimes::tokio::get_runtime;
use tokio::runtime::{Handle, Runtime};
use tokio_util::sync::CancellationToken;

use crate::Bridge;

const BUILD_FAILED: &str = "failed to build the tokio runtime";

impl Bridge {
    pub(crate) fn is_forked(&self) -> bool {
        let owner = self.runtime_owner_pid.load(Ordering::Acquire);
        owner != 0 && owner != std::process::id()
    }

    pub(crate) fn runtime(&self, py: Python<'_>) -> PyResult<&'static Handle> {
        claim_for(&self.runtime_owner_pid, std::process::id())
            .map_err(|forked| programming_error(py, forked.to_string()))?;
        #[expect(
            clippy::disallowed_methods,
            reason = "the one place that checks fork-safety and catches runtime build panics"
        )]
        let result = std::panic::catch_unwind(get_runtime);
        result
            .map(Runtime::handle)
            .map_err(|_| PyRuntimeError::new_err(BUILD_FAILED))
    }

    pub(crate) fn future_into_py<'py, F, T>(
        &self,
        py: Python<'py>,
        future: F,
    ) -> PyResult<Bound<'py, PyAny>>
    where
        F: Future<Output = PyResult<T>> + Send + 'static,
        T: for<'a> IntoPyObject<'a> + Send + 'static,
    {
        let _ = self.runtime(py)?;
        #[expect(
            clippy::disallowed_methods,
            reason = "self.runtime(py) above already verified fork-safety"
        )]
        pyo3_async_runtimes::tokio::future_into_py(py, future)
    }
}

#[derive(Debug, PartialEq, Eq)]
struct ForkedProcess {
    owner_pid: u32,
    current_pid: u32,
}

impl fmt::Display for ForkedProcess {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "The Snowflake connector was first used in process {owner}, and this process \
             ({current}) was created from it by fork(). The connector cannot be used in a \
             forked process: fork() has to happen before the connector is used for the first \
             time, that is before any connect() or other connector call. Open connections \
             after the fork instead, for example in a gunicorn post_fork hook, or start the \
             child process with the \"spawn\" method.",
            owner = self.owner_pid,
            current = self.current_pid,
        )
    }
}

fn claim_for(owner: &AtomicU32, pid: u32) -> Result<(), ForkedProcess> {
    match owner.compare_exchange(0, pid, Ordering::AcqRel, Ordering::Acquire) {
        Ok(_) => Ok(()),
        Err(owner_pid) if owner_pid == pid => Ok(()),
        Err(owner_pid) => Err(ForkedProcess {
            owner_pid,
            current_pid: pid,
        }),
    }
}

fn programming_error(py: Python<'_>, message: String) -> PyErr {
    py.import("snowflake.connector.errors")
        .and_then(|errors| errors.getattr("ProgrammingError"))
        .and_then(|class| class.call1((message.as_str(),)))
        .map(PyErr::from_value)
        .unwrap_or_else(|_| PyRuntimeError::new_err(message))
}

/// How often a blocking proto call re-enters Python to run pending signal
/// handlers and caller-thread jobs. Python runs handlers only on the main
/// thread between bytecodes, so without this a `KeyboardInterrupt` or a
/// raising `SIGALRM` handler waits for the whole call.
const SIGNAL_CHECK_INTERVAL: Duration = Duration::from_millis(100);

/// How long a blocking proto call keeps waiting after an interrupt has
/// cancelled the operation. Longer than core's own wait for cancellation
/// cleanup, so a submitted query's abort-request is sent before the caller
/// returns; operations that do not observe the token are abandoned once it
/// passes.
const CANCEL_WAIT: Duration = Duration::from_secs(10);

pub(crate) type CallerThreadJob = Box<dyn FnOnce(Python<'_>) -> Option<PyErr> + Send>;

thread_local! {
    static CALLER_THREAD_JOBS: (mpsc::Sender<CallerThreadJob>, mpsc::Receiver<CallerThreadJob>) =
        mpsc::channel();
}

pub(crate) fn caller_thread_job_sender() -> mpsc::Sender<CallerThreadJob> {
    CALLER_THREAD_JOBS.with(|(jobs, _)| jobs.clone())
}

pub(crate) fn pending_signal_exception() -> Option<PyErr> {
    Python::attach(|py| {
        let jobs: Vec<CallerThreadJob> =
            CALLER_THREAD_JOBS.with(|(_, jobs)| jobs.try_iter().collect());
        let mut interrupt = None;
        for job in jobs {
            if let Some(err) = job(py) {
                interrupt.get_or_insert(err);
            }
        }
        interrupt.or_else(|| py.check_signals().err())
    })
}

/// Waits for `task` on the calling thread, calling `check` between waits with
/// the runtime context released so a signal handler may re-enter the driver.
///
/// The first exception from `check` cancels `cancel_token`; the wait continues
/// for up to [`CANCEL_WAIT`] so core can abort the server-side query, and the
/// exception is returned with the task's result. A second exception, or
/// reaching [`CANCEL_WAIT`], abandons the task and returns `None` in place of
/// its result. An abandoned task keeps running detached.
pub(crate) fn await_interruptibly<T>(
    runtime: &Handle,
    mut task: tokio::task::JoinHandle<T>,
    cancel_token: &CancellationToken,
    mut check: impl FnMut() -> Option<PyErr>,
) -> (Option<Result<T, tokio::task::JoinError>>, Option<PyErr>) {
    let mut interrupt = None;
    let mut waited_since_cancel = Duration::ZERO;
    loop {
        #[expect(
            clippy::disallowed_methods,
            reason = "blocks only for SIGNAL_CHECK_INTERVAL with the GIL released, then polls \
                      Python signals and caller-thread jobs"
        )]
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn first_claim_records_the_pid() {
        let owner = AtomicU32::new(0);
        assert_eq!(claim_for(&owner, 100), Ok(()));
        assert_eq!(owner.load(Ordering::Acquire), 100);
    }

    #[test]
    fn same_process_claims_again() {
        let owner = AtomicU32::new(0);
        assert_eq!(claim_for(&owner, 100), Ok(()));
        assert_eq!(claim_for(&owner, 100), Ok(()));
    }

    #[test]
    fn another_process_is_rejected_and_the_owner_is_kept() {
        let owner = AtomicU32::new(0);
        assert_eq!(claim_for(&owner, 100), Ok(()));
        assert_eq!(
            claim_for(&owner, 200),
            Err(ForkedProcess {
                owner_pid: 100,
                current_pid: 200,
            })
        );
        assert_eq!(owner.load(Ordering::Acquire), 100);
    }

    #[test]
    fn message_names_both_processes_and_when_to_fork() {
        let message = ForkedProcess {
            owner_pid: 100,
            current_pid: 200,
        }
        .to_string();
        assert!(message.contains("process 100"), "{message}");
        assert!(message.contains("(200)"), "{message}");
        assert!(message.contains("before the connector is used for the first time"));
    }

    fn interrupt(message: &str) -> PyErr {
        pyo3::exceptions::PyKeyboardInterrupt::new_err(message.to_owned())
    }

    fn err_message(err: &PyErr) -> String {
        Python::attach(|py| err.value(py).to_string())
    }

    fn paused_runtime() -> Runtime {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .start_paused(true)
            .build()
            .expect("test runtime")
    }

    #[test]
    fn uninterrupted_task_returns_its_output() {
        Python::initialize();
        let runtime = paused_runtime();
        let cancel_token = CancellationToken::new();
        let task = runtime.spawn(async {
            tokio::time::sleep(3 * SIGNAL_CHECK_INTERVAL).await;
            42
        });

        let (joined, interrupt) =
            await_interruptibly(runtime.handle(), task, &cancel_token, || None);

        assert_eq!(joined.expect("not abandoned").expect("joined"), 42);
        assert!(interrupt.is_none());
        assert!(!cancel_token.is_cancelled());
    }

    #[test]
    fn interrupt_cancels_the_task_and_waits_for_it() {
        Python::initialize();
        let runtime = paused_runtime();
        let cancel_token = CancellationToken::new();
        let observed = cancel_token.clone();
        let task = runtime.spawn(async move {
            observed.cancelled().await;
            "cancelled cleanly"
        });
        let mut pending = Some(interrupt("first"));

        let (joined, interrupt) =
            await_interruptibly(runtime.handle(), task, &cancel_token, || pending.take());

        assert_eq!(
            joined.expect("not abandoned").expect("joined"),
            "cancelled cleanly"
        );
        assert!(cancel_token.is_cancelled());
        assert_eq!(err_message(&interrupt.expect("interrupt")), "first");
    }

    #[test]
    fn second_interrupt_abandons_the_task() {
        Python::initialize();
        let runtime = paused_runtime();
        let cancel_token = CancellationToken::new();
        let task = runtime.spawn(std::future::pending::<()>());
        let mut count = 0;

        let (joined, interrupt) =
            await_interruptibly(runtime.handle(), task, &cancel_token, || {
                count += 1;
                Some(interrupt(&format!("signal {count}")))
            });

        assert!(joined.is_none());
        assert!(cancel_token.is_cancelled());
        assert_eq!(err_message(&interrupt.expect("interrupt")), "signal 1");
    }

    #[test]
    fn task_ignoring_cancellation_is_abandoned_after_the_cancel_wait() {
        Python::initialize();
        let runtime = paused_runtime();
        let cancel_token = CancellationToken::new();
        let task = runtime.spawn(std::future::pending::<()>());
        let mut pending = Some(interrupt("only"));
        let started = runtime.block_on(async { tokio::time::Instant::now() });

        let (joined, interrupt) =
            await_interruptibly(runtime.handle(), task, &cancel_token, || pending.take());

        let waited = runtime.block_on(async { started.elapsed() });
        assert!(joined.is_none());
        assert!(cancel_token.is_cancelled());
        assert_eq!(err_message(&interrupt.expect("interrupt")), "only");
        assert!(waited >= CANCEL_WAIT, "waited {waited:?}");
        assert!(
            waited <= CANCEL_WAIT + 2 * SIGNAL_CHECK_INTERVAL,
            "waited {waited:?}"
        );
    }

    #[test]
    fn check_runs_outside_the_runtime_context() {
        Python::initialize();
        let runtime = paused_runtime();
        let cancel_token = CancellationToken::new();
        let task = runtime.spawn(std::future::pending::<()>());
        let mut inside_runtime = None;

        let _ = await_interruptibly(runtime.handle(), task, &cancel_token, || {
            inside_runtime = Some(tokio::runtime::Handle::try_current().is_ok());
            Some(interrupt("stop"))
        });

        assert_eq!(inside_runtime, Some(false));
    }
}
