//! Stub implementation of the sf_core C API for integration testing.
//!
//! # Method-string protocol
//!
//! Both `sf_core_api_call_proto` and `sf_core_api_call_proto_async` interpret the
//! `method` C string to decide what to do:
//!
//! | method           | behavior                                                                  |
//! |------------------|------------------------------------------------------------------------   |
//! | `echo_increment` | Return request bytes with each byte incremented by 1 (wrapping), status 0 |
//! | `delay_ms:N`     | Sleep N milliseconds, then return request bytes unchanged, status 0       |
//! | `block`          | Park on a condvar until `sf_core_api_cancel` signals it                   |
//! | `block_unwind`   | Like `block`, then park again until `sf_stub_release_unwinding` is called |
//! | `error:N`        | Return request bytes unchanged, status N                                  |
//! | `null_ptr`       | Fire callback with ptr=null, len=0, status 0 (malformed response)         |
//! | `huge_len`       | Fire callback with valid ptr but len=usize::MAX, status 0 (overflow)      |
//! | *(anything else)*| Same as `echo_increment`                                                  |
//!
//! # Logging
//!
//! | export              | behavior                                                                 |
//! |---------------------|--------------------------------------------------------------------------|
//! | `sf_stub_emit_log`  | Invoke the `sf_core_init_dotnet` log callback on a worker thread and join it |
//! | `sf_core_log_event` | Invoke the same callback synchronously and return 1 when none is registered |
//!
//! # Token cache
//!
//! `sf_core_token_cache_configure` matches the sf_core C ABI (kind `0` default,
//! `1` file, `2` custom; status `0` ok, `1` not found, `2` error, `3` invalid
//! argument). Default clears installed callbacks. File does the same except on
//! Windows, where it returns invalid-argument and leaves the callbacks in place.
//! Custom stores the function pointers. `release` runs when that set is dropped,
//! outside the lock. A non-ok configure does not call `release`.
//!
//! `sf_stub_token_cache_get`, `sf_stub_token_cache_save`, and
//! `sf_stub_token_cache_remove` invoke the installed callbacks on the caller
//! thread. `sf_stub_token_cache_invoke_on_foreign_thread` does one op (`1` get,
//! `2` save, `3` remove) on a joined thread. `sf_stub_token_cache_invoke_concurrent`
//! runs the same op on `thread_count` threads without a barrier. Return `0` when
//! the callback ran (`out_cb_status` is the callback status). Return `3` when
//! the arguments are unusable or no custom callbacks are installed. Return `2`
//! when the stub panics or a worker fails. A `get` status other than OK is
//! preserved and the returned buffer is freed without being read. An OK buffer
//! is copied and then freed; the caller frees the stub's copy with
//! `sf_core_free_buffer`.
//!
//! # Leak counter
//!
//! Every response buffer allocated by this stub increments `ALLOC_COUNT`.
//! Every call to `sf_core_free_buffer` decrements it.
//! Tests read the counter via `sf_stub_leaked_alloc_count()` after a workload
//! completes to verify every allocation was freed exactly once.

use std::collections::HashMap;
use std::ffi::{CStr, c_char, c_void};
use std::sync::atomic::{AtomicI64, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock, RwLock};
use std::time::Duration;

type CLogCallback = unsafe extern "C" fn(
    u32,
    *const c_char,
    *const c_char,
    u32,
    *const c_char,
    *const c_char,
) -> u32;

type CSpanCallback = unsafe extern "C" fn(*const u8, usize);

static LOG_CALLBACK: OnceLock<CLogCallback> = OnceLock::new();

static LAST_GENERATED_HANDLE_ID: AtomicU64 = AtomicU64::new(1);

static UNWINDING_RELEASED: (Mutex<bool>, Condvar) = (Mutex::new(false), Condvar::new());

/// Counts live allocated response buffers. Decremented by `sf_core_free_buffer`.
static CURRENTLY_ALLOCATED_RESPONSES_COUNT: AtomicI64 = AtomicI64::new(0);

/// The gate held for each in-flight async call.
/// Inner bool = cancelled flag; condvar wakes the thread.
type AsyncCallExecutionBlockingGate = (Mutex<bool>, Condvar);

static ASYNC_CALL_EXECUTION_BLOCKING_GATES_HANDLE_MAP: OnceLock<
    Mutex<HashMap<u64, Arc<AsyncCallExecutionBlockingGate>>>,
> = OnceLock::new();

fn async_call_execution_blocking_gates_handle_map()
-> &'static Mutex<HashMap<u64, Arc<AsyncCallExecutionBlockingGate>>> {
    ASYNC_CALL_EXECUTION_BLOCKING_GATES_HANDLE_MAP.get_or_init(|| Mutex::new(HashMap::new()))
}

#[derive(Clone, PartialEq)]
enum Action {
    EchoIncrement,
    DelayMs(u64),
    Block,
    BlockThenUnwind,
    Error(usize),
    NullPtr,
    HugeLen,
}

/// Parse the `method` argument at the FFI boundary into an owned `Action`.
/// All raw-pointer work happens here; callers on background threads use owned
/// values only.
#[allow(clippy::needless_return, clippy::collapsible_if)]
fn parse_action(method: *const c_char) -> Action {
    let s = if method.is_null() {
        return Action::EchoIncrement;
    } else {
        unsafe { CStr::from_ptr(method) }.to_str().unwrap_or("echo")
    };

    match s {
        "block" => return Action::Block,
        "block_unwind" => return Action::BlockThenUnwind,
        "null_ptr" => return Action::NullPtr,
        "huge_len" => return Action::HugeLen,
        _ => {
            if let Some(rest) = s.strip_prefix("delay_ms:") {
                if let Ok(ms) = rest.parse::<u64>() {
                    return Action::DelayMs(ms);
                }
            }
            if let Some(rest) = s.strip_prefix("error:") {
                if let Ok(code) = rest.parse::<usize>() {
                    return Action::Error(code);
                }
            }
            Action::EchoIncrement
        }
    }
}

/// Boxes `data` into a tracked heap allocation.
/// The pointer is later freed by `sf_core_free_buffer`, which decrements the counter.
fn alloc_response(data: &[u8]) -> (*const u8, usize) {
    let boxed: Box<[u8]> = data.into();
    let len = data.len();
    let ptr = Box::into_raw(boxed) as *const u8;
    CURRENTLY_ALLOCATED_RESPONSES_COUNT.fetch_add(1, Ordering::Relaxed);
    (ptr, len)
}

// ---------------------------------------------------------------------------
// C API exports
// ---------------------------------------------------------------------------

/// Initialize the stub.
///
/// Returns a value that matches the `SfCoreInitResult` layout used by the real
/// sf_core: `{ status: u32, troubleshooting_enabled: u32 }` packed as `u64`.
/// The .NET side reads only the low 32 bits (status = 0 = success).
#[unsafe(no_mangle)]
pub extern "C" fn sf_core_init_dotnet(
    callback: CLogCallback,
    _span_callback: Option<CSpanCallback>,
) -> u64 {
    let _ = LOG_CALLBACK.set(callback);
    0u64
}

