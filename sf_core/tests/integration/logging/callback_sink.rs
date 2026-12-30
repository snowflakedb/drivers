use std::ffi::{CStr, c_char};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

use sf_core::logging::{
    AsyncCallbackLayer, CLogCallback, CallbackLayer, LogManager, LoggingConfig,
};
use sf_core::telemetry::snowflake_exporter::SessionRegistry;
use tracing::dispatcher::Dispatch;

struct CapturedEvent {
    level: u32,
    message: String,
    logger_name: String,
}

static CAPTURED: Mutex<Vec<CapturedEvent>> = Mutex::new(Vec::new());

/// Serializes tests in this module: they share the `CAPTURED` static, so
/// clearing/reading it must not interleave with another test's writes. Held
/// for the whole test body; the callback locks `CAPTURED` (a different mutex),
/// so there is no deadlock.
static TEST_GUARD: Mutex<()> = Mutex::new(());

unsafe extern "C" fn test_callback(
    level: u32,
    message: *const c_char,
    _filename: *const c_char,
    _line: u32,
    _function: *const c_char,
    logger_name: *const c_char,
) -> u32 {
    let msg = unsafe { CStr::from_ptr(message) }
        .to_string_lossy()
        .into_owned();
    let name = if logger_name.is_null() {
        String::new()
    } else {
        unsafe { CStr::from_ptr(logger_name) }
            .to_string_lossy()
            .into_owned()
    };
    CAPTURED.lock().unwrap().push(CapturedEvent {
        level,
        message: msg,
        logger_name: name,
    });
    0
}

/// Verify that events emitted through tracing are delivered to a C callback
/// registered via `CallbackLayer`.
#[test]
fn callback_layer_delivers_events() {
    let _serial = TEST_GUARD.lock().unwrap_or_else(|e| e.into_inner());
    CAPTURED.lock().unwrap().clear();

    let config = LoggingConfig::default();
    let cb: CLogCallback = test_callback;
    let lm = LogManager::with_app_sink(
        config,
        CallbackLayer::from_c(cb),
        SessionRegistry::default(),
    )
    .unwrap();
    let _guard = tracing::dispatcher::set_default(lm.dispatch());

    tracing::info!("callback_info_msg");
    tracing::warn!("callback_warn_msg");
    tracing::trace!("callback_trace_msg");

    let events = CAPTURED.lock().unwrap();
    let info_event = events
        .iter()
        .find(|e| e.message.contains("callback_info_msg"));
    assert!(
        info_event.is_some(),
        "callback should have received INFO event"
    );
    assert_eq!(info_event.unwrap().level, 2, "INFO level should map to 2");

    let warn_event = events
        .iter()
        .find(|e| e.message.contains("callback_warn_msg"));
    assert!(
        warn_event.is_some(),
        "callback should have received WARN event"
    );
    assert_eq!(warn_event.unwrap().level, 1, "WARN level should map to 1");

    let trace_event = events
        .iter()
        .find(|e| e.message.contains("callback_trace_msg"));
    assert!(
        trace_event.is_some(),
        "callback should have received TRACE event"
    );
    assert_eq!(trace_event.unwrap().level, 3, "TRACE level should map to 3");
}

/// Verify that wrapper logs submitted via `sf_core_log_event` round-trip through
/// the tracing pipeline and arrive at the C callback with `logger_name` set.
#[test]
fn sf_core_log_event_delivers_wrapper_events() {
    let _serial = TEST_GUARD.lock().unwrap_or_else(|e| e.into_inner());
    CAPTURED.lock().unwrap().clear();

    let cb: CLogCallback = test_callback;
    let init = sf_core::logging::c_api::sf_core_init_dotnet(cb, None);
    assert_eq!(init.status, 0);

    let message = c"wrapper round trip";
    let file = c"cursor.py";
    let function = c"execute";
    let logger_name = c"snowflake.connector.cursor._base";

    unsafe {
        assert_eq!(
            sf_core::logging::c_api::sf_core_log_event(
                2,
                message.as_ptr(),
                file.as_ptr(),
                10,
                function.as_ptr(),
                logger_name.as_ptr(),
            ),
            0,
            "sf_core_log_event should return 0 on success"
        );
    }

    let events = CAPTURED.lock().unwrap();
    let event = events
        .iter()
        .find(|e| e.message.contains("wrapper round trip"));
    assert!(
        event.is_some(),
        "callback should have received wrapper round-trip event"
    );
    let event = event.unwrap();
    assert_eq!(event.level, 2, "INFO level should map to 2");
    assert_eq!(event.logger_name, "snowflake.connector.cursor._base");
}

