use std::ffi::c_void;
#[cfg(any(test, feature = "protobuf"))]
use std::panic::AssertUnwindSafe;
#[cfg(any(test, feature = "protobuf"))]
use std::sync::Arc;

#[cfg(any(test, feature = "protobuf"))]
use super::{BackendCallError, BackendTokenCache, TokenCacheBackend};

#[cfg(all(not(windows), any(test, feature = "protobuf")))]
use super::FileTokenCache;

pub const SF_CORE_TOKEN_CACHE_KIND_DEFAULT: u32 = 0;
pub const SF_CORE_TOKEN_CACHE_KIND_FILE: u32 = 1;
pub const SF_CORE_TOKEN_CACHE_KIND_CUSTOM: u32 = 2;

pub const SF_CORE_TOKEN_CACHE_STATUS_OK: u32 = 0;
pub const SF_CORE_TOKEN_CACHE_STATUS_NOT_FOUND: u32 = 1;
pub const SF_CORE_TOKEN_CACHE_STATUS_ERROR: u32 = 2;
pub const SF_CORE_TOKEN_CACHE_STATUS_INVALID_ARG: u32 = 3;

pub type SfCoreTokenCacheGet =
    unsafe extern "C-unwind" fn(*mut c_void, *const u8, usize, *mut *mut u8, *mut usize) -> u32;

pub type SfCoreTokenCacheSave =
    unsafe extern "C-unwind" fn(*mut c_void, *const u8, usize, *const u8, usize) -> u32;

pub type SfCoreTokenCacheRemove = unsafe extern "C-unwind" fn(*mut c_void, *const u8, usize) -> u32;

pub type SfCoreTokenCacheFree = unsafe extern "C-unwind" fn(*mut u8, usize);

pub type SfCoreTokenCacheRelease = unsafe extern "C-unwind" fn(*mut c_void);

#[cfg(any(test, feature = "protobuf"))]
const MAX_CALLBACK_TOKEN_BYTES: usize = 1024 * 1024;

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
    assert!(size_of::<Option<SfCoreTokenCacheGet>>() == size_of::<usize>());
    assert!(size_of::<Option<SfCoreTokenCacheRelease>>() == size_of::<usize>());
};

#[cfg(any(test, feature = "protobuf"))]
#[derive(Copy, Clone)]
struct CallbackUserData(*mut c_void);

#[cfg(any(test, feature = "protobuf"))]
// SAFETY: the host that registers `user_data` guarantees it can move to any
// thread that invokes the callbacks, and that it stays valid until `release`
// returns, or for the rest of the process when there is no `release`. Rust
// never dereferences it.
unsafe impl Send for CallbackUserData {}

#[cfg(any(test, feature = "protobuf"))]
// SAFETY: the host guarantees concurrent callback calls on this pointer are
// safe. Rust never dereferences it.
unsafe impl Sync for CallbackUserData {}

#[cfg(any(test, feature = "protobuf"))]
struct CallbackOwner {
    user_data: CallbackUserData,
    get: SfCoreTokenCacheGet,
    save: SfCoreTokenCacheSave,
    remove: SfCoreTokenCacheRemove,
    free: SfCoreTokenCacheFree,
    release: Option<SfCoreTokenCacheRelease>,
}

#[cfg(any(test, feature = "protobuf"))]
impl CallbackOwner {
    fn from_validated(callbacks: ValidatedCallbacks) -> Self {
        Self {
            user_data: CallbackUserData(callbacks.user_data),
            get: callbacks.get,
            save: callbacks.save,
            remove: callbacks.remove,
            free: callbacks.free,
            release: callbacks.release,
        }
    }

    fn invoke_read(&self, key: &str) -> Result<Option<String>, BackendCallError> {
        let mut returned = ReturnedBuffer {
            ptr: std::ptr::null_mut(),
            len: 0,
            free: self.free,
        };
        // SAFETY: `get` is the host function registered for this cache. `key`
        // is borrowed only for this call. `returned` stays live across the
        // call, and its fields are the writable out-parameters. Its `Drop`
        // frees any buffer `get` wrote, including when `get` unwinds.
        let status = unsafe {
            (self.get)(
                self.user_data.0,
                key.as_ptr(),
                key.len(),
                &mut returned.ptr,
                &mut returned.len,
            )
        };
        match status {
            SF_CORE_TOKEN_CACHE_STATUS_OK => decode_ok_buffer(returned),
            SF_CORE_TOKEN_CACHE_STATUS_NOT_FOUND => Ok(None),
            status => Err(BackendCallError::new(format!("Status{status}"))),
        }
    }

    fn invoke_write(&self, key: &str, token: &str) -> Result<(), BackendCallError> {
        // SAFETY: `save` is the host function registered for this cache. `key`
        // and `token` are borrowed only for this call.
        let status = unsafe {
            (self.save)(
                self.user_data.0,
                key.as_ptr(),
                key.len(),
                token.as_ptr(),
                token.len(),
            )
        };
        if status == SF_CORE_TOKEN_CACHE_STATUS_OK {
            Ok(())
        } else {
            Err(BackendCallError::new(format!("Status{status}")))
        }
    }

    fn invoke_remove(&self, key: &str) -> Result<(), BackendCallError> {
        // SAFETY: `remove` is the host function registered for this cache.
        // `key` is borrowed only for this call.
        let status = unsafe { (self.remove)(self.user_data.0, key.as_ptr(), key.len()) };
        if status == SF_CORE_TOKEN_CACHE_STATUS_OK || status == SF_CORE_TOKEN_CACHE_STATUS_NOT_FOUND
        {
            Ok(())
        } else {
            Err(BackendCallError::new(format!("Status{status}")))
        }
    }
}

#[cfg(any(test, feature = "protobuf"))]
fn decode_ok_buffer(returned: ReturnedBuffer) -> Result<Option<String>, BackendCallError> {
    if returned.ptr.is_null() {
        if returned.len > 0 {
            return Err(BackendCallError::new("InvalidOutput"));
        }
        return Ok(None);
    }
    if returned.len == 0 {
        return Ok(None);
    }
    if returned.len > MAX_CALLBACK_TOKEN_BYTES {
        return Err(BackendCallError::new("Oversized"));
    }
    // SAFETY: the callback returned OK, `len` is within
    // `MAX_CALLBACK_TOKEN_BYTES` (and therefore `isize::MAX`), and `ptr`
    // addresses that many initialized bytes. The copy finishes before `free`
    // runs.
    let bytes = unsafe { std::slice::from_raw_parts(returned.ptr, returned.len) }.to_vec();
    drop(returned);
    String::from_utf8(bytes)
        .map(Some)
        .map_err(|_| BackendCallError::new("InvalidUtf8"))
}

#[cfg(any(test, feature = "protobuf"))]
impl TokenCacheBackend for CallbackOwner {
    fn read(&self, key: &str) -> Result<Option<String>, BackendCallError> {
        contain_callback(|| self.invoke_read(key))
    }

    fn write(&self, key: &str, token: &str) -> Result<(), BackendCallError> {
        contain_callback(|| self.invoke_write(key, token))
    }

    fn remove(&self, key: &str) -> Result<(), BackendCallError> {
        contain_callback(|| self.invoke_remove(key))
    }
}

#[cfg(any(test, feature = "protobuf"))]
impl Drop for CallbackOwner {
    fn drop(&mut self) {
        let Some(release) = self.release else {
            return;
        };
        let user_data = self.user_data;
        if std::panic::catch_unwind(AssertUnwindSafe(|| {
            // SAFETY: `release` is the host function paired with `user_data`.
            // The host keeps that pointer valid until `release` returns. This
            // runs only after every callback that held this owner has returned.
            unsafe { release(user_data.0) }
        }))
        .is_err()
        {
            tracing::warn!("token cache callback release panicked");
        }
    }
}