#[allow(clippy::manual_unwrap_or)]
#[unsafe(no_mangle)]
pub extern "C" fn sf_stub_emit_log(
    level: u32,
    message: *const c_char,
    file: *const c_char,
    line: u32,
    function: *const c_char,
    logger_name: *const c_char,
) -> u32 {
    let Some(callback) = LOG_CALLBACK.get().copied() else {
        return 1;
    };
    let message = message as usize;
    let file = file as usize;
    let function = function as usize;
    let logger_name = logger_name as usize;
    match std::thread::spawn(move || {
        // SAFETY: this thread is joined before `sf_stub_emit_log` returns, so
        // the caller's C strings remain valid for the callback.
        unsafe {
            callback(
                level,
                message as *const c_char,
                file as *const c_char,
                line,
                function as *const c_char,
                logger_name as *const c_char,
            )
        }
    })
    .join()
    {
        Ok(status) => status,
        Err(_) => 2,
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn sf_core_log_event(
    level: u32,
    message: *const c_char,
    file: *const c_char,
    line: u32,
    function: *const c_char,
    logger_name: *const c_char,
) -> u32 {
    let Some(callback) = LOG_CALLBACK.get().copied() else {
        return 1;
    };
    // SAFETY: the caller keeps the C strings valid for this synchronous call.
    unsafe { callback(level, message, file, line, function, logger_name) }
}

/// Synchronous proto call.  Behavior driven by the `method` string.
#[allow(clippy::missing_safety_doc)]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sf_core_api_call_proto(
    _api: *const c_char,
    method: *const c_char,
    request: *const u8,
    request_len: usize,
    response: *mut *const u8,
    response_len: *mut usize,
) -> usize {
    let request_bytes: &[u8] = if request.is_null() || request_len == 0 {
        &[]
    } else {
        unsafe { std::slice::from_raw_parts(request, request_len) }
    };
    let action = parse_action(method);

    let status: usize = match action {
        Action::DelayMs(ms) => {
            std::thread::sleep(Duration::from_millis(ms));
            0
        }
        Action::Block | Action::BlockThenUnwind => {
            panic!("Sync callers don't have a cancel handle");
        }
        Action::Error(code) => code,
        Action::EchoIncrement => 0,
        Action::NullPtr => {
            unsafe {
                *response = std::ptr::null();
                *response_len = 0;
            }
            return 0;
        }
        Action::HugeLen => {
            // Allocate a tiny buffer but report an absurdly large length.
            let (ptr, _) = alloc_response(&[0u8; 1]);
            unsafe {
                *response = ptr;
                *response_len = usize::MAX;
            }
            return 0;
        }
    };

    // echo_increment returns bytes with each value incremented by 1 (wrapping).
    // All other actions return the original request bytes.
    let incremented: Vec<u8>;
    let response_payload: &[u8] = if action == Action::EchoIncrement {
        incremented = request_bytes.iter().map(|b| b + 1).collect();
        &incremented
    } else {
        request_bytes
    };

    let (ptr, len) = alloc_response(response_payload);
    unsafe {
        *response = ptr;
        *response_len = len;
    }
    status
}

/// Async proto call.
///
/// Spawns a background thread that:
/// 1. Waits according to the `method` gate protocol.
/// 2. Fires `callback(user_data, status, ptr, len)` unless cancelled.
///
/// The response buffer passed to the callback is stack/thread-local and freed
/// immediately after the callback returns — the callback must copy before returning,
/// matching the real sf_core contract.  `sf_core_free_buffer` is **not** called for
/// async responses; only sync responses need explicit freeing.
///
/// Returns a non-zero async handle for use with `sf_core_api_cancel`.
#[allow(clippy::missing_safety_doc)]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sf_core_api_call_proto_async(
    _api: *const c_char,
    method: *const c_char,
    request: *const u8,
    request_len: usize,
    callback: unsafe extern "C" fn(*mut c_void, usize, *const u8, usize),
    user_data: *mut c_void,
) -> u64 {
    let action = parse_action(method);
    let request_vec: Vec<u8> = if request.is_null() || request_len == 0 {
        Vec::new()
    } else {
        unsafe { std::slice::from_raw_parts(request, request_len).to_vec() }
    };
    // Transfer pointers as `usize` which is `Send`; reconstruct inside the thread.
    let callback_addr = callback as usize;
    let user_data_addr = user_data as usize;

    let handle = LAST_GENERATED_HANDLE_ID.fetch_add(1, Ordering::Relaxed);

    let gate: Arc<AsyncCallExecutionBlockingGate> = Arc::new((Mutex::new(false), Condvar::new()));
    async_call_execution_blocking_gates_handle_map()
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .insert(handle, gate.clone());

    std::thread::spawn(move || {
        // SAFETY: these values are reconstructed from pointers the .NET side passed
        // in; .NET guarantees liveness until the callback fires.
        let callback: unsafe extern "C" fn(*mut c_void, usize, *const u8, usize) =
            unsafe { std::mem::transmute(callback_addr) };
        let user_data = user_data_addr as *mut c_void;
        let cancelled = match &action {
            Action::Block => {
                let (lock, cvar) = gate.as_ref();
                let guard = lock.lock().unwrap_or_else(|p| p.into_inner());
                *cvar
                    .wait_while(guard, |cancelled| !*cancelled)
                    .unwrap_or_else(|p| p.into_inner())
            }
            Action::BlockThenUnwind => {
                let (lock, cvar) = gate.as_ref();
                let guard = lock.lock().unwrap_or_else(|p| p.into_inner());
                let cancelled = *cvar
                    .wait_while(guard, |cancelled| !*cancelled)
                    .unwrap_or_else(|p| p.into_inner());
                wait_until_unwinding_released();
                cancelled
            }
            Action::DelayMs(ms) => {
                let (lock, cvar) = gate.as_ref();
                let guard = lock.lock().unwrap_or_else(|p| p.into_inner());
                let (guard, _) = cvar
                    .wait_timeout_while(guard, Duration::from_millis(*ms), |cancelled| !*cancelled)
                    .unwrap_or_else(|p| p.into_inner());
                *guard
            }
            Action::EchoIncrement | Action::Error(_) | Action::NullPtr | Action::HugeLen => {
                // Check the canceled flag even for instant responses.
                *gate.0.lock().unwrap_or_else(|p| p.into_inner())
            }
        };

        // Clean up gate registration regardless of outcome.
        async_call_execution_blocking_gates_handle_map()
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(&handle);

        if cancelled {
            // Fire callback with status=2 (cancellation) — matching real sf_core contract.
            // The response is empty; the managed side detects status=2 and transitions
            // the TCS to Canceled.
            let empty: &[u8] = &[];
            unsafe { callback(user_data, 2, empty.as_ptr(), 0) };
            return;
        }

        // Handle malformed response actions (NullPtr / HugeLen).
        match action {
            Action::NullPtr => {
                unsafe { callback(user_data, 0, std::ptr::null(), 0) };
                return;
            }
            Action::HugeLen => {
                let one_byte: [u8; 1] = [0];
                unsafe { callback(user_data, 0, one_byte.as_ptr(), usize::MAX) };
                return;
            }
            _ => {}
        }

        let status: usize = match action {
            Action::Error(code) => code,
            _ => 0,
        };

        // echo_increment returns bytes with each value incremented by 1 (wrapping).
        // All other actions return the original request bytes.
        let response_vec: Vec<u8> = if matches!(action, Action::EchoIncrement) {
            request_vec.iter().map(|&b| b.wrapping_add(1)).collect()
        } else {
            request_vec
        };

        // The response buffer lives only for the callback invocation.
        let boxed: Box<[u8]> = response_vec.into_boxed_slice();
        let ptr = boxed.as_ptr();
        let len = boxed.len();
        // SAFETY: ptr/len are valid for the duration of the call; callback must copy.
        unsafe { callback(user_data, status, ptr, len) };
        // `boxed` drops here, freeing the response buffer.
        // No ALLOC_COUNT change: the callback owns any copy it makes via ArrayPool.
    });

    handle
}

