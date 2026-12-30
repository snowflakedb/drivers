use crate::apis::database_driver_v1::WrapperPresets;
use crate::logging::{LogManager, LoggingConfig};
use crate::telemetry::foreign_span_processor::{CSpanCallback, ForeignSpanProcessor};
use crate::telemetry::snowflake_exporter::SessionRegistry;
use crate::{logging, wrapper_event};
use opentelemetry_sdk::trace::SpanProcessor;
use std::ffi::{CStr, c_char};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};

static INIT_RESULT: OnceLock<SfCoreInitResult> = OnceLock::new();
static LOGGING_INITIALIZED: AtomicBool = AtomicBool::new(false);

/// Configuration returned to the wrapper from [`sf_core_init_python`] and
/// [`sf_core_init_dotnet`].
///
/// Wrappers use this to seed their own state without calling back into core.
#[derive(Copy, Clone)]
#[repr(C)]
pub struct SfCoreInitResult {
    /// 0 = success, 1 = logging initialization failed.
    pub status: u32,
    /// 1 if troubleshooting mode is active at init time, 0 otherwise.
    pub troubleshooting_enabled: u32,
}

fn cstr_or_empty<'a>(ptr: *const c_char) -> &'a str {
    if ptr.is_null() {
        return "";
    }
    // SAFETY: caller must provide a valid NUL-terminated C string when non-null.
    unsafe { CStr::from_ptr(ptr).to_str().unwrap_or("") }
}

/// Initialise the core state: logging, tokio runtime, and transport.
///
/// Applies [`WrapperPresets::python`].
///
/// Returns an [`SfCoreInitResult`] with the status and initial configuration.
#[unsafe(no_mangle)]
pub extern "C" fn sf_core_init_python(callback: logging::CLogCallback) -> SfCoreInitResult {
    init_with_presets(callback, None, WrapperPresets::python())
}

/// Initialise core the same way as [`sf_core_init_python`], using [`WrapperPresets::dotnet`].
///
/// This is the .NET wrapper's entry point. Wrapper identity stays in core;
/// the caller does not pass a discriminant. A non-null `span_callback`
/// receives each ended operation span of a Snowflake connection, reduced to the
/// attributes and events [`ForeignSpanProcessor`] allows (see [`CSpanCallback`]).
#[unsafe(no_mangle)]
pub extern "C" fn sf_core_init_dotnet(
    callback: logging::CLogCallback,
    span_callback: Option<CSpanCallback>,
) -> SfCoreInitResult {
    init_with_presets(callback, span_callback, WrapperPresets::dotnet())
}

fn init_with_presets(
    callback: logging::CLogCallback,
    span_callback: Option<CSpanCallback>,
    wrapper_presets: WrapperPresets,
) -> SfCoreInitResult {
    *INIT_RESULT.get_or_init(|| {
        match build_log_manager(callback, span_callback) {
            Ok(lm) => {
                let troubleshooting_enabled = u32::from(lm.is_troubleshooting());
                match tracing::dispatcher::set_global_default(lm.dispatch().clone()) {
                    Ok(()) => LOGGING_INITIALIZED.store(true, Ordering::Release),
                    Err(e) => {
                        // Logging bootstrap failure: tracing pipeline is unavailable, so report to stderr.
                        eprintln!("sf_core: log dispatcher not installed: {e}");
                    }
                }
                #[cfg(feature = "protobuf")]
                crate::protobuf::c_api::init_core_state(lm, wrapper_presets);
                #[cfg(not(feature = "protobuf"))]
                drop((lm, wrapper_presets));
                SfCoreInitResult {
                    status: 0,
                    troubleshooting_enabled,
                }
            }
            Err(e) => {
                // Logging bootstrap failure: tracing pipeline is unavailable, so report to stderr.
                eprintln!("Failed to initialize core: {e:?}");
                SfCoreInitResult {
                    status: 1,
                    troubleshooting_enabled: 0,
                }
            }
        }
    })
}

fn build_log_manager(
    callback: logging::CLogCallback,
    span_callback: Option<CSpanCallback>,
) -> Result<LogManager, logging::LogError> {
    let layer = logging::CallbackLayer::from_c(callback);
    let sessions = SessionRegistry::default();
    let span_sink = span_callback
        .map(|callback| Box::new(ForeignSpanProcessor::new(callback)) as Box<dyn SpanProcessor>);
    LogManager::with_app_and_span_sinks(LoggingConfig::default(), layer, span_sink, sessions)
}

/// Emit a wrapper-originated log event through the tracing pipeline.
///
/// Uses the same level encoding as the inbound [`logging::CLogCallback`]:
/// 0=ERROR, 1=WARN, 2=INFO, 3 or higher=DEBUG.
///
/// Returns `0` on success, `1` when the pipeline is uninitialised, and `2` if the body panics.
///
/// # Safety
/// All string pointers must be valid NUL-terminated UTF-8 for the duration of
/// this call. Null pointers are treated as empty strings.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sf_core_log_event(
    level: u32,
    message: *const c_char,
    file: *const c_char,
    line: u32,
    function: *const c_char,
    logger_name: *const c_char,
) -> u32 {
    // Prevent unwinding across the FFI boundary; any panic becomes status 2.
    std::panic::catch_unwind(|| {
        if !LOGGING_INITIALIZED.load(Ordering::Acquire) {
            return 1;
        }

        let message = cstr_or_empty(message);
        let file = cstr_or_empty(file);
        let function = cstr_or_empty(function);
        let logger_name = cstr_or_empty(logger_name);

        wrapper_event!(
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::telemetry::foreign_span_processor::capturing_span_callback;

    unsafe extern "C" fn ignore_log(
        _level: u32,
        _message: *const c_char,
        _filename: *const c_char,
        _line: u32,
        _function: *const c_char,
        _logger_name: *const c_char,
    ) -> u32 {
        0
    }

    capturing_span_callback!(capture_span, SPANS);

    #[test]
    fn span_callback_receives_op_spans_through_the_built_manager() {
        let lm = build_log_manager(ignore_log, Some(capture_span)).unwrap();

        tracing::dispatcher::with_default(lm.dispatch(), || {
            drop(crate::snowflake_op_span!("connection_init", Some(7_u64)).entered());
        });

        let received = SPANS.lock().unwrap_or_else(|e| e.into_inner());
        assert_eq!(received.len(), 1, "{received:?}");
        let span: serde_json::Value = serde_json::from_str(&received[0]).unwrap();
        assert_eq!(span["name"], "connection_init");
        assert_eq!(
            span["attributes"][crate::telemetry::TELEMETRY_ID_FIELD],
            "7"
        );
    }
}