#[cfg(any(test, feature = "protobuf"))]
struct ReturnedBuffer {
    ptr: *mut u8,
    len: usize,
    free: SfCoreTokenCacheFree,
}

#[cfg(any(test, feature = "protobuf"))]
impl Drop for ReturnedBuffer {
    fn drop(&mut self) {
        if self.ptr.is_null() {
            return;
        }
        let ptr = self.ptr;
        let len = self.len;
        let free = self.free;
        if std::panic::catch_unwind(AssertUnwindSafe(|| {
            // SAFETY: `ptr` and `len` are the pair the get callback wrote, and
            // `free` is the host function registered with them. This runs once.
            unsafe { free(ptr, len) }
        }))
        .is_err()
        {
            tracing::warn!("token cache callback free panicked");
        }
    }
}

#[cfg(any(test, feature = "protobuf"))]
fn contain_callback<T>(
    call: impl FnOnce() -> Result<T, BackendCallError>,
) -> Result<T, BackendCallError> {
    match std::panic::catch_unwind(AssertUnwindSafe(call)) {
        Ok(result) => result,
        Err(_) => {
            tracing::warn!("token cache callback panicked");
            Err(BackendCallError::new("Panic"))
        }
    }
}

#[cfg(any(test, feature = "protobuf"))]
#[derive(Copy, Clone)]
struct ValidatedCallbacks {
    user_data: *mut c_void,
    get: SfCoreTokenCacheGet,
    save: SfCoreTokenCacheSave,
    remove: SfCoreTokenCacheRemove,
    free: SfCoreTokenCacheFree,
    release: Option<SfCoreTokenCacheRelease>,
}

#[cfg(any(test, feature = "protobuf"))]
#[derive(Copy, Clone)]
enum ConfiguredCache {
    Default,
    #[cfg(not(windows))]
    File,
    Custom(ValidatedCallbacks),
}

