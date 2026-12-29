#[cfg(feature = "native-arrow")]
mod arrow;
mod config;
mod logging;
mod proto;
mod runtime;
mod token_cache;

use std::sync::atomic::{AtomicU32, AtomicUsize};
use std::sync::{Arc, OnceLock};

use pyo3::prelude::*;
use pyo3::types::PyAny;
use sf_core::apis::database_driver_v1::{DriverProviders, WrapperPresets};
use sf_core::logging::{LogFlushHandle, LogManager, LoggingConfig};
use sf_core::perf_timing;
use sf_core::protobuf::apis::RustTransport;
use sf_core::telemetry::snowflake_exporter::SessionRegistry;

#[cfg(feature = "native-arrow")]
use crate::arrow::{ArrowStreamIterator, ArrowStreamTableIterator, AsyncArrowStreamIterator};

pub use logging::log_event;

static BRIDGE: OnceLock<Bridge> = OnceLock::new();

pub(crate) struct Bridge {
    pub(crate) transport: RustTransport,
    pub(crate) log_flush_handle: LogFlushHandle,
    pub(crate) token_cache_calls_in_flight: Arc<AtomicUsize>,
    pub(crate) runtime_owner_pid: Arc<AtomicU32>,
}

impl Bridge {
    pub(crate) fn get() -> PyResult<&'static Self> {
        BRIDGE.get().ok_or_else(|| {
            pyo3::exceptions::PyRuntimeError::new_err("the native core was not initialized")
        })
    }

    fn new(logger_callback: Py<PyAny>) -> Self {
        let runtime_owner_pid = Arc::new(AtomicU32::new(0));
        let (layer, log_flush_handle) = logging::PythonLogLayer::new(
            move |event| logging::python_log_callback(&logger_callback, event),
            Arc::clone(&runtime_owner_pid),
        );
        let sessions = SessionRegistry::default();
        let lm = LogManager::with_app_sink(LoggingConfig::default(), layer, sessions)
            .expect("Failed to initialize logging");
        if let Err(e) = tracing::dispatcher::set_global_default(lm.dispatch().clone()) {
            eprintln!("sf_core_python: log dispatcher not installed: {e}");
        }
        let providers = DriverProviders {
            log_manager: Some(lm),
            wrapper_presets: WrapperPresets::python(),
            ..Default::default()
        };
        Self {
            transport: RustTransport::new_with(providers),
            log_flush_handle,
            token_cache_calls_in_flight: Arc::new(AtomicUsize::new(0)),
            runtime_owner_pid,
        }
    }
}

/// Initialize the core state: logging and transport.
///
/// Called by the Python connector at import time, before any proto call. Starts
/// no threads: the tokio runtime is built by the first call that needs it.
///
/// Returns `troubleshooting_enabled` (whether troubleshooting mode is active at
/// init time). Raises `RuntimeError` if core initialization fails.
///
/// If already initialised, returns the current troubleshooting flag without
/// creating another [`Bridge`].
#[pyfunction]
pub fn init(_py: Python, logger_callback: Py<PyAny>) -> PyResult<bool> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let bridge = BRIDGE.get_or_init(|| Bridge::new(logger_callback));
        bridge.transport.is_troubleshooting()
    }))
    .map_err(|_| pyo3::exceptions::PyRuntimeError::new_err("Failed to initialize core"))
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

#[pymodule(gil_used = false)]
fn sf_core_python(m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add_function(wrap_pyfunction!(init, m)?)?;
    m.add_function(wrap_pyfunction!(logging::log_event, m)?)?;
    m.add_function(wrap_pyfunction!(logging::flush_logs, m)?)?;
    m.add_function(wrap_pyfunction!(proto::call_proto, m)?)?;
    m.add_function(wrap_pyfunction!(proto::call_proto_async, m)?)?;
    m.add_function(wrap_pyfunction!(config::connection_set_browser_opener, m)?)?;
    m.add_function(wrap_pyfunction!(
        config::connection_set_redirect_input_provider,
        m
    )?)?;
    m.add_function(wrap_pyfunction!(perf_enabled, m)?)?;
    m.add_function(wrap_pyfunction!(get_perf_data, m)?)?;
    m.add_function(wrap_pyfunction!(reset_perf_metrics, m)?)?;
    m.add_function(wrap_pyfunction!(native_arrow_enabled, m)?)?;
    m.add_function(wrap_pyfunction!(split_sql_script, m)?)?;
    m.add_function(wrap_pyfunction!(config::config_get_paths, m)?)?;
    m.add_function(wrap_pyfunction!(config::config_load_all_sections, m)?)?;
    m.add_function(wrap_pyfunction!(token_cache::set_token_cache_backend, m)?)?;
    m.add_function(wrap_pyfunction!(token_cache::token_cache_service_name, m)?)?;
    #[cfg(feature = "native-arrow")]
    m.add_class::<ArrowStreamIterator>()?;
    #[cfg(feature = "native-arrow")]
    m.add_class::<AsyncArrowStreamIterator>()?;
    #[cfg(feature = "native-arrow")]
    m.add_class::<ArrowStreamTableIterator>()?;
    Ok(())
}