fn wait_until_unwinding_released() {
    let (lock, cvar) = &UNWINDING_RELEASED;
    let guard = lock.lock().unwrap_or_else(|p| p.into_inner());
    let mut released = cvar
        .wait_while(guard, |released| !*released)
        .unwrap_or_else(|p| p.into_inner());
    *released = false;
}

/// Free a buffer previously returned by `sf_core_api_call_proto`.
/// Decrements the leak counter.
#[allow(clippy::missing_safety_doc)]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sf_core_free_buffer(buffer: *const u8, len: usize) {
    unsafe {
        drop(Box::from_raw(std::ptr::slice_from_raw_parts_mut(
            buffer as *mut u8,
            len,
        )));
    }
    CURRENTLY_ALLOCATED_RESPONSES_COUNT.fetch_sub(1, Ordering::Relaxed);
}

/// Signal cancellation for an in-flight async call.
///
/// Sets the gate's canceled flag and notifies the condvar so the parked thread
/// wakes, sees the flag, and skips the response callback — matching real sf_core.
/// Unknown handles are silently ignored.
#[allow(clippy::missing_safety_doc)]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sf_core_api_cancel(async_handle: u64) {
    let gate = async_call_execution_blocking_gates_handle_map()
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .remove(&async_handle);

    if let Some(gate) = gate {
        let (lock, cvar) = gate.as_ref();
        *lock.lock().unwrap_or_else(|p| p.into_inner()) = true;
        cvar.notify_all();
    }
}

// ---------------------------------------------------------------------------
// Test-control exports
// ---------------------------------------------------------------------------

/// Lets one `block_unwind` call that has been cancelled fire its callback.
#[unsafe(no_mangle)]
pub extern "C" fn sf_stub_release_unwinding() {
    let (lock, cvar) = &UNWINDING_RELEASED;
    *lock.lock().unwrap_or_else(|p| p.into_inner()) = true;
    cvar.notify_all();
}

/// Returns the current live allocation count.
///
/// Zero after a complete workload = every sync response buffer was freed exactly
/// once.  Positive = leak.  Negative = double-free.
#[unsafe(no_mangle)]
pub extern "C" fn sf_stub_leaked_alloc_count() -> i64 {
    CURRENTLY_ALLOCATED_RESPONSES_COUNT.load(Ordering::Relaxed)
}

pub const SF_CORE_TOKEN_CACHE_KIND_DEFAULT: u32 = 0;
pub const SF_CORE_TOKEN_CACHE_KIND_FILE: u32 = 1;
pub const SF_CORE_TOKEN_CACHE_KIND_CUSTOM: u32 = 2;

pub const SF_CORE_TOKEN_CACHE_STATUS_OK: u32 = 0;
pub const SF_CORE_TOKEN_CACHE_STATUS_NOT_FOUND: u32 = 1;
pub const SF_CORE_TOKEN_CACHE_STATUS_ERROR: u32 = 2;
pub const SF_CORE_TOKEN_CACHE_STATUS_INVALID_ARG: u32 = 3;

const STUB_TOKEN_CACHE_OP_GET: u32 = 1;
const STUB_TOKEN_CACHE_OP_SAVE: u32 = 2;
const STUB_TOKEN_CACHE_OP_REMOVE: u32 = 3;
const MAX_CALLBACK_TOKEN_BYTES: usize = 1024 * 1024;
const MAX_CONCURRENT_TOKEN_CACHE_THREADS: u32 = 64;

type SfCoreTokenCacheGet =
    unsafe extern "C-unwind" fn(*mut c_void, *const u8, usize, *mut *mut u8, *mut usize) -> u32;
type SfCoreTokenCacheSave =
    unsafe extern "C-unwind" fn(*mut c_void, *const u8, usize, *const u8, usize) -> u32;
type SfCoreTokenCacheRemove = unsafe extern "C-unwind" fn(*mut c_void, *const u8, usize) -> u32;
type SfCoreTokenCacheFree = unsafe extern "C-unwind" fn(*mut u8, usize);
type SfCoreTokenCacheRelease = unsafe extern "C-unwind" fn(*mut c_void);

#[repr(C)]
#[derive(Copy, Clone)]
pub struct SfCoreTokenCacheCallbacks {
    pub user_data: *mut c_void,
    pub get: Option<SfCoreTokenCacheGet>,
    pub save: Option<SfCoreTokenCacheSave>,
    pub remove: Option<SfCoreTokenCacheRemove>,
    pub free: Option<SfCoreTokenCacheFree>,
    pub release: Option<SfCoreTokenCacheRelease>,
}

const _: () = {
    use std::mem::{align_of, offset_of, size_of};
    assert!(size_of::<SfCoreTokenCacheCallbacks>() == size_of::<usize>() * 6);
    assert!(align_of::<SfCoreTokenCacheCallbacks>() == align_of::<usize>());
    assert!(offset_of!(SfCoreTokenCacheCallbacks, user_data) == 0);
    assert!(offset_of!(SfCoreTokenCacheCallbacks, get) == size_of::<usize>());
    assert!(offset_of!(SfCoreTokenCacheCallbacks, save) == size_of::<usize>() * 2);
    assert!(offset_of!(SfCoreTokenCacheCallbacks, remove) == size_of::<usize>() * 3);
    assert!(offset_of!(SfCoreTokenCacheCallbacks, free) == size_of::<usize>() * 4);
    assert!(offset_of!(SfCoreTokenCacheCallbacks, release) == size_of::<usize>() * 5);
};

#[derive(Copy, Clone)]
struct CallbackUserData(*mut c_void);

// SAFETY: the host that registers `user_data` guarantees it can move to any
// thread that invokes the callbacks, and that it stays valid until `release`
// returns. The stub never dereferences it.
unsafe impl Send for CallbackUserData {}