#[test]
fn sf_core_log_event_folds_trace_into_debug_on_dotnet() {
    let _serial = TEST_GUARD.lock().unwrap_or_else(|e| e.into_inner());
    CAPTURED.lock().unwrap().clear();

    let cb: CLogCallback = test_callback;
    let init = sf_core::logging::c_api::sf_core_init_dotnet(cb, None);
    assert_eq!(init.status, 0);

    let message = c"wrapper trace";
    let file = c"";
    let function = c"";
    let logger_name = c"Snowflake.Data.Client.SnowflakeDbCommand";

    unsafe {
        assert_eq!(
            sf_core::logging::c_api::sf_core_log_event(
                4,
                message.as_ptr(),
                file.as_ptr(),
                0,
                function.as_ptr(),
                logger_name.as_ptr(),
            ),
            0,
            "sf_core_log_event should return 0 on success"
        );
    }

    let events = CAPTURED.lock().unwrap();
    let event = events
        .iter()
        .find(|e| e.message.contains("wrapper trace"))
        .expect("callback should have received the wrapper event");
    assert_eq!(event.level, 3, "level 4 should arrive as DEBUG");
    assert_eq!(
        event.logger_name,
        "Snowflake.Data.Client.SnowflakeDbCommand"
    );
}

const FLUSH_TIMEOUT: Duration = Duration::from_secs(5);

fn async_manager(
    layer: AsyncCallbackLayer,
    log_file: Option<(&std::path::Path, &str)>,
) -> LogManager {
    let mut config = LoggingConfig::default();
    if let Some((dir, name)) = log_file {
        config.log_path = Some(dir.to_path_buf());
        config.log_file_name = Some(name.to_owned());
    }
    LogManager::with_app_sink(config, layer, SessionRegistry::default()).unwrap()
}

struct ClearOnDrop<T>(Arc<Mutex<Option<T>>>);

impl<T> Drop for ClearOnDrop<T> {
    fn drop(&mut self) {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).take();
    }
}

#[test]
fn async_callback_breaks_direct_infinite_recursion_and_preserves_file_sink() {
    let log_dir = tempfile::tempdir().unwrap();
    let dispatch: Arc<Mutex<Option<Dispatch>>> = Arc::default();
    let _clear = ClearOnDrop(Arc::clone(&dispatch));
    let delivered = Arc::new(Mutex::new(Vec::new()));

    let dispatch_for_cb = Arc::clone(&dispatch);
    let delivered_for_cb = Arc::clone(&delivered);
    let (layer, flush) = AsyncCallbackLayer::new(move |event| {
        let seen = {
            let mut msgs = delivered_for_cb.lock().unwrap();
            msgs.push(event.message);
            msgs.len()
        };
        if seen <= 10
            && let Some(active_dispatch) = dispatch_for_cb.lock().unwrap().clone()
        {
            tracing::dispatcher::with_default(&active_dispatch, || {
                sf_core::wrapper_event!(
                    2,
                    message = "recursive_wrapper_log",
                    file = "handler.py",
                    function = "emit",
                    line = 42,
                    logger_name = "snowflake.connector.repro",
                );
            });
        }
    });
    let lm = async_manager(layer, Some((log_dir.path(), "recursion.log")));
    *dispatch.lock().unwrap() = Some(lm.dispatch().clone());

    tracing::dispatcher::with_default(lm.dispatch(), || tracing::info!("initial_trigger_event"));

    assert!(flush.flush(FLUSH_TIMEOUT));
    assert_eq!(
        delivered.lock().unwrap().as_slice(),
        &["initial_trigger_event"]
    );

    let file = std::fs::read_to_string(log_dir.path().join("recursion.log")).unwrap();
    assert!(file.contains("initial_trigger_event"));
    assert!(file.contains("recursive_wrapper_log"));
}

