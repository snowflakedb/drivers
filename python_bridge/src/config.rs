use std::path::PathBuf;
use std::sync::{Arc, mpsc};

use pyo3::exceptions::{PyException, PyRuntimeError};
use pyo3::prelude::*;
use pyo3::types::PyAny;
use sf_core::apis::database_driver_v1::DatabaseDriverV1;
use sf_core::config::rest_parameters::{
    BrowserOpenFn, RedirectInputError, RedirectInputFlow, RedirectInputFn, RedirectInputRequest,
};
use sf_core::config::toml_loader::FilePermissionCheck;
use sf_core::handle_manager::Handle;
use sf_core::sensitive::SensitiveString;

use crate::Bridge;
use crate::runtime::{CallerThreadJob, caller_thread_job_sender};

/// Register `opener` as the connection's browser opener for EXTERNALBROWSER and
/// OAUTH_AUTHORIZATION_CODE logins, replacing the system browser launch.
///
/// Core calls `opener(url)` from a worker thread, never the thread that called
/// `connection_init`. The return value is ignored; a raised exception fails the
/// login with the exception text.
///
/// Raises `RuntimeError` if `init` was not called, the connection handle is
/// unknown, or the tokio runtime could not be built, and `ProgrammingError` in
/// a process forked after the core was first used.
#[pyfunction]
pub(crate) fn connection_set_browser_opener(
    py: Python,
    conn_id: i64,
    conn_magic: i64,
    opener: Py<PyAny>,
) -> PyResult<()> {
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
/// Raises `RuntimeError` if `init` was not called, the connection handle is
/// unknown, or the tokio runtime could not be built, and `ProgrammingError` in
/// a process forked after the core was first used.
#[pyfunction]
pub(crate) fn connection_set_redirect_input_provider(
    py: Python,
    conn_id: i64,
    conn_magic: i64,
    provider: Py<PyAny>,
    on_calling_thread: bool,
) -> PyResult<()> {
    let provider = Arc::new(provider);
    let provider = if on_calling_thread {
        redirect_input_on_calling_thread(provider, caller_thread_job_sender())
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
) -> PyResult<()>
where
    F: FnOnce(&'static DatabaseDriverV1, Handle) -> Fut + Send,
    Fut: Future<Output = Result<(), E>>,
    E: Send,
{
    let bridge = Bridge::get()?;
    let runtime = bridge.runtime(py)?;
    let handle = Handle {
        id: conn_id as u64,
        magic: conn_magic as u64,
    };
    #[expect(
        clippy::disallowed_methods,
        reason = "sync Python API; sf_core only locks an in-memory mutex with no I/O, and the GIL is released"
    )]
    let result = py.detach(|| runtime.block_on(set(bridge.transport.database_driver(), handle)));
    result.map_err(|_| PyRuntimeError::new_err("the connection handle is not known to the core"))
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

#[pyfunction]
pub(crate) fn config_get_paths() -> PyResult<(String, String)> {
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
pub(crate) fn config_load_all_sections(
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

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::runtime::{await_interruptibly, pending_signal_exception};

    fn redirect_request(flow: RedirectInputFlow) -> RedirectInputRequest {
        RedirectInputRequest {
            flow,
            authorize_url: "https://snowflake.com/sso?session=s1".to_string().into(),
            redirect_uri: "http://localhost:50123/".to_string(),
        }
    }

    fn python_callable(source: &std::ffi::CStr) -> Arc<Py<PyAny>> {
        Python::attach(|py| Arc::new(py.eval(source, None, None).expect("eval").unbind()))
    }

    fn ask_on_blocking_thread(
        source: &std::ffi::CStr,
    ) -> Result<Option<String>, RedirectInputError> {
        Python::initialize();
        let provider = redirect_input_on_blocking_thread(python_callable(source));
        let runtime = tokio::runtime::Runtime::new().expect("runtime");
        let request = redirect_request(RedirectInputFlow::OAuthAuthorizationCode);
        let answer = Python::attach(|py| py.detach(|| runtime.block_on(provider(request))));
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
        Option<Result<Option<String>, RedirectInputError>>,
        Option<PyErr>,
    ) {
        Python::initialize();
        let jobs = caller_thread_job_sender();
        let provider = redirect_input_on_calling_thread(python_callable(source), jobs);
        let runtime = tokio::runtime::Runtime::new().expect("runtime");
        let request = redirect_request(RedirectInputFlow::ExternalBrowser);
        let task = runtime.spawn(provider(request));
        let cancel_token = tokio_util::sync::CancellationToken::new();
        let (joined, interrupt) = Python::attach(|py| {
            py.detach(|| {
                await_interruptibly(
                    runtime.handle(),
                    task,
                    &cancel_token,
                    pending_signal_exception,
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
        let caller = Python::attach(|py| {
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
        Python::attach(|py| {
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
        Python::initialize();
        let jobs = std::thread::spawn(caller_thread_job_sender)
            .join()
            .expect("thread");
        let provider = redirect_input_on_calling_thread(
            python_callable(c"lambda url, authenticator: url"),
            jobs,
        );
        let runtime = tokio::runtime::Runtime::new().expect("runtime");

        let err = runtime
            .block_on(provider(redirect_request(
                RedirectInputFlow::ExternalBrowser,
            )))
            .expect_err("no thread can run the prompt");

        assert_eq!(err.reason, "the thread that started the login has exited");
    }
}