#[cfg(any(test, feature = "protobuf"))]
fn validate_configure(
    kind: u32,
    callbacks: Option<&SfCoreTokenCacheCallbacks>,
) -> Result<ConfiguredCache, u32> {
    match kind {
        SF_CORE_TOKEN_CACHE_KIND_DEFAULT => Ok(ConfiguredCache::Default),
        SF_CORE_TOKEN_CACHE_KIND_FILE => {
            #[cfg(windows)]
            {
                tracing::debug!("rejected file token cache on Windows");
                Err(SF_CORE_TOKEN_CACHE_STATUS_INVALID_ARG)
            }
            #[cfg(not(windows))]
            {
                let _ = callbacks;
                Ok(ConfiguredCache::File)
            }
        }
        SF_CORE_TOKEN_CACHE_KIND_CUSTOM => {
            let Some(callbacks) = callbacks else {
                return Err(SF_CORE_TOKEN_CACHE_STATUS_INVALID_ARG);
            };
            let (Some(get), Some(save), Some(remove), Some(free)) = (
                callbacks.get,
                callbacks.save,
                callbacks.remove,
                callbacks.free,
            ) else {
                return Err(SF_CORE_TOKEN_CACHE_STATUS_INVALID_ARG);
            };
            Ok(ConfiguredCache::Custom(ValidatedCallbacks {
                user_data: callbacks.user_data,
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

#[cfg(any(test, feature = "protobuf"))]
fn build_cache(
    configured: ConfiguredCache,
    dispatch: &tracing::dispatcher::Dispatch,
) -> Result<Option<Arc<dyn super::TokenCache>>, u32> {
    match configured {
        ConfiguredCache::Default => Ok(None),
        #[cfg(not(windows))]
        ConfiguredCache::File => match FileTokenCache::new() {
            Ok(cache) => Ok(Some(Arc::new(cache))),
            Err(_) => {
                tracing::debug!("file token cache init failed");
                Err(SF_CORE_TOKEN_CACHE_STATUS_ERROR)
            }
        },
        ConfiguredCache::Custom(callbacks) => Ok(Some(Arc::new(BackendTokenCache::new(
            CallbackOwner::from_validated(callbacks),
            dispatch.clone(),
        )))),
    }
}

#[cfg(feature = "protobuf")]
enum ConfigureOutcome {
    Installed(Option<Arc<dyn super::TokenCache>>),
    Rejected(u32),
}

#[cfg(feature = "protobuf")]
fn install_configured_cache(
    configured: ConfiguredCache,
    state: &crate::protobuf::c_api::CApiState,
) -> Result<Option<Arc<dyn super::TokenCache>>, u32> {
    let cache = build_cache(configured, &tracing::dispatcher::get_default(|d| d.clone()))?;
    Ok(state.swap_token_cache(cache))
}

#[cfg(feature = "protobuf")]
fn finish_installed_cache(kind: u32, previous: Option<Arc<dyn super::TokenCache>>) {
    let cleanup_panicked = std::panic::catch_unwind(AssertUnwindSafe(|| {
        drop(previous);
        tracing::debug!(
            kind,
            status = SF_CORE_TOKEN_CACHE_STATUS_OK,
            "token cache configure finished"
        );
    }))
    .is_err();
    if cleanup_panicked {
        drop(std::panic::catch_unwind(AssertUnwindSafe(|| {
            tracing::warn!("token cache configure cleanup panicked");
        })));
    }
}

/// # Safety
///
/// When `kind` is custom and `callbacks` is non-null, `callbacks` must point
/// to a [`SfCoreTokenCacheCallbacks`] that stays valid for the returned
/// reference.
#[cfg(feature = "protobuf")]
unsafe fn view_callbacks<'a>(
    kind: u32,
    callbacks: *const SfCoreTokenCacheCallbacks,
) -> Option<&'a SfCoreTokenCacheCallbacks> {
    if kind == SF_CORE_TOKEN_CACHE_KIND_CUSTOM && !callbacks.is_null() {
        // SAFETY: the caller upholds the safety contract on `callbacks`.
        Some(unsafe { &*callbacks })
    } else {
        None
    }
}

/// Selects the process token cache.
///
/// Kind `0` clears the override so the next read uses `KeyringTokenCache`.
/// Kind `1` installs `FileTokenCache` on macOS and Linux. Kind `2` installs
/// host callbacks. Those callbacks run on the thread that calls them, which
/// for login is the sf_core blocking thread, and they have no timeout. A Rust
/// panic inside a callback is caught and reported as a cache error. A host
/// exception must not unwind across the FFI boundary.
///
/// # Safety
///
/// When `kind` is [`SF_CORE_TOKEN_CACHE_KIND_CUSTOM`] and `callbacks` is
/// non-null, `callbacks` must point to a [`SfCoreTokenCacheCallbacks`] that
/// stays valid for this call. The function pointers and `user_data` are copied
/// before return. `get`, `save`, `remove`, and `free` must be non-null.
/// `user_data` must be safe to use from any thread that later invokes the
/// callbacks. The function pointers and `user_data` must stay valid until
/// `release` returns. When `release` is null, sf_core never signals that it
/// has stopped using them, so they must stay valid for the rest of the
/// process.
///
/// Whenever `get` leaves a non-null pointer in its buffer out-parameter, on
/// any return status or when it unwinds, that pointer and the length in
/// its length out-parameter must already form a pair that `free` accepts.
/// sf_core passes both to `free` exactly once.
///
/// A return other than [`SF_CORE_TOKEN_CACHE_STATUS_OK`] does not call
/// `release` and does not take ownership of `user_data`. The caller still owns
/// that pointer and every resource it names. [`SF_CORE_TOKEN_CACHE_STATUS_INVALID_ARG`]
/// means the kind is unknown, the callback struct is null, a required function
/// pointer is null, or kind is file on Windows.
/// [`SF_CORE_TOKEN_CACHE_STATUS_ERROR`] means the core is not initialized, the
/// file cache could not be created, or this function panicked before the new
/// cache was installed. After that install, this function returns
/// [`SF_CORE_TOKEN_CACHE_STATUS_OK`] even if dropping the previous cache or
/// writing the completion log panics. Other kinds do not read `callbacks`.
#[cfg(feature = "protobuf")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sf_core_token_cache_configure(
    kind: u32,
    callbacks: *const SfCoreTokenCacheCallbacks,
) -> u32 {
    let outcome = std::panic::catch_unwind(AssertUnwindSafe(|| {
        // SAFETY: for a custom kind the caller keeps a non-null `callbacks`
        // struct alive for this call. Other kinds do not dereference it.
        let viewed = unsafe { view_callbacks(kind, callbacks) };
        match validate_configure(kind, viewed) {
            Ok(configured) => match crate::protobuf::c_api::with_core_state(|state| {
                install_configured_cache(configured, state)
            }) {
                Some(Ok(previous)) => ConfigureOutcome::Installed(previous),
                Some(Err(status)) => ConfigureOutcome::Rejected(status),
                None => ConfigureOutcome::Rejected(SF_CORE_TOKEN_CACHE_STATUS_ERROR),
            },
            Err(status) => ConfigureOutcome::Rejected(status),
        }
    }));
    match outcome {
        Ok(ConfigureOutcome::Installed(previous)) => {
            finish_installed_cache(kind, previous);
            SF_CORE_TOKEN_CACHE_STATUS_OK
        }
        Ok(ConfigureOutcome::Rejected(status)) => {
            drop(std::panic::catch_unwind(AssertUnwindSafe(|| {
                tracing::debug!(kind, status, "token cache configure finished");
            })));
            status
        }
        Err(_) => SF_CORE_TOKEN_CACHE_STATUS_ERROR,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::token_cache::{CacheKey, TokenCache, TokenCacheError, TokenType, build_cache_key};
    use std::collections::HashMap;
    use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};
    use std::sync::{LazyLock, Mutex, mpsc};

    use crate::utils::sync::MutexRecoverExt;

    #[derive(Clone)]
    enum ProbeMode {
        Map,
        Script {
            status: u32,
            body: Vec<u8>,
            null_body: bool,
        },
        Block,
        Reenter,
        Oversized,
        NullPositiveLen,
        Panic,
        PanicAfterBuffer,
    }

    struct TrackedAlloc {
        probe_addr: usize,
        cap: usize,
        alloc_len: usize,
    }

    static TRACKED_ALLOCS: LazyLock<Mutex<HashMap<usize, TrackedAlloc>>> =
        LazyLock::new(|| Mutex::new(HashMap::new()));

    struct Probe {
        mode: Mutex<ProbeMode>,
        values: Mutex<HashMap<String, String>>,
        last_get_key: Mutex<Vec<u8>>,
        last_save_key: Mutex<Vec<u8>>,
        last_save_val: Mutex<Vec<u8>>,
        last_remove_key: Mutex<Vec<u8>>,
        gets: AtomicUsize,
        saves: AtomicUsize,
        removes: AtomicUsize,
        frees: AtomicUsize,
        releases: AtomicUsize,
        forced_save_status: AtomicU32,
        forced_remove_status: AtomicU32,
        entered_tx: Mutex<Option<mpsc::Sender<()>>>,
        proceed_rx: Mutex<Option<mpsc::Receiver<()>>>,
        cache_addr: AtomicUsize,
        configure_status: AtomicU32,
        releases_during_callback: AtomicUsize,
        reenter_on_release: AtomicBool,
        release_configure_status: AtomicU32,
        panic_on_release: AtomicBool,
    }

    impl Probe {
        fn new(mode: ProbeMode) -> Self {
            Self {
                mode: Mutex::new(mode),
                values: Mutex::new(HashMap::new()),
                last_get_key: Mutex::new(Vec::new()),
                last_save_key: Mutex::new(Vec::new()),
                last_save_val: Mutex::new(Vec::new()),
                last_remove_key: Mutex::new(Vec::new()),
                gets: AtomicUsize::new(0),
                saves: AtomicUsize::new(0),
                removes: AtomicUsize::new(0),
                frees: AtomicUsize::new(0),
                releases: AtomicUsize::new(0),
                forced_save_status: AtomicU32::new(SF_CORE_TOKEN_CACHE_STATUS_OK),
                forced_remove_status: AtomicU32::new(SF_CORE_TOKEN_CACHE_STATUS_OK),
                entered_tx: Mutex::new(None),
                proceed_rx: Mutex::new(None),
                cache_addr: AtomicUsize::new(0),
                configure_status: AtomicU32::new(SF_CORE_TOKEN_CACHE_STATUS_ERROR),
                releases_during_callback: AtomicUsize::new(0),
                reenter_on_release: AtomicBool::new(false),
                release_configure_status: AtomicU32::new(SF_CORE_TOKEN_CACHE_STATUS_ERROR),
                panic_on_release: AtomicBool::new(false),
            }
        }

        fn callbacks(&self) -> SfCoreTokenCacheCallbacks {
            SfCoreTokenCacheCallbacks {
                user_data: std::ptr::from_ref(self).cast::<c_void>().cast_mut(),
                get: Some(probe_get),
                save: Some(probe_save),
                remove: Some(probe_remove),
                free: Some(probe_free),
                release: Some(probe_release),
            }
        }
    }

    struct Harness {
        slot: Mutex<Option<Arc<dyn TokenCache>>>,
        dispatch: tracing::dispatcher::Dispatch,
    }

    impl Harness {
        fn new() -> Self {
            Self {
                slot: Mutex::new(None),
                dispatch: tracing::dispatcher::Dispatch::new(tracing_subscriber::registry()),
            }
        }

        fn configure(&self, kind: u32, callbacks: Option<&SfCoreTokenCacheCallbacks>) -> u32 {
            let configured = match validate_configure(kind, callbacks) {
                Ok(configured) => configured,
                Err(status) => return status,
            };
            let next = match build_cache(configured, &self.dispatch) {
                Ok(next) => next,
                Err(status) => return status,
            };
            let previous = {
                let mut guard = self.slot.lock_recover();
                std::mem::replace(&mut *guard, next)
            };
            drop(previous);
            SF_CORE_TOKEN_CACHE_STATUS_OK
        }

        fn with_cache<T>(&self, op: impl FnOnce(&dyn TokenCache) -> T) -> Option<T> {
            let cache = self.slot.lock_recover().clone()?;
            Some(op(cache.as_ref()))
        }
    }

    struct Unblock(Option<mpsc::Sender<()>>);

    impl Drop for Unblock {
        fn drop(&mut self) {
            if let Some(tx) = self.0.take() {
                let _ = tx.send(());
            }
        }
    }

    fn error_text(error: &TokenCacheError) -> String {
        format!("{error:?}{error}")
    }

    unsafe fn read_bytes(ptr: *const u8, len: usize) -> Vec<u8> {
        if ptr.is_null() || len == 0 {
            return Vec::new();
        }
        // SAFETY: the caller guarantees `ptr` addresses `len` initialized bytes
        // for this call, and `len` fits in `isize`.
        unsafe { std::slice::from_raw_parts(ptr, len) }.to_vec()
    }

    unsafe fn write_out(out_ptr: *mut *mut u8, out_len: *mut usize, ptr: *mut u8, len: usize) {
        // SAFETY: `out_ptr` and `out_len` are writable for this callback call.
        unsafe {
            *out_ptr = ptr;
            *out_len = len;
        }
    }

    fn leak_bytes(probe: &Probe, bytes: &[u8]) -> (*mut u8, usize) {
        let mut data = if bytes.is_empty() {
            vec![0u8]
        } else {
            bytes.to_vec()
        };
        let alloc_len = data.len();
        let cap = data.capacity();
        let ptr = data.as_mut_ptr();
        std::mem::forget(data);
        TRACKED_ALLOCS.lock_recover().insert(
            ptr as usize,
            TrackedAlloc {
                probe_addr: std::ptr::from_ref(probe) as usize,
                cap,
                alloc_len,
            },
        );
        (ptr, bytes.len())
    }

    unsafe fn probe_ref(user_data: *mut c_void) -> &'static Probe {
        // SAFETY: `user_data` is the Probe pointer copied into the callback set.
        // The test keeps that Probe alive until `release` has returned.
        unsafe { &*user_data.cast::<Probe>() }
    }

    extern "C-unwind" fn probe_free(ptr: *mut u8, _len: usize) {
        if ptr.is_null() {
            return;
        }
        let tracked = TRACKED_ALLOCS.lock_recover().remove(&(ptr as usize));
        let Some(tracked) = tracked else {
            return;
        };
        // SAFETY: `probe_addr` is the Probe stored by `leak_bytes` and the test
        // keeps it alive until the callback set is released.
        let probe = unsafe { &*(tracked.probe_addr as *const Probe) };
        probe.frees.fetch_add(1, Ordering::SeqCst);
        // SAFETY: `ptr` was allocated by `leak_bytes` with this length and
        // capacity. Reconstruction uses the stored length. This runs once.
        unsafe {
            drop(Vec::from_raw_parts(ptr, tracked.alloc_len, tracked.cap));
        }
    }

    extern "C-unwind" fn probe_release(user_data: *mut c_void) {
        // SAFETY: `user_data` is the Probe pointer this callback set was registered with.
        let probe = unsafe { probe_ref(user_data) };
        if probe.reenter_on_release.load(Ordering::SeqCst) {
            let addr = probe.cache_addr.load(Ordering::SeqCst);
            if addr != 0 {
                // SAFETY: the test stored the address of a live Harness before
                // the callback set that drops here was registered.
                let cache = unsafe { &*(addr as *const Harness) };
                let status = cache.configure(SF_CORE_TOKEN_CACHE_KIND_DEFAULT, None);
                probe
                    .release_configure_status
                    .store(status, Ordering::SeqCst);
            }
        }
        probe.releases.fetch_add(1, Ordering::SeqCst);
        if probe.panic_on_release.load(Ordering::SeqCst) {
            panic!("token cache release");
        }
    }

    extern "C-unwind" fn probe_get(
        user_data: *mut c_void,
        key: *const u8,
        key_len: usize,
        out_ptr: *mut *mut u8,
        out_len: *mut usize,
    ) -> u32 {
        // SAFETY: `user_data` is the Probe pointer this callback set was registered with.
        let probe = unsafe { probe_ref(user_data) };
        // SAFETY: `key` and `key_len` are the pair the cache passed into this callback.
        let key_bytes = unsafe { read_bytes(key, key_len) };
        *probe.last_get_key.lock_recover() = key_bytes.clone();
        probe.gets.fetch_add(1, Ordering::SeqCst);
        let mode = probe.mode.lock_recover().clone();
        match mode {
            ProbeMode::Map => {
                let key = String::from_utf8_lossy(&key_bytes).into_owned();
                let value = probe.values.lock_recover().get(&key).cloned();
                match value {
                    Some(value) => {
                        let (ptr, len) = leak_bytes(probe, value.as_bytes());
                        // SAFETY: `out_ptr` and `out_len` are writable for this callback.
                        unsafe { write_out(out_ptr, out_len, ptr, len) };
                        SF_CORE_TOKEN_CACHE_STATUS_OK
                    }
                    None => {
                        // SAFETY: `out_ptr` and `out_len` are writable for this callback.
                        unsafe { write_out(out_ptr, out_len, std::ptr::null_mut(), 0) };
                        SF_CORE_TOKEN_CACHE_STATUS_NOT_FOUND
                    }
                }
            }
            ProbeMode::Script {
                status,
                body,
                null_body,
            } => {
                if null_body {
                    // SAFETY: `out_ptr` and `out_len` are writable for this callback.
                    unsafe { write_out(out_ptr, out_len, std::ptr::null_mut(), 0) };
                } else {
                    let (ptr, len) = leak_bytes(probe, &body);
                    // SAFETY: `out_ptr` and `out_len` are writable for this callback.
                    unsafe { write_out(out_ptr, out_len, ptr, len) };
                }
                status
            }
            ProbeMode::Block => {
                if let Some(tx) = probe.entered_tx.lock_recover().take() {
                    let _ = tx.send(());
                }
                let proceed = probe.proceed_rx.lock_recover().take();
                if let Some(proceed) = proceed {
                    let _ = proceed.recv();
                }
                // SAFETY: `out_ptr` and `out_len` are writable for this callback.
                unsafe { write_out(out_ptr, out_len, std::ptr::null_mut(), 0) };
                SF_CORE_TOKEN_CACHE_STATUS_NOT_FOUND
            }
            ProbeMode::Reenter => {
                let addr = probe.cache_addr.load(Ordering::SeqCst);
                // SAFETY: the test stored the address of a live Harness before
                // this callback runs.
                let cache = unsafe { &*(addr as *const Harness) };
                let status = cache.configure(SF_CORE_TOKEN_CACHE_KIND_DEFAULT, None);
                probe.configure_status.store(status, Ordering::SeqCst);
                probe
                    .releases_during_callback
                    .store(probe.releases.load(Ordering::SeqCst), Ordering::SeqCst);
                // SAFETY: `out_ptr` and `out_len` are writable for this callback.
                unsafe { write_out(out_ptr, out_len, std::ptr::null_mut(), 0) };
                SF_CORE_TOKEN_CACHE_STATUS_NOT_FOUND
            }
            ProbeMode::Oversized => {
                let (ptr, _) = leak_bytes(probe, b"x");
                // SAFETY: `out_ptr` and `out_len` are writable for this callback.
                unsafe { write_out(out_ptr, out_len, ptr, MAX_CALLBACK_TOKEN_BYTES + 1) };
                SF_CORE_TOKEN_CACHE_STATUS_OK
            }
            ProbeMode::NullPositiveLen => {
                // SAFETY: `out_ptr` and `out_len` are writable for this callback.
                unsafe { write_out(out_ptr, out_len, std::ptr::null_mut(), 8) };
                SF_CORE_TOKEN_CACHE_STATUS_OK
            }
            ProbeMode::Panic => panic!("token cache callback"),
            ProbeMode::PanicAfterBuffer => {
                let (ptr, len) = leak_bytes(probe, b"token");
                // SAFETY: `out_ptr` and `out_len` are writable for this callback.
                unsafe { write_out(out_ptr, out_len, ptr, len) };
                panic!("token cache callback");
            }
        }
    }

    extern "C-unwind" fn probe_save(
        user_data: *mut c_void,
        key: *const u8,
        key_len: usize,
        value: *const u8,
        value_len: usize,
    ) -> u32 {
        // SAFETY: `user_data` is the Probe pointer this callback set was registered with.
        let probe = unsafe { probe_ref(user_data) };
        // SAFETY: `key` and `key_len` are the pair the cache passed into this callback.
        let key_bytes = unsafe { read_bytes(key, key_len) };
        // SAFETY: `value` and `value_len` are the pair the cache passed into this callback.
        let value_bytes = unsafe { read_bytes(value, value_len) };
        *probe.last_save_key.lock_recover() = key_bytes.clone();
        *probe.last_save_val.lock_recover() = value_bytes.clone();
        probe.saves.fetch_add(1, Ordering::SeqCst);
        let forced = probe.forced_save_status.load(Ordering::SeqCst);
        if forced != SF_CORE_TOKEN_CACHE_STATUS_OK {
            return forced;
        }
        if let (Ok(key), Ok(value)) = (String::from_utf8(key_bytes), String::from_utf8(value_bytes))
        {
            probe.values.lock_recover().insert(key, value);
        }
        SF_CORE_TOKEN_CACHE_STATUS_OK
    }

    extern "C-unwind" fn probe_remove(
        user_data: *mut c_void,
        key: *const u8,
        key_len: usize,
    ) -> u32 {
        // SAFETY: `user_data` is the Probe pointer this callback set was registered with.
        let probe = unsafe { probe_ref(user_data) };
        // SAFETY: `key` and `key_len` are the pair the cache passed into this callback.
        let key_bytes = unsafe { read_bytes(key, key_len) };
        *probe.last_remove_key.lock_recover() = key_bytes.clone();
        probe.removes.fetch_add(1, Ordering::SeqCst);
        let forced = probe.forced_remove_status.load(Ordering::SeqCst);
        if forced != SF_CORE_TOKEN_CACHE_STATUS_OK {
            return forced;
        }
        if let Ok(key) = String::from_utf8(key_bytes) {
            probe.values.lock_recover().remove(&key);
        }
        SF_CORE_TOKEN_CACHE_STATUS_OK
    }

    fn simple_key() -> CacheKey {
        CacheKey {
            token_type: TokenType::MfaToken,
            idp: String::new(),
            snowflake: "host.example.com".to_string(),
            username: "user".to_string(),
            role: String::new(),
        }
    }

    fn mfa_golden() -> CacheKey {
        CacheKey {
            token_type: TokenType::MfaToken,
            idp: String::new(),
            snowflake: "myorg-myaccount.privatelink.snowflakecomputing.com".to_string(),
            username: "\"First Last\"@long-corporate-domain.example.com".to_string(),
            role: String::new(),
        }
    }

    fn oauth_golden() -> CacheKey {
        CacheKey {
            token_type: TokenType::DpopBundledAccessToken,
            idp: "login.microsoftonline.com:443/tenant-id/oauth2/v2.0".to_string(),
            snowflake: "myorg-myaccount.privatelink.snowflakecomputing.com".to_string(),
            username: "\"First Last\"@long-corporate-domain.example.com".to_string(),
            role: "\"Analyst Role With Spaces\":north_america:prod:readonly".to_string(),
        }
    }

    fn install(harness: &Harness, probe: &Probe) {
        assert_eq!(
            harness.configure(SF_CORE_TOKEN_CACHE_KIND_CUSTOM, Some(&probe.callbacks())),
            SF_CORE_TOKEN_CACHE_STATUS_OK
        );
    }

    fn call<T>(
        harness: &Harness,
        op: impl FnOnce(&dyn TokenCache) -> Result<T, TokenCacheError>,
    ) -> Result<T, TokenCacheError> {
        harness.with_cache(op).expect("cache installed")
    }

    #[test]
    fn custom_callbacks_receive_golden_cache_keys() {
        let probe = Box::new(Probe::new(ProbeMode::Map));
        let harness = Harness::new();
        install(&harness, &probe);

        let cases = [
            (
                mfa_golden(),
                "SnowflakeTokenCache.v2.MfaToken.10c5dde84bb8f584c0df06ea826d418c4f580e08f9db10187c0cb5e2a732a0d6",
                "mfa-token",
            ),
            (
                oauth_golden(),
                "SnowflakeTokenCache.v2.DpopBundledAccessToken.741b6d66d252666d6821bfd19e0151511cf4efdaaeba2b3c87673aa4de6d2c0b",
                "oauth-token",
            ),
        ];
        for (index, (key, expected, token)) in cases.into_iter().enumerate() {
            assert_eq!(build_cache_key(&key), expected);
            call(&harness, |cache| cache.add_token(&key, token)).expect("save");
            assert_eq!(
                probe.last_save_key.lock_recover().as_slice(),
                expected.as_bytes()
            );
            assert_eq!(
                probe.last_save_val.lock_recover().as_slice(),
                token.as_bytes()
            );
            assert_eq!(
                call(&harness, |cache| cache.get_token(&key))
                    .expect("get")
                    .as_deref(),
                Some(token)
            );
            assert_eq!(
                probe.last_get_key.lock_recover().as_slice(),
                expected.as_bytes()
            );
            assert_eq!(probe.frees.load(Ordering::SeqCst), index + 1);
            assert_eq!(probe.gets.load(Ordering::SeqCst), index * 2 + 1);
            call(&harness, |cache| cache.remove_token(&key)).expect("remove");
            assert_eq!(
                probe.last_remove_key.lock_recover().as_slice(),
                expected.as_bytes()
            );
            assert_eq!(
                call(&harness, |cache| cache.get_token(&key)).expect("missing"),
                None
            );
            assert_eq!(probe.gets.load(Ordering::SeqCst), (index + 1) * 2);
            assert_eq!(probe.frees.load(Ordering::SeqCst), index + 1);
        }
    }

    #[test]
    fn scripted_get_statuses_free_returned_buffers() {
        struct ScriptCase {
            status: u32,
            body: Vec<u8>,
            null_body: bool,
            expect_none: bool,
            expect_err: bool,
            frees: usize,
        }
        let cases = [
            ScriptCase {
                status: SF_CORE_TOKEN_CACHE_STATUS_NOT_FOUND,
                body: Vec::new(),
                null_body: true,
                expect_none: true,
                expect_err: false,
                frees: 0,
            },
            ScriptCase {
                status: SF_CORE_TOKEN_CACHE_STATUS_NOT_FOUND,
                body: b"leftover".to_vec(),
                null_body: false,
                expect_none: true,
                expect_err: false,
                frees: 1,
            },
            ScriptCase {
                status: SF_CORE_TOKEN_CACHE_STATUS_OK,
                body: Vec::new(),
                null_body: true,
                expect_none: true,
                expect_err: false,
                frees: 0,
            },
            ScriptCase {
                status: SF_CORE_TOKEN_CACHE_STATUS_OK,
                body: Vec::new(),
                null_body: false,
                expect_none: true,
                expect_err: false,
                frees: 1,
            },
            ScriptCase {
                status: SF_CORE_TOKEN_CACHE_STATUS_OK,
                body: vec![0xff, 0xfe],
                null_body: false,
                expect_none: false,
                expect_err: true,
                frees: 1,
            },
            ScriptCase {
                status: SF_CORE_TOKEN_CACHE_STATUS_ERROR,
                body: b"x".to_vec(),
                null_body: false,
                expect_none: false,
                expect_err: true,
                frees: 1,
            },
            ScriptCase {
                status: SF_CORE_TOKEN_CACHE_STATUS_INVALID_ARG,
                body: b"x".to_vec(),
                null_body: false,
                expect_none: false,
                expect_err: true,
                frees: 1,
            },
            ScriptCase {
                status: 99,
                body: Vec::new(),
                null_body: true,
                expect_none: false,
                expect_err: true,
                frees: 0,
            },
        ];
        for case in cases {
            let ScriptCase {
                status,
                body,
                null_body,
                expect_none,
                expect_err,
                frees,
            } = case;
            let probe = Box::new(Probe::new(ProbeMode::Script {
                status,
                body,
                null_body,
            }));
            let harness = Harness::new();
            install(&harness, &probe);
            let result = call(&harness, |cache| cache.get_token(&simple_key()));
            if expect_err {
                let error = result.expect_err("status");
                assert!(
                    matches!(error, TokenCacheError::TokenRetrieval { .. }),
                    "status {status}"
                );
                if status == SF_CORE_TOKEN_CACHE_STATUS_OK {
                    assert!(error_text(&error).contains("InvalidUtf8"));
                } else {
                    assert!(error_text(&error).contains(&format!("Status{status}")));
                }
            } else if expect_none {
                assert_eq!(result.expect("get"), None, "status {status}");
            }
            assert_eq!(probe.frees.load(Ordering::SeqCst), frees, "status {status}");
        }
    }

    #[test]
    fn null_pointer_with_positive_length_is_invalid_output() {
        let probe = Box::new(Probe::new(ProbeMode::NullPositiveLen));
        let harness = Harness::new();
        install(&harness, &probe);
        let error = call(&harness, |cache| cache.get_token(&simple_key())).expect_err("invalid");
        assert!(matches!(error, TokenCacheError::TokenRetrieval { .. }));
        assert!(error_text(&error).contains("InvalidOutput"));
        assert_eq!(probe.frees.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn non_ok_save_and_remove_map_to_storage_errors() {
        let probe = Box::new(Probe::new(ProbeMode::Map));
        let harness = Harness::new();
        install(&harness, &probe);
        for status in [
            SF_CORE_TOKEN_CACHE_STATUS_ERROR,
            SF_CORE_TOKEN_CACHE_STATUS_INVALID_ARG,
        ] {
            probe.forced_save_status.store(status, Ordering::SeqCst);
            let error =
                call(&harness, |cache| cache.add_token(&simple_key(), "tok")).expect_err("save");
            assert!(matches!(error, TokenCacheError::TokenStorage { .. }));
            assert!(error_text(&error).contains(&format!("Status{status}")));
        }
        probe
            .forced_save_status
            .store(SF_CORE_TOKEN_CACHE_STATUS_OK, Ordering::SeqCst);
        call(&harness, |cache| cache.add_token(&simple_key(), "tok")).expect("save");
        probe
            .forced_remove_status
            .store(SF_CORE_TOKEN_CACHE_STATUS_ERROR, Ordering::SeqCst);
        let error = call(&harness, |cache| cache.remove_token(&simple_key())).expect_err("remove");
        assert!(matches!(error, TokenCacheError::TokenRemoval { .. }));
        assert!(error_text(&error).contains("Status2"));
    }

    #[test]
    fn invalid_configure_leaves_the_active_cache_in_place() {
        let probe = Box::new(Probe::new(ProbeMode::Map));
        let harness = Harness::new();
        install(&harness, &probe);
        call(&harness, |cache| cache.add_token(&simple_key(), "kept")).expect("save");

        assert_eq!(
            harness.configure(99, None),
            SF_CORE_TOKEN_CACHE_STATUS_INVALID_ARG
        );
        assert_eq!(
            harness.configure(SF_CORE_TOKEN_CACHE_KIND_CUSTOM, None),
            SF_CORE_TOKEN_CACHE_STATUS_INVALID_ARG
        );
        let mut missing_get = probe.callbacks();
        missing_get.get = None;
        let mut missing_save = probe.callbacks();
        missing_save.save = None;
        let mut missing_remove = probe.callbacks();
        missing_remove.remove = None;
        let mut missing_free = probe.callbacks();
        missing_free.free = None;
        for callbacks in [missing_get, missing_save, missing_remove, missing_free] {
            assert_eq!(
                harness.configure(SF_CORE_TOKEN_CACHE_KIND_CUSTOM, Some(&callbacks)),
                SF_CORE_TOKEN_CACHE_STATUS_INVALID_ARG
            );
        }

        assert_eq!(probe.releases.load(Ordering::SeqCst), 0);
        assert_eq!(
            call(&harness, |cache| cache.get_token(&simple_key()))
                .expect("get")
                .as_deref(),
            Some("kept")
        );
        assert_eq!(probe.gets.load(Ordering::SeqCst), 1);
        assert_eq!(probe.releases.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn remove_not_found_is_success() {
        let probe = Box::new(Probe::new(ProbeMode::Map));
        let harness = Harness::new();
        install(&harness, &probe);
        probe
            .forced_remove_status
            .store(SF_CORE_TOKEN_CACHE_STATUS_NOT_FOUND, Ordering::SeqCst);
        call(&harness, |cache| cache.remove_token(&simple_key())).expect("missing remove");
        assert_eq!(probe.removes.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn oversized_get_is_token_retrieval_and_frees() {
        let probe = Box::new(Probe::new(ProbeMode::Oversized));
        let harness = Harness::new();
        install(&harness, &probe);
        let error = call(&harness, |cache| cache.get_token(&simple_key())).expect_err("oversize");
        assert!(matches!(error, TokenCacheError::TokenRetrieval { .. }));
        assert!(error_text(&error).contains("Oversized"));
        assert_eq!(probe.frees.load(Ordering::SeqCst), 1);
        assert_eq!(probe.gets.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn panicking_callback_is_contained() {
        let probe = Box::new(Probe::new(ProbeMode::Panic));
        let harness = Harness::new();
        install(&harness, &probe);
        let error = call(&harness, |cache| cache.get_token(&simple_key())).expect_err("panic");
        assert!(matches!(error, TokenCacheError::TokenRetrieval { .. }));
        assert!(error_text(&error).contains("Panic"));
        assert_eq!(probe.gets.load(Ordering::SeqCst), 1);
        assert_eq!(probe.releases.load(Ordering::SeqCst), 0);
        drop(harness);
        assert_eq!(probe.releases.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn panicking_get_frees_the_buffer_it_wrote() {
        let probe = Box::new(Probe::new(ProbeMode::PanicAfterBuffer));
        let harness = Harness::new();
        install(&harness, &probe);
        let error = call(&harness, |cache| cache.get_token(&simple_key())).expect_err("panic");
        assert!(matches!(error, TokenCacheError::TokenRetrieval { .. }));
        assert!(error_text(&error).contains("Panic"));
        assert_eq!(probe.gets.load(Ordering::SeqCst), 1);
        assert_eq!(probe.frees.load(Ordering::SeqCst), 1);
        let probe_addr = std::ptr::from_ref(probe.as_ref()) as usize;
        assert!(
            TRACKED_ALLOCS
                .lock_recover()
                .values()
                .all(|alloc| alloc.probe_addr != probe_addr)
        );
    }

    #[cfg(windows)]
    #[test]
    fn file_kind_is_rejected_on_windows() {
        let probe = Box::new(Probe::new(ProbeMode::Map));
        let harness = Harness::new();
        install(&harness, &probe);
        assert_eq!(
            harness.configure(SF_CORE_TOKEN_CACHE_KIND_FILE, None),
            SF_CORE_TOKEN_CACHE_STATUS_INVALID_ARG
        );
        assert_eq!(probe.releases.load(Ordering::SeqCst), 0);
        call(&harness, |cache| cache.add_token(&simple_key(), "kept")).expect("save");
        assert_eq!(
            call(&harness, |cache| cache.get_token(&simple_key()))
                .expect("get")
                .as_deref(),
            Some("kept")
        );
    }

    static CONFIGURE_LOCK: Mutex<()> = Mutex::new(());

    #[cfg(not(windows))]
    #[test]
    fn file_init_failure_leaves_the_active_cache_in_place() {
        let _env = CONFIGURE_LOCK.lock_recover();
        let probe = Box::new(Probe::new(ProbeMode::Map));
        let harness = Harness::new();
        install(&harness, &probe);
        call(&harness, |cache| cache.add_token(&simple_key(), "kept")).expect("save");
        temp_env::with_var(
            crate::env_vars::SF_TEMPORARY_CREDENTIAL_CACHE_DIR,
            Some("/no/such/sf-token-cache-dir"),
            || {
                assert_eq!(
                    harness.configure(SF_CORE_TOKEN_CACHE_KIND_FILE, None),
                    SF_CORE_TOKEN_CACHE_STATUS_ERROR
                );
            },
        );
        assert_eq!(probe.releases.load(Ordering::SeqCst), 0);
        assert_eq!(
            call(&harness, |cache| cache.get_token(&simple_key()))
                .expect("get")
                .as_deref(),
            Some("kept")
        );
    }

    #[test]
    fn null_release_is_accepted() {
        let probe = Box::new(Probe::new(ProbeMode::Map));
        let harness = Harness::new();
        let mut callbacks = probe.callbacks();
        callbacks.release = None;
        assert_eq!(
            harness.configure(SF_CORE_TOKEN_CACHE_KIND_CUSTOM, Some(&callbacks)),
            SF_CORE_TOKEN_CACHE_STATUS_OK
        );
        assert_eq!(
            harness.configure(SF_CORE_TOKEN_CACHE_KIND_DEFAULT, None),
            SF_CORE_TOKEN_CACHE_STATUS_OK
        );
        assert_eq!(probe.releases.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn empty_key_does_not_call_custom_callbacks() {
        let probe = Box::new(Probe::new(ProbeMode::Map));
        let harness = Harness::new();
        install(&harness, &probe);
        let key = CacheKey {
            username: String::new(),
            ..simple_key()
        };
        assert!(matches!(
            call(&harness, |cache| cache.add_token(&key, "x")),
            Err(TokenCacheError::InvalidKeyFormat { .. })
        ));
        assert!(matches!(
            call(&harness, |cache| cache.get_token(&key)),
            Err(TokenCacheError::InvalidKeyFormat { .. })
        ));
        assert!(matches!(
            call(&harness, |cache| cache.remove_token(&key)),
            Err(TokenCacheError::InvalidKeyFormat { .. })
        ));
        assert_eq!(probe.gets.load(Ordering::SeqCst), 0);
        assert_eq!(probe.saves.load(Ordering::SeqCst), 0);
        assert_eq!(probe.removes.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn release_runs_after_the_in_flight_callback_returns() {
        let (entered_tx, entered_rx) = mpsc::channel();
        let (proceed_tx, proceed_rx) = mpsc::channel();
        let probe = Arc::new(Probe::new(ProbeMode::Block));
        let _unblock = Unblock(Some(proceed_tx.clone()));
        *probe.entered_tx.lock_recover() = Some(entered_tx);
        *probe.proceed_rx.lock_recover() = Some(proceed_rx);
        let harness = Arc::new(Harness::new());
        install(&harness, &probe);
        let worker_harness = Arc::clone(&harness);
        let worker_probe = Arc::clone(&probe);
        let worker = std::thread::spawn(move || {
            let result = worker_harness
                .with_cache(|cache| cache.get_token(&simple_key()))
                .expect("cache");
            drop(worker_probe);
            result
        });
        entered_rx.recv().expect("callback entered");
        assert_eq!(
            harness.configure(SF_CORE_TOKEN_CACHE_KIND_DEFAULT, None),
            SF_CORE_TOKEN_CACHE_STATUS_OK
        );
        assert_eq!(probe.releases.load(Ordering::SeqCst), 0);
        proceed_tx.send(()).expect("proceed");
        assert_eq!(worker.join().expect("worker").expect("get"), None);
        assert_eq!(probe.releases.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn reentering_configure_from_a_callback_does_not_deadlock() {
        let probe = Box::new(Probe::new(ProbeMode::Reenter));
        let harness = Harness::new();
        probe
            .cache_addr
            .store(std::ptr::from_ref(&harness) as usize, Ordering::SeqCst);
        probe.reenter_on_release.store(true, Ordering::SeqCst);
        install(&harness, &probe);
        assert_eq!(
            call(&harness, |cache| cache.get_token(&simple_key())).expect("get"),
            None
        );
        assert_eq!(
            probe.configure_status.load(Ordering::SeqCst),
            SF_CORE_TOKEN_CACHE_STATUS_OK
        );
        assert_eq!(probe.releases_during_callback.load(Ordering::SeqCst), 0);
        assert_eq!(probe.releases.load(Ordering::SeqCst), 1);
        assert_eq!(
            probe.release_configure_status.load(Ordering::SeqCst),
            SF_CORE_TOKEN_CACHE_STATUS_OK
        );
    }

    #[cfg(not(windows))]
    #[test]
    fn file_mode_resolves_directory_at_configure() {
        let _env = CONFIGURE_LOCK.lock_recover();
        let harness = Harness::new();
        let key = simple_key();
        let dir_a = tempfile::tempdir().expect("dir a");
        let dir_b = tempfile::tempdir().expect("dir b");
        temp_env::with_var(
            crate::env_vars::SF_TEMPORARY_CREDENTIAL_CACHE_DIR,
            Some(dir_a.path()),
            || {
                assert_eq!(
                    harness.configure(SF_CORE_TOKEN_CACHE_KIND_FILE, None),
                    SF_CORE_TOKEN_CACHE_STATUS_OK
                );
                call(&harness, |cache| cache.add_token(&key, "alpha")).expect("add a");
                assert_eq!(
                    call(&harness, |cache| cache.get_token(&key))
                        .expect("get a")
                        .as_deref(),
                    Some("alpha")
                );
            },
        );
        temp_env::with_var(
            crate::env_vars::SF_TEMPORARY_CREDENTIAL_CACHE_DIR,
            Some(dir_b.path()),
            || {
                assert_eq!(
                    harness.configure(SF_CORE_TOKEN_CACHE_KIND_FILE, None),
                    SF_CORE_TOKEN_CACHE_STATUS_OK
                );
                assert_eq!(
                    call(&harness, |cache| cache.get_token(&key)).expect("get b"),
                    None
                );
                call(&harness, |cache| cache.add_token(&key, "beta")).expect("add b");
                assert_eq!(
                    call(&harness, |cache| cache.get_token(&key))
                        .expect("get b2")
                        .as_deref(),
                    Some("beta")
                );
            },
        );
        let text =
            std::fs::read_to_string(dir_a.path().join("credential_cache_v2.json")).expect("read a");
        assert!(text.contains("alpha"));
        assert!(!text.contains("beta"));
    }

    #[cfg(not(windows))]
    #[test]
    fn switches_between_custom_file_and_default() {
        let _env = CONFIGURE_LOCK.lock_recover();
        let dir = tempfile::tempdir().expect("dir");
        let probe = Box::new(Probe::new(ProbeMode::Map));
        let harness = Harness::new();
        install(&harness, &probe);
        let key = simple_key();
        call(&harness, |cache| cache.add_token(&key, "from-custom")).expect("save custom");
        temp_env::with_var(
            crate::env_vars::SF_TEMPORARY_CREDENTIAL_CACHE_DIR,
            Some(dir.path()),
            || {
                assert_eq!(
                    harness.configure(SF_CORE_TOKEN_CACHE_KIND_FILE, None),
                    SF_CORE_TOKEN_CACHE_STATUS_OK
                );
                assert_eq!(probe.releases.load(Ordering::SeqCst), 1);
                let gets = probe.gets.load(Ordering::SeqCst);
                call(&harness, |cache| cache.add_token(&key, "from-file")).expect("save file");
                assert_eq!(
                    call(&harness, |cache| cache.get_token(&key))
                        .expect("get file")
                        .as_deref(),
                    Some("from-file")
                );
                assert_eq!(probe.gets.load(Ordering::SeqCst), gets);
                assert_eq!(
                    harness.configure(SF_CORE_TOKEN_CACHE_KIND_CUSTOM, Some(&probe.callbacks())),
                    SF_CORE_TOKEN_CACHE_STATUS_OK
                );
                assert_eq!(
                    call(&harness, |cache| cache.get_token(&key))
                        .expect("get custom")
                        .as_deref(),
                    Some("from-custom")
                );
            },
        );
        assert_eq!(
            harness.configure(SF_CORE_TOKEN_CACHE_KIND_DEFAULT, None),
            SF_CORE_TOKEN_CACHE_STATUS_OK
        );
        assert_eq!(probe.releases.load(Ordering::SeqCst), 2);
    }

    #[cfg(feature = "protobuf")]
    struct RestoreDefaultCache;

    #[cfg(feature = "protobuf")]
    impl Drop for RestoreDefaultCache {
        fn drop(&mut self) {
            // SAFETY: default does not dereference the null callback pointer.
            unsafe {
                sf_core_token_cache_configure(SF_CORE_TOKEN_CACHE_KIND_DEFAULT, std::ptr::null());
            }
        }
    }

    #[cfg(feature = "protobuf")]
    #[test]
    fn configure_before_init_returns_error_without_release() {
        let _guard = CONFIGURE_LOCK.lock_recover();
        let was_ready = crate::protobuf::c_api::core_state_initialized();
        let probe = Box::new(Probe::new(ProbeMode::Map));
        let _restore = RestoreDefaultCache;
        if !was_ready {
            let callbacks = probe.callbacks();
            // SAFETY: `callbacks` stays live for this call. A rejected configure
            // does not call `release`, so the probe outlives the call.
            let status = unsafe {
                sf_core_token_cache_configure(
                    SF_CORE_TOKEN_CACHE_KIND_CUSTOM,
                    std::ptr::from_ref(&callbacks),
                )
            };
            assert_eq!(status, SF_CORE_TOKEN_CACHE_STATUS_ERROR);
            assert_eq!(probe.releases.load(Ordering::SeqCst), 0);
            // SAFETY: default does not dereference the null callback pointer.
            let status = unsafe {
                sf_core_token_cache_configure(SF_CORE_TOKEN_CACHE_KIND_DEFAULT, std::ptr::null())
            };
            assert_eq!(status, SF_CORE_TOKEN_CACHE_STATUS_ERROR);
            crate::protobuf::c_api::init_core_state(
                crate::logging::LogManager::with_none_subscriber(Arc::new(
                    crate::fs_adapter::RealFs,
                )),
                crate::apis::database_driver_v1::WrapperPresets::dotnet(),
            );
        }
        assert!(crate::protobuf::c_api::core_state_initialized());

        let callbacks = probe.callbacks();
        // SAFETY: `callbacks` stays live for this call. Its pointers stay valid until `release`.
        let status = unsafe {
            sf_core_token_cache_configure(
                SF_CORE_TOKEN_CACHE_KIND_CUSTOM,
                std::ptr::from_ref(&callbacks),
            )
        };
        assert_eq!(status, SF_CORE_TOKEN_CACHE_STATUS_OK);
        let shared = crate::protobuf::c_api::current_token_cache()
            .expect("state")
            .expect("cache");
        shared.add_token(&simple_key(), "exported").expect("save");
        assert_eq!(
            shared.get_token(&simple_key()).expect("get").as_deref(),
            Some("exported")
        );
        // SAFETY: the callback pointer is null, so it is not dereferenced.
        let status = unsafe {
            sf_core_token_cache_configure(SF_CORE_TOKEN_CACHE_KIND_CUSTOM, std::ptr::null())
        };
        assert_eq!(status, SF_CORE_TOKEN_CACHE_STATUS_INVALID_ARG);
        assert_eq!(probe.releases.load(Ordering::SeqCst), 0);
        assert_eq!(
            shared
                .get_token(&simple_key())
                .expect("still custom")
                .as_deref(),
            Some("exported")
        );
        drop(shared);
        // SAFETY: default does not dereference the null callback pointer.
        let status = unsafe {
            sf_core_token_cache_configure(SF_CORE_TOKEN_CACHE_KIND_DEFAULT, std::ptr::null())
        };
        assert_eq!(status, SF_CORE_TOKEN_CACHE_STATUS_OK);
        assert_eq!(probe.releases.load(Ordering::SeqCst), 1);
    }

    #[cfg(feature = "protobuf")]
    struct PanicWhenArmed {
        armed: Arc<AtomicBool>,
    }

    #[cfg(feature = "protobuf")]
    impl<S: tracing::Subscriber> tracing_subscriber::Layer<S> for PanicWhenArmed {
        fn on_event(
            &self,
            _event: &tracing::Event<'_>,
            _ctx: tracing_subscriber::layer::Context<'_, S>,
        ) {
            if self.armed.load(Ordering::SeqCst) {
                panic!("post-swap token cache configure event");
            }
        }
    }

    #[cfg(feature = "protobuf")]
    #[test]
    fn configure_returns_ok_when_post_swap_cleanup_panics() {
        use tracing_subscriber::layer::SubscriberExt;

        let _guard = CONFIGURE_LOCK.lock_recover();
        let was_ready = crate::protobuf::c_api::core_state_initialized();
        let previous = Box::new(Probe::new(ProbeMode::Map));
        let installed = Box::new(Probe::new(ProbeMode::Map));
        let _restore = RestoreDefaultCache;
        if !was_ready {
            let callbacks = previous.callbacks();
            // SAFETY: `callbacks` stays live for this call. A rejected configure
            // does not call `release`.
            let status = unsafe {
                sf_core_token_cache_configure(
                    SF_CORE_TOKEN_CACHE_KIND_CUSTOM,
                    std::ptr::from_ref(&callbacks),
                )
            };
            assert_eq!(status, SF_CORE_TOKEN_CACHE_STATUS_ERROR);
            assert_eq!(previous.releases.load(Ordering::SeqCst), 0);
            crate::protobuf::c_api::init_core_state(
                crate::logging::LogManager::with_none_subscriber(Arc::new(
                    crate::fs_adapter::RealFs,
                )),
                crate::apis::database_driver_v1::WrapperPresets::dotnet(),
            );
        }
        assert!(crate::protobuf::c_api::core_state_initialized());

        let armed = Arc::new(AtomicBool::new(false));
        let dispatch = tracing::dispatcher::Dispatch::new(tracing_subscriber::registry().with(
            PanicWhenArmed {
                armed: Arc::clone(&armed),
            },
        ));
        let status = tracing::dispatcher::with_default(&dispatch, || {
            tracing_core::callsite::rebuild_interest_cache();
            let callbacks = previous.callbacks();
            // SAFETY: `callbacks` stays live for this call. `release` runs only
            // after a later configure replaces this cache.
            let status = unsafe {
                sf_core_token_cache_configure(
                    SF_CORE_TOKEN_CACHE_KIND_CUSTOM,
                    std::ptr::from_ref(&callbacks),
                )
            };
            assert_eq!(status, SF_CORE_TOKEN_CACHE_STATUS_OK);
            assert_eq!(previous.releases.load(Ordering::SeqCst), 0);
            previous.panic_on_release.store(true, Ordering::SeqCst);
            armed.store(true, Ordering::SeqCst);
            tracing_core::callsite::rebuild_interest_cache();
            let callbacks = installed.callbacks();
            // SAFETY: `callbacks` stays live for this call and until `release`.
            let status = unsafe {
                sf_core_token_cache_configure(
                    SF_CORE_TOKEN_CACHE_KIND_CUSTOM,
                    std::ptr::from_ref(&callbacks),
                )
            };
            armed.store(false, Ordering::SeqCst);
            status
        });

        assert_eq!(status, SF_CORE_TOKEN_CACHE_STATUS_OK);
        assert_eq!(previous.releases.load(Ordering::SeqCst), 1);
        assert_eq!(installed.releases.load(Ordering::SeqCst), 0);
        let shared = crate::protobuf::c_api::current_token_cache()
            .expect("state")
            .expect("cache");
        shared.add_token(&simple_key(), "owned").expect("save");
        assert_eq!(installed.saves.load(Ordering::SeqCst), 1);
        assert_eq!(
            shared.get_token(&simple_key()).expect("get").as_deref(),
            Some("owned")
        );
        assert_eq!(installed.gets.load(Ordering::SeqCst), 1);
        assert_eq!(installed.releases.load(Ordering::SeqCst), 0);
        drop(shared);
    }
}