// SAFETY: the host guarantees concurrent callback calls on this pointer are
// safe. The stub never dereferences it.
unsafe impl Sync for CallbackUserData {}

struct InstalledCallbacks {
    user_data: CallbackUserData,
    get: SfCoreTokenCacheGet,
    save: SfCoreTokenCacheSave,
    remove: SfCoreTokenCacheRemove,
    free: SfCoreTokenCacheFree,
    release: Option<SfCoreTokenCacheRelease>,
}

impl Drop for InstalledCallbacks {
    fn drop(&mut self) {
        let Some(release) = self.release else {
            return;
        };
        // SAFETY: `release` is the host function paired with `user_data`. The
        // host keeps that pointer valid until `release` returns. This runs
        // outside the callback lock.
        unsafe { release(self.user_data.0) };
    }
}

enum PendingInstall {
    Clear,
    Custom(InstalledCallbacks),
}

static INSTALLED_CALLBACKS: RwLock<Option<Arc<InstalledCallbacks>>> = RwLock::new(None);

fn lock_write(
    lock: &RwLock<Option<Arc<InstalledCallbacks>>>,
) -> std::sync::RwLockWriteGuard<'_, Option<Arc<InstalledCallbacks>>> {
    lock.write()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn lock_read(
    lock: &RwLock<Option<Arc<InstalledCallbacks>>>,
) -> std::sync::RwLockReadGuard<'_, Option<Arc<InstalledCallbacks>>> {
    lock.read().unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn current_callbacks() -> Option<Arc<InstalledCallbacks>> {
    lock_read(&INSTALLED_CALLBACKS).clone()
}

fn decode_pending(
    kind: u32,
    callbacks: *const SfCoreTokenCacheCallbacks,
) -> Result<PendingInstall, u32> {
    match kind {
        SF_CORE_TOKEN_CACHE_KIND_DEFAULT => Ok(PendingInstall::Clear),
        #[cfg(not(windows))]
        SF_CORE_TOKEN_CACHE_KIND_FILE => Ok(PendingInstall::Clear),
        #[cfg(windows)]
        SF_CORE_TOKEN_CACHE_KIND_FILE => Err(SF_CORE_TOKEN_CACHE_STATUS_INVALID_ARG),
        SF_CORE_TOKEN_CACHE_KIND_CUSTOM => {
            if callbacks.is_null() {
                return Err(SF_CORE_TOKEN_CACHE_STATUS_INVALID_ARG);
            }
            // SAFETY: `callbacks` is non-null and the caller keeps it alive for this call.
            let callbacks = unsafe { &*callbacks };
            let (Some(get), Some(save), Some(remove), Some(free)) = (
                callbacks.get,
                callbacks.save,
                callbacks.remove,
                callbacks.free,
            ) else {
                return Err(SF_CORE_TOKEN_CACHE_STATUS_INVALID_ARG);
            };
            Ok(PendingInstall::Custom(InstalledCallbacks {
                user_data: CallbackUserData(callbacks.user_data),
                get,
                save,
                remove,
                free,
                release: callbacks.release,
            }))
        }
        _ => Err(SF_CORE_TOKEN_CACHE_STATUS_INVALID_ARG),
    }
}

fn install_pending(pending: PendingInstall) {
    let replacement = match pending {
        PendingInstall::Clear => None,
        PendingInstall::Custom(callbacks) => Some(Arc::new(callbacks)),
    };
    let previous = {
        let mut guard = lock_write(&INSTALLED_CALLBACKS);
        std::mem::replace(&mut *guard, replacement)
    };
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| drop(previous)));
}

/// # Safety
///
/// When `kind` is [`SF_CORE_TOKEN_CACHE_KIND_CUSTOM`] and `callbacks` is
/// non-null, `callbacks` must point at a [`SfCoreTokenCacheCallbacks`] that
/// stays valid for this call. A return other than
/// [`SF_CORE_TOKEN_CACHE_STATUS_OK`] does not call `release`. Other kinds do
/// not read `callbacks`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sf_core_token_cache_configure(
    kind: u32,
    callbacks: *const SfCoreTokenCacheCallbacks,
) -> u32 {
    let pending = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        decode_pending(kind, callbacks)
    }));
    match pending {
        Ok(Ok(pending)) => {
            install_pending(pending);
            SF_CORE_TOKEN_CACHE_STATUS_OK
        }
        Ok(Err(status)) => status,
        Err(_) => SF_CORE_TOKEN_CACHE_STATUS_ERROR,
    }
}

struct ReturnedBuffer {
    ptr: *mut u8,
    len: usize,
    free: SfCoreTokenCacheFree,
}

impl Drop for ReturnedBuffer {
    fn drop(&mut self) {
        if self.ptr.is_null() {
            return;
        }
        // SAFETY: `ptr` and `len` are the pair the get callback wrote, and
        // `free` is the host function registered with them. This runs once.
        unsafe { (self.free)(self.ptr, self.len) };
    }
}

fn call_get(callbacks: &InstalledCallbacks, key: &[u8]) -> (u32, Vec<u8>) {
    let mut out_ptr: *mut u8 = std::ptr::null_mut();
    let mut out_len: usize = 0;
    // SAFETY: `get` is the host function stored for this callback set. `key`
    // is borrowed for this call. `out_ptr` and `out_len` are writable locals.
    let status = unsafe {
        (callbacks.get)(
            callbacks.user_data.0,
            key.as_ptr(),
            key.len(),
            &mut out_ptr,
            &mut out_len,
        )
    };
    let returned = ReturnedBuffer {
        ptr: out_ptr,
        len: out_len,
        free: callbacks.free,
    };
    if status != SF_CORE_TOKEN_CACHE_STATUS_OK {
        return (status, Vec::new());
    }
    if returned.ptr.is_null() {
        if returned.len > 0 {
            return (SF_CORE_TOKEN_CACHE_STATUS_ERROR, Vec::new());
        }
        return (status, Vec::new());
    }
    if returned.len == 0 || returned.len > MAX_CALLBACK_TOKEN_BYTES {
        let status = if returned.len > MAX_CALLBACK_TOKEN_BYTES {
            SF_CORE_TOKEN_CACHE_STATUS_ERROR
        } else {
            status
        };
        return (status, Vec::new());
    }
    // SAFETY: the callback returned OK, `len` is within
    // `MAX_CALLBACK_TOKEN_BYTES`, and `ptr` addresses that many initialized
    // bytes. The copy finishes before `free` runs.
    let bytes = unsafe { std::slice::from_raw_parts(returned.ptr, returned.len) }.to_vec();
    drop(returned);
    if std::str::from_utf8(&bytes).is_err() {
        return (SF_CORE_TOKEN_CACHE_STATUS_ERROR, Vec::new());
    }
    (SF_CORE_TOKEN_CACHE_STATUS_OK, bytes)
}

fn call_save(callbacks: &InstalledCallbacks, key: &[u8], value: &[u8]) -> u32 {
    // SAFETY: `save` is the host function stored for this callback set. `key`
    // and `value` are borrowed for this call.
    unsafe {
        (callbacks.save)(
            callbacks.user_data.0,
            key.as_ptr(),
            key.len(),
            value.as_ptr(),
            value.len(),
        )
    }
}