#[test]
fn async_callback_allows_circular_driver_call_with_nested_block_on_without_panic() {
    let log_dir = tempfile::tempdir().unwrap();
    let runtime = Arc::new(tokio::runtime::Runtime::new().unwrap());
    let dispatch: Arc<Mutex<Option<Dispatch>>> = Arc::default();
    let _clear = ClearOnDrop(Arc::clone(&dispatch));
    let circular_result = Arc::new(AtomicUsize::new(0));
    let delivered = Arc::new(Mutex::new(Vec::new()));

    let dispatch_for_cb = Arc::clone(&dispatch);
    let runtime_for_cb = Arc::clone(&runtime);
    let result_for_cb = Arc::clone(&circular_result);
    let delivered_for_cb = Arc::clone(&delivered);
    let (layer, flush) = AsyncCallbackLayer::new(move |event| {
        delivered_for_cb.lock().unwrap().push(event.message);
        if let Some(active_dispatch) = dispatch_for_cb.lock().unwrap().clone() {
            let value = tracing::dispatcher::with_default(&active_dispatch, || {
                runtime_for_cb.block_on(async {
                    tracing::warn!("circular_nested_core_call_log");
                    42
                })
            });
            result_for_cb.store(value, Ordering::SeqCst);
        }
    });
    let lm = async_manager(layer, Some((log_dir.path(), "circular.log")));
    *dispatch.lock().unwrap() = Some(lm.dispatch().clone());

    let outer = tracing::dispatcher::with_default(lm.dispatch(), || {
        runtime.block_on(async {
            tracing::info!("outer_block_on_event");
            7_u32
        })
    });

    assert_eq!(outer, 7);
    assert!(flush.flush(FLUSH_TIMEOUT));
    assert_eq!(circular_result.load(Ordering::SeqCst), 42);
    assert_eq!(
        delivered.lock().unwrap().as_slice(),
        &["outer_block_on_event"]
    );

    let file = std::fs::read_to_string(log_dir.path().join("circular.log")).unwrap();
    assert!(file.contains("outer_block_on_event"));
    assert!(file.contains("circular_nested_core_call_log"));
}

#[test]
fn async_callback_bounds_cross_thread_burst_and_reports_drops() {
    let (tx, rx) = mpsc::channel();
    let first = AtomicBool::new(true);
    let delivered = Arc::new(Mutex::new(Vec::new()));
    let dispatch: Arc<Mutex<Option<Dispatch>>> = Arc::default();
    let _clear = ClearOnDrop(Arc::clone(&dispatch));

    let delivered_for_cb = Arc::clone(&delivered);
    let dispatch_for_cb = Arc::clone(&dispatch);
    let (layer, flush) = AsyncCallbackLayer::with_max_bytes(
        move |event| {
            if first.swap(false, Ordering::SeqCst)
                && let Some(active_dispatch) = dispatch_for_cb.lock().unwrap().clone()
            {
                std::thread::spawn(move || {
                    tracing::dispatcher::with_default(&active_dispatch, || {
                        for i in 0..32 {
                            tracing::info!("cross_thread_info_{i}");
                        }
                    });
                })
                .join()
                .unwrap();
                let _ = tx.send(());
            }
            delivered_for_cb.lock().unwrap().push(event);
        },
        1024,
    );
    let lm = async_manager(layer, None);
    *dispatch.lock().unwrap() = Some(lm.dispatch().clone());

    tracing::dispatcher::with_default(lm.dispatch(), || tracing::info!("seed_event"));
    rx.recv_timeout(FLUSH_TIMEOUT).unwrap();
    assert!(flush.flush(FLUSH_TIMEOUT));

    let events = delivered.lock().unwrap();
    let messages: Vec<&str> = events.iter().map(|event| event.message.as_str()).collect();
    assert!(messages.contains(&"cross_thread_info_0"));
    assert!(!messages.contains(&"cross_thread_info_31"));
    assert!(events.iter().any(|event| {
        event.level == 1
            && event.message.contains("Dropped")
            && event.message.contains("log queue overflow")
    }));
}

#[test]
fn async_callback_from_c_delivers_and_flushes() {
    let _serial = TEST_GUARD.lock().unwrap_or_else(|e| e.into_inner());
    CAPTURED.lock().unwrap().clear();

    let (layer, flush) = AsyncCallbackLayer::from_c(test_callback);
    let lm = async_manager(layer, None);
    tracing::dispatcher::with_default(lm.dispatch(), || {
        tracing::info!("async_c_info");
        sf_core::wrapper_event!(
            1,
            message = "async_c_wrapper_warn",
            file = "driver.cs",
            function = "Open",
            line = 12,
            logger_name = "Snowflake.Data.Driver",
        );
    });
    assert!(flush.flush(FLUSH_TIMEOUT));

    let events = CAPTURED.lock().unwrap();
    assert!(
        events
            .iter()
            .any(|event| event.level == 2 && event.message.contains("async_c_info"))
    );
    assert!(events.iter().any(|event| {
        event.level == 1
            && event.message == "async_c_wrapper_warn"
            && event.logger_name == "Snowflake.Data.Driver"
    }));
}
