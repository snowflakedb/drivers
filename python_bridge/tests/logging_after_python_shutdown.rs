use std::sync::{Arc, Mutex};

use pyo3::prelude::*;
use pyo3::types::{PyCFunction, PyDict, PyTuple};

fn register_recording_logger() -> Arc<Mutex<Vec<String>>> {
    let delivered = Arc::new(Mutex::new(Vec::<String>::new()));
    let delivered_for_callback = Arc::clone(&delivered);

    Python::attach(|py| {
        let callback = PyCFunction::new_closure(
            py,
            None,
            None,
            move |args: &Bound<'_, PyTuple>, _kwargs: Option<&Bound<'_, PyDict>>| {
                let message: String = args
                    .get_item(1)
                    .expect("message argument")
                    .extract()
                    .expect("message string");
                delivered_for_callback
                    .lock()
                    .expect("delivered lock")
                    .push(message);
                0u32
            },
        )
        .expect("create Python logger callback");

        let (status, _) = sf_core_python::init(py, callback.into_any().unbind());
        assert_eq!(status, 0);
    });

    delivered
}

fn shut_down_python_interpreter() {
    // SAFETY: Acquire the thread state required by Py_FinalizeEx; no Python objects
    // are accessed afterward and this integration test runs in its own process.
    let rc = unsafe {
        pyo3::ffi::PyGILState_Ensure();
        pyo3::ffi::Py_FinalizeEx()
    };
    assert_eq!(rc, 0);
    // SAFETY: Py_IsInitialized is safe to call regardless of interpreter state.
    assert_eq!(unsafe { pyo3::ffi::Py_IsInitialized() }, 0);
}

#[test]
fn background_log_after_python_shutdown_does_not_crash() {
    Python::initialize();
    let delivered_messages = register_recording_logger();

    assert_eq!(
        sf_core_python::log_event(2, "before_shutdown", "test.rs", 1, "test", ""),
        0
    );
    assert!(
        delivered_messages
            .lock()
            .expect("delivered_messages lock")
            .iter()
            .any(|msg| msg == "before_shutdown")
    );

    shut_down_python_interpreter();

    let status = std::thread::spawn(|| {
        sf_core_python::log_event(2, "after_shutdown", "test.rs", 2, "test", "")
    })
    .join()
    .expect("background logging thread panicked after Python shutdown");

    assert_eq!(status, 0);
    assert!(
        !delivered_messages
            .lock()
            .expect("delivered_messages lock")
            .iter()
            .any(|msg| msg == "after_shutdown")
    );
}