fn call_remove(callbacks: &InstalledCallbacks, key: &[u8]) -> u32 {
    // SAFETY: `remove` is the host function stored for this callback set.
    // `key` is borrowed for this call.
    unsafe { (callbacks.remove)(callbacks.user_data.0, key.as_ptr(), key.len()) }
}

fn run_op(
    callbacks: &InstalledCallbacks,
    op: u32,
    key: &[u8],
    value: &[u8],
) -> Result<(u32, Vec<u8>), u32> {
    if !matches!(
        op,
        STUB_TOKEN_CACHE_OP_GET | STUB_TOKEN_CACHE_OP_SAVE | STUB_TOKEN_CACHE_OP_REMOVE
    ) {
        return Err(SF_CORE_TOKEN_CACHE_STATUS_INVALID_ARG);
    }
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| match op {
        STUB_TOKEN_CACHE_OP_GET => call_get(callbacks, key),
        STUB_TOKEN_CACHE_OP_SAVE => (call_save(callbacks, key, value), Vec::new()),
        _ => (call_remove(callbacks, key), Vec::new()),
    }));
    match result {
        Ok(pair) => Ok(pair),
        Err(_) => Ok((SF_CORE_TOKEN_CACHE_STATUS_ERROR, Vec::new())),
    }
}

unsafe fn copy_bytes(ptr: *const u8, len: usize) -> Result<Vec<u8>, u32> {
    if len == 0 {
        return Ok(Vec::new());
    }
    if ptr.is_null() || len > MAX_CALLBACK_TOKEN_BYTES {
        return Err(SF_CORE_TOKEN_CACHE_STATUS_INVALID_ARG);
    }
    // SAFETY: the caller guarantees `ptr` addresses `len` initialized bytes.
    Ok(unsafe { std::slice::from_raw_parts(ptr, len) }.to_vec())
}

fn write_status(out_cb_status: *mut u32, status: u32) {
    if out_cb_status.is_null() {
        return;
    }
    // SAFETY: `out_cb_status` is non-null and writable for this call.
    unsafe { *out_cb_status = status };
}

fn write_token(bytes: &[u8], out_ptr: *mut *mut u8, out_len: *mut usize) {
    if out_ptr.is_null() || out_len.is_null() {
        return;
    }
    if bytes.is_empty() {
        // SAFETY: `out_ptr` and `out_len` are non-null and writable for this call.
        unsafe {
            *out_ptr = std::ptr::null_mut();
            *out_len = 0;
        }
        return;
    }
    let (ptr, len) = alloc_response(bytes);
    // SAFETY: `out_ptr` and `out_len` are non-null and writable for this call.
    // `ptr` is the allocation `sf_core_free_buffer` later frees.
    unsafe {
        *out_ptr = ptr as *mut u8;
        *out_len = len;
    }
}

fn dispatch_local(op: u32, key: &[u8], value: &[u8]) -> Result<(u32, Vec<u8>), u32> {
    let Some(callbacks) = current_callbacks() else {
        return Err(SF_CORE_TOKEN_CACHE_STATUS_INVALID_ARG);
    };
    if !matches!(
        op,
        STUB_TOKEN_CACHE_OP_GET | STUB_TOKEN_CACHE_OP_SAVE | STUB_TOKEN_CACHE_OP_REMOVE
    ) {
        return Err(SF_CORE_TOKEN_CACHE_STATUS_INVALID_ARG);
    }
    run_op(&callbacks, op, key, value)
}

/// # Safety
///
/// `key` is null or addresses `key_len` readable bytes. `out_ptr`, `out_len`,
/// and `out_cb_status` are writable. A non-null buffer written to `out_ptr` is
/// freed with `sf_core_free_buffer`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sf_stub_token_cache_get(
    key: *const u8,
    key_len: usize,
    out_ptr: *mut *mut u8,
    out_len: *mut usize,
    out_cb_status: *mut u32,
) -> u32 {
    if out_ptr.is_null() || out_len.is_null() || out_cb_status.is_null() {
        return SF_CORE_TOKEN_CACHE_STATUS_INVALID_ARG;
    }
    // SAFETY: the caller upholds the byte-slice contract for `key`.
    let key = match unsafe { copy_bytes(key, key_len) } {
        Ok(key) => key,
        Err(status) => return status,
    };
    match dispatch_local(STUB_TOKEN_CACHE_OP_GET, &key, &[]) {
        Ok((status, token)) => {
            write_status(out_cb_status, status);
            write_token(&token, out_ptr, out_len);
            SF_CORE_TOKEN_CACHE_STATUS_OK
        }
        Err(status) => status,
    }
}

/// # Safety
///
/// `key` and `val` are null or address `key_len` and `val_len` readable bytes.
/// `out_cb_status` is writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sf_stub_token_cache_save(
    key: *const u8,
    key_len: usize,
    val: *const u8,
    val_len: usize,
    out_cb_status: *mut u32,
) -> u32 {
    if out_cb_status.is_null() {
        return SF_CORE_TOKEN_CACHE_STATUS_INVALID_ARG;
    }
    // SAFETY: the caller upholds the byte-slice contract for `key` and `val`.
    let key = match unsafe { copy_bytes(key, key_len) } {
        Ok(key) => key,
        Err(status) => return status,
    };
    let val = match unsafe { copy_bytes(val, val_len) } {
        Ok(val) => val,
        Err(status) => return status,
    };
    match dispatch_local(STUB_TOKEN_CACHE_OP_SAVE, &key, &val) {
        Ok((status, _)) => {
            write_status(out_cb_status, status);
            SF_CORE_TOKEN_CACHE_STATUS_OK
        }
        Err(status) => status,
    }
}

/// # Safety
///
/// `key` is null or addresses `key_len` readable bytes. `out_cb_status` is writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sf_stub_token_cache_remove(
    key: *const u8,
    key_len: usize,
    out_cb_status: *mut u32,
) -> u32 {
    if out_cb_status.is_null() {
        return SF_CORE_TOKEN_CACHE_STATUS_INVALID_ARG;
    }
    // SAFETY: the caller upholds the byte-slice contract for `key`.
    let key = match unsafe { copy_bytes(key, key_len) } {
        Ok(key) => key,
        Err(status) => return status,
    };
    match dispatch_local(STUB_TOKEN_CACHE_OP_REMOVE, &key, &[]) {
        Ok((status, _)) => {
            write_status(out_cb_status, status);
            SF_CORE_TOKEN_CACHE_STATUS_OK
        }
        Err(status) => status,
    }
}

/// # Safety
///
/// `key` and `val` are null or address `key_len` and `val_len` readable bytes
/// until this call returns. `out_cb_status` is writable. For a get, `out_ptr`
/// and `out_len` are writable, and a non-null buffer written there is freed
/// with `sf_core_free_buffer`. `op` is `1` (get), `2` (save), or `3` (remove).
#[allow(clippy::too_many_arguments)]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sf_stub_token_cache_invoke_on_foreign_thread(
    op: u32,
    key: *const u8,
    key_len: usize,
    val: *const u8,
    val_len: usize,
    out_ptr: *mut *mut u8,
    out_len: *mut usize,
    out_cb_status: *mut u32,
) -> u32 {
    if out_cb_status.is_null()
        || (op == STUB_TOKEN_CACHE_OP_GET && (out_ptr.is_null() || out_len.is_null()))
    {
        return SF_CORE_TOKEN_CACHE_STATUS_INVALID_ARG;
    }
    // SAFETY: the caller upholds the byte-slice contract for `key` and `val`.
    let key = match unsafe { copy_bytes(key, key_len) } {
        Ok(key) => key,
        Err(status) => return status,
    };
    let val = match unsafe { copy_bytes(val, val_len) } {
        Ok(val) => val,
        Err(status) => return status,
    };
    let Some(callbacks) = current_callbacks() else {
        return SF_CORE_TOKEN_CACHE_STATUS_INVALID_ARG;
    };
    let joined = std::thread::spawn(move || run_op(&callbacks, op, &key, &val)).join();
    match joined {
        Ok(Ok((status, token))) => {
            write_status(out_cb_status, status);
            if op == STUB_TOKEN_CACHE_OP_GET {
                write_token(&token, out_ptr, out_len);
            }
            SF_CORE_TOKEN_CACHE_STATUS_OK
        }
        Ok(Err(status)) => status,
        Err(_) => SF_CORE_TOKEN_CACHE_STATUS_ERROR,
    }
}

/// # Safety
///
/// `key` and `val` are null or address `key_len` and `val_len` readable bytes
/// until this call returns. `out_ok_count` and `out_err_count` are writable.
/// `op` is `1` (get), `2` (save), or `3` (remove).
#[allow(clippy::too_many_arguments)]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sf_stub_token_cache_invoke_concurrent(
    thread_count: u32,
    op: u32,
    key: *const u8,
    key_len: usize,
    val: *const u8,
    val_len: usize,
    out_ok_count: *mut u32,
    out_err_count: *mut u32,
) -> u32 {
    if out_ok_count.is_null()
        || out_err_count.is_null()
        || thread_count > MAX_CONCURRENT_TOKEN_CACHE_THREADS
    {
        return SF_CORE_TOKEN_CACHE_STATUS_INVALID_ARG;
    }
    // SAFETY: the caller upholds the byte-slice contract for `key` and `val`.
    let key = match unsafe { copy_bytes(key, key_len) } {
        Ok(key) => key,
        Err(status) => return status,
    };
    let val = match unsafe { copy_bytes(val, val_len) } {
        Ok(val) => val,
        Err(status) => return status,
    };
    let Some(callbacks) = current_callbacks() else {
        return SF_CORE_TOKEN_CACHE_STATUS_INVALID_ARG;
    };
    if !matches!(
        op,
        STUB_TOKEN_CACHE_OP_GET | STUB_TOKEN_CACHE_OP_SAVE | STUB_TOKEN_CACHE_OP_REMOVE
    ) {
        return SF_CORE_TOKEN_CACHE_STATUS_INVALID_ARG;
    }
    let mut handles = Vec::new();
    for _ in 0..thread_count {
        let callbacks = Arc::clone(&callbacks);
        let key = key.clone();
        let val = val.clone();
        match std::thread::Builder::new().spawn(move || run_op(&callbacks, op, &key, &val)) {
            Ok(handle) => handles.push(handle),
            Err(_) => break,
        }
    }
    let mut ok_count = 0u32;
    let mut err_count = thread_count - handles.len() as u32;
    for handle in handles {
        match handle.join() {
            Ok(Ok((SF_CORE_TOKEN_CACHE_STATUS_OK, _))) => ok_count += 1,
            Ok(_) => err_count += 1,
            Err(_) => err_count += 1,
        }
    }
    // SAFETY: `out_ok_count` and `out_err_count` are non-null and writable.
    unsafe {
        *out_ok_count = ok_count;
        *out_err_count = err_count;
    }
    SF_CORE_TOKEN_CACHE_STATUS_OK
}

#[cfg(test)]
mod token_cache_stub_tests {
    use super::*;
    use std::collections::HashMap;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{LazyLock, Mutex};
    use std::thread::ThreadId;

    static TEST_LOCK: Mutex<()> = Mutex::new(());

    struct TrackedAlloc {
        cap: usize,
        alloc_len: usize,
        probe_addr: usize,
    }

    struct Probe {
        values: Mutex<HashMap<Vec<u8>, Vec<u8>>>,
        frees: AtomicUsize,
        releases: AtomicUsize,
        gets: AtomicUsize,
        saves: AtomicUsize,
        removes: AtomicUsize,
        forced_remove: AtomicUsize,
        oversized: AtomicUsize,
        null_positive_len: AtomicUsize,
        thread_ids: Mutex<Vec<ThreadId>>,
    }

    static TRACKED: LazyLock<Mutex<HashMap<usize, TrackedAlloc>>> =
        LazyLock::new(|| Mutex::new(HashMap::new()));

    impl Probe {
        fn new() -> Self {
            Self {
                values: Mutex::new(HashMap::new()),
                frees: AtomicUsize::new(0),
                releases: AtomicUsize::new(0),
                gets: AtomicUsize::new(0),
                saves: AtomicUsize::new(0),
                removes: AtomicUsize::new(0),
                forced_remove: AtomicUsize::new(SF_CORE_TOKEN_CACHE_STATUS_OK as usize),
                oversized: AtomicUsize::new(0),
                null_positive_len: AtomicUsize::new(0),
                thread_ids: Mutex::new(Vec::new()),
            }
        }

        fn callbacks(&self) -> SfCoreTokenCacheCallbacks {
            SfCoreTokenCacheCallbacks {
                user_data: std::ptr::from_ref(self).cast::<c_void>().cast_mut(),
                get: Some(test_get),
                save: Some(test_save),
                remove: Some(test_remove),
                free: Some(test_free),
                release: Some(test_release),
            }
        }
    }

    unsafe fn probe_ref(user_data: *mut c_void) -> &'static Probe {
        // SAFETY: `user_data` is the Probe pointer registered with this callback set.
        unsafe { &*user_data.cast::<Probe>() }
    }

    unsafe fn bytes(ptr: *const u8, len: usize) -> Vec<u8> {
        if ptr.is_null() || len == 0 {
            return Vec::new();
        }
        // SAFETY: the stub passes `len` initialized bytes at `ptr` for this call.
        unsafe { std::slice::from_raw_parts(ptr, len) }.to_vec()
    }

    extern "C-unwind" fn test_free(ptr: *mut u8, _len: usize) {
        if ptr.is_null() {
            return;
        }
        let Some(tracked) = TRACKED
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .remove(&(ptr as usize))
        else {
            return;
        };
        // SAFETY: `probe_addr` is the Probe stored by `leak` and the test keeps it alive.
        let probe = unsafe { &*(tracked.probe_addr as *const Probe) };
        probe.frees.fetch_add(1, Ordering::SeqCst);
        // SAFETY: `ptr` was allocated by `leak` with this length and capacity.
        unsafe {
            drop(Vec::from_raw_parts(ptr, tracked.alloc_len, tracked.cap));
        }
    }

    fn leak(probe: &Probe, bytes: &[u8]) -> *mut u8 {
        let mut data = bytes.to_vec();
        let alloc_len = data.len();
        let cap = data.capacity();
        let ptr = data.as_mut_ptr();
        std::mem::forget(data);
        TRACKED
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(
                ptr as usize,
                TrackedAlloc {
                    cap,
                    alloc_len,
                    probe_addr: std::ptr::from_ref(probe) as usize,
                },
            );
        ptr
    }

    extern "C-unwind" fn test_release(user_data: *mut c_void) {
        // SAFETY: `user_data` is the Probe pointer this callback set was registered with.
        unsafe { probe_ref(user_data) }
            .releases
            .fetch_add(1, Ordering::SeqCst);
    }

    extern "C-unwind" fn test_get(
        user_data: *mut c_void,
        key: *const u8,
        key_len: usize,
        out_ptr: *mut *mut u8,
        out_len: *mut usize,
    ) -> u32 {
        // SAFETY: `user_data` is the Probe pointer this callback set was registered with.
        let probe = unsafe { probe_ref(user_data) };
        probe.gets.fetch_add(1, Ordering::SeqCst);
        probe
            .thread_ids
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .push(std::thread::current().id());
        if probe.oversized.load(Ordering::SeqCst) == 1 {
            let ptr = leak(probe, b"x");
            // SAFETY: `out_ptr` and `out_len` are writable for this callback.
            unsafe {
                *out_ptr = ptr;
                *out_len = MAX_CALLBACK_TOKEN_BYTES + 1;
            }
            return SF_CORE_TOKEN_CACHE_STATUS_OK;
        }
        if probe.null_positive_len.load(Ordering::SeqCst) == 1 {
            // SAFETY: `out_ptr` and `out_len` are writable for this callback.
            unsafe {
                *out_ptr = std::ptr::null_mut();
                *out_len = 8;
            }
            return SF_CORE_TOKEN_CACHE_STATUS_OK;
        }
        // SAFETY: `key` and `key_len` are the pair the stub passed into this callback.
        let key = unsafe { bytes(key, key_len) };
        let value = probe
            .values
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .get(&key)
            .cloned();
        match value {
            Some(value) => {
                let ptr = leak(probe, &value);
                // SAFETY: `out_ptr` and `out_len` are writable for this callback.
                unsafe {
                    *out_ptr = ptr;
                    *out_len = value.len();
                }
                SF_CORE_TOKEN_CACHE_STATUS_OK
            }
            None => {
                // SAFETY: `out_ptr` and `out_len` are writable for this callback.
                unsafe {
                    *out_ptr = std::ptr::null_mut();
                    *out_len = 0;
                }
                SF_CORE_TOKEN_CACHE_STATUS_NOT_FOUND
            }
        }
    }

    extern "C-unwind" fn test_save(
        user_data: *mut c_void,
        key: *const u8,
        key_len: usize,
        value: *const u8,
        value_len: usize,
    ) -> u32 {
        // SAFETY: `user_data` is the Probe pointer this callback set was registered with.
        let probe = unsafe { probe_ref(user_data) };
        probe.saves.fetch_add(1, Ordering::SeqCst);
        // SAFETY: `key`/`key_len` and `value`/`value_len` are the pairs the stub passed in.
        let key = unsafe { bytes(key, key_len) };
        let value = unsafe { bytes(value, value_len) };
        probe
            .values
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(key, value);
        SF_CORE_TOKEN_CACHE_STATUS_OK
    }

    extern "C-unwind" fn test_remove(
        user_data: *mut c_void,
        key: *const u8,
        key_len: usize,
    ) -> u32 {
        // SAFETY: `user_data` is the Probe pointer this callback set was registered with.
        let probe = unsafe { probe_ref(user_data) };
        probe.removes.fetch_add(1, Ordering::SeqCst);
        let forced = probe.forced_remove.load(Ordering::SeqCst) as u32;
        if forced != SF_CORE_TOKEN_CACHE_STATUS_OK {
            return forced;
        }
        probe
            .values
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            // SAFETY: `key` and `key_len` are the pair the stub passed into this callback.
            .remove(&unsafe { bytes(key, key_len) });
        SF_CORE_TOKEN_CACHE_STATUS_OK
    }

    struct Restore;

    impl Drop for Restore {
        fn drop(&mut self) {
            // SAFETY: default kind does not read the null callback pointer.
            unsafe {
                sf_core_token_cache_configure(SF_CORE_TOKEN_CACHE_KIND_DEFAULT, std::ptr::null())
            };
        }
    }

    fn install(probe: &Probe) {
        let callbacks = probe.callbacks();
        // SAFETY: `callbacks` stays live for this call. Its pointers stay valid until `release`.
        let status = unsafe {
            sf_core_token_cache_configure(
                SF_CORE_TOKEN_CACHE_KIND_CUSTOM,
                std::ptr::from_ref(&callbacks),
            )
        };
        assert_eq!(status, SF_CORE_TOKEN_CACHE_STATUS_OK);
    }

    #[test]
    fn callbacks_round_trip_release_and_reject_bad_registration() {
        let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let probe = Box::new(Probe::new());
        let _restore = Restore;
        // SAFETY: an unknown kind does not dereference the null callback pointer.
        let status = unsafe { sf_core_token_cache_configure(99, std::ptr::null()) };
        assert_eq!(status, SF_CORE_TOKEN_CACHE_STATUS_INVALID_ARG);
        assert_eq!(probe.releases.load(Ordering::SeqCst), 0);

        let mut out_status = 0u32;
        // SAFETY: no callbacks are installed; the key pointer is not read as a callback argument.
        let status = unsafe {
            sf_stub_token_cache_get(
                b"k".as_ptr(),
                1,
                &mut std::ptr::null_mut(),
                &mut 0,
                &mut out_status,
            )
        };
        assert_eq!(status, SF_CORE_TOKEN_CACHE_STATUS_INVALID_ARG);

        install(&probe);
        let key = "këy".as_bytes();
        let token = "tökën".as_bytes();
        // SAFETY: `key` and `token` are live byte slices. `out_status` is writable.
        let status = unsafe {
            sf_stub_token_cache_save(
                key.as_ptr(),
                key.len(),
                token.as_ptr(),
                token.len(),
                &mut out_status,
            )
        };
        assert_eq!(status, SF_CORE_TOKEN_CACHE_STATUS_OK);
        assert_eq!(out_status, SF_CORE_TOKEN_CACHE_STATUS_OK);
        assert_eq!(probe.saves.load(Ordering::SeqCst), 1);

        let mut out_ptr: *mut u8 = std::ptr::null_mut();
        let mut out_len = 0usize;
        // SAFETY: `key` is a live byte slice. The out pointers are writable.
        let status = unsafe {
            sf_stub_token_cache_get(
                key.as_ptr(),
                key.len(),
                &mut out_ptr,
                &mut out_len,
                &mut out_status,
            )
        };
        assert_eq!(status, SF_CORE_TOKEN_CACHE_STATUS_OK);
        assert_eq!(out_status, SF_CORE_TOKEN_CACHE_STATUS_OK);
        assert_eq!(out_len, token.len());
        // SAFETY: `out_ptr` and `out_len` are the pair just returned by the stub.
        let got = unsafe { std::slice::from_raw_parts(out_ptr, out_len) }.to_vec();
        assert_eq!(got, token);
        // SAFETY: `out_ptr` and `out_len` are the stub allocation from the get above.
        unsafe { sf_core_free_buffer(out_ptr, out_len) };
        assert_eq!(probe.frees.load(Ordering::SeqCst), 1);
        assert_eq!(probe.gets.load(Ordering::SeqCst), 1);

        probe.forced_remove.store(
            SF_CORE_TOKEN_CACHE_STATUS_NOT_FOUND as usize,
            Ordering::SeqCst,
        );
        // SAFETY: `key` is a live byte slice. `out_status` is writable.
        let status =
            unsafe { sf_stub_token_cache_remove(key.as_ptr(), key.len(), &mut out_status) };
        assert_eq!(status, SF_CORE_TOKEN_CACHE_STATUS_OK);
        assert_eq!(out_status, SF_CORE_TOKEN_CACHE_STATUS_NOT_FOUND);
        assert_eq!(probe.removes.load(Ordering::SeqCst), 1);
        assert_eq!(probe.releases.load(Ordering::SeqCst), 0);

        probe.oversized.store(1, Ordering::SeqCst);
        // SAFETY: `key` is a live byte slice. The out pointers are writable.
        let status = unsafe {
            sf_stub_token_cache_get(
                key.as_ptr(),
                key.len(),
                &mut out_ptr,
                &mut out_len,
                &mut out_status,
            )
        };
        assert_eq!(status, SF_CORE_TOKEN_CACHE_STATUS_OK);
        assert_eq!(out_status, SF_CORE_TOKEN_CACHE_STATUS_ERROR);
        assert!(out_ptr.is_null());
        assert_eq!(probe.frees.load(Ordering::SeqCst), 2);
        probe.oversized.store(0, Ordering::SeqCst);

        probe.null_positive_len.store(1, Ordering::SeqCst);
        // SAFETY: `key` is a live byte slice. The out pointers are writable.
        let status = unsafe {
            sf_stub_token_cache_get(
                key.as_ptr(),
                key.len(),
                &mut out_ptr,
                &mut out_len,
                &mut out_status,
            )
        };
        assert_eq!(status, SF_CORE_TOKEN_CACHE_STATUS_OK);
        assert_eq!(out_status, SF_CORE_TOKEN_CACHE_STATUS_ERROR);
        assert!(out_ptr.is_null());
        probe.null_positive_len.store(0, Ordering::SeqCst);

        let bad = [0xff];
        // SAFETY: `key` and `bad` are live byte slices. `out_status` is writable.
        let status = unsafe {
            sf_stub_token_cache_save(
                key.as_ptr(),
                key.len(),
                bad.as_ptr(),
                bad.len(),
                &mut out_status,
            )
        };
        assert_eq!(status, SF_CORE_TOKEN_CACHE_STATUS_OK);
        // SAFETY: `key` is a live byte slice. The out pointers are writable.
        let status = unsafe {
            sf_stub_token_cache_get(
                key.as_ptr(),
                key.len(),
                &mut out_ptr,
                &mut out_len,
                &mut out_status,
            )
        };
        assert_eq!(status, SF_CORE_TOKEN_CACHE_STATUS_OK);
        assert_eq!(out_status, SF_CORE_TOKEN_CACHE_STATUS_ERROR);
        assert!(out_ptr.is_null());
        assert_eq!(probe.frees.load(Ordering::SeqCst), 3);
    }

    #[test]
    fn foreign_thread_and_concurrent_invocations() {
        let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let probe = Box::new(Probe::new());
        let _restore = Restore;
        install(&probe);
        let key = b"key";
        let token = b"value";
        let mut out_status = 0u32;
        let mut out_ptr: *mut u8 = std::ptr::null_mut();
        let mut out_len = 0usize;
        let parent = std::thread::current().id();
        // SAFETY: the slices and out pointers are valid for this call.
        let status = unsafe {
            sf_stub_token_cache_invoke_on_foreign_thread(
                STUB_TOKEN_CACHE_OP_SAVE,
                key.as_ptr(),
                key.len(),
                token.as_ptr(),
                token.len(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                &mut out_status,
            )
        };
        assert_eq!(status, SF_CORE_TOKEN_CACHE_STATUS_OK);
        assert_eq!(out_status, SF_CORE_TOKEN_CACHE_STATUS_OK);
        // SAFETY: the slices and out pointers are valid for this call.
        let status = unsafe {
            sf_stub_token_cache_invoke_on_foreign_thread(
                STUB_TOKEN_CACHE_OP_GET,
                key.as_ptr(),
                key.len(),
                std::ptr::null(),
                0,
                &mut out_ptr,
                &mut out_len,
                &mut out_status,
            )
        };
        assert_eq!(status, SF_CORE_TOKEN_CACHE_STATUS_OK);
        assert_eq!(out_status, SF_CORE_TOKEN_CACHE_STATUS_OK);
        // SAFETY: `out_ptr` and `out_len` are the pair just returned.
        let got = unsafe { std::slice::from_raw_parts(out_ptr, out_len) }.to_vec();
        assert_eq!(got, token);
        // SAFETY: `out_ptr` and `out_len` are the stub allocation from the get above.
        unsafe { sf_core_free_buffer(out_ptr, out_len) };
        let ids = probe
            .thread_ids
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        assert_eq!(ids.len(), 1);
        assert_ne!(ids[0], parent);
        drop(ids);

        let mut ok_count = 0u32;
        let mut err_count = 99u32;
        // SAFETY: the slices and count pointers are valid for this call.
        let status = unsafe {
            sf_stub_token_cache_invoke_concurrent(
                4,
                STUB_TOKEN_CACHE_OP_GET,
                key.as_ptr(),
                key.len(),
                std::ptr::null(),
                0,
                &mut ok_count,
                &mut err_count,
            )
        };
        assert_eq!(status, SF_CORE_TOKEN_CACHE_STATUS_OK);
        assert_eq!(ok_count, 4);
        assert_eq!(err_count, 0);
        assert_eq!(probe.gets.load(Ordering::SeqCst), 5);
        assert_eq!(probe.frees.load(Ordering::SeqCst), 5);
        assert_eq!(probe.releases.load(Ordering::SeqCst), 0);
    }
}
