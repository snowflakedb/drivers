use std::ops::Deref;
use std::sync::{Arc, RwLock};

#[cfg(target_os = "windows")]
use parking_lot::Mutex;
use sf_core::protobuf::apis::database_driver_v1::{
    DatabaseDriverClient, DriverProviders, WrapperPresets, database_driver_client_with,
};
use snafu::{Location, ResultExt, Snafu};

use crate::api::handle_registry::{DescLookup, HandleKind, HandleManager};
use tracing::instrument::WithSubscriber;

/// Serializes "last environment freed → `OdbcGlobals` destroyed" vs "first environment of the
/// next epoch allocates a new `OdbcGlobals`".
///
/// Without this, `env_freed` can release `STATE`'s write lock and then spend a long time in Tokio
/// teardown while `globals` is already `None`, letting another thread run `env_allocated` and
/// create a second runtime + client while the first is still shutting down.
///
/// **Lock order:** [`env_allocated`] must take this mutex **before** any `STATE` write lock.
/// [`env_freed`] takes `STATE` first, then this mutex only on the last-env path—so the slow path
/// of `env_allocated` must never do `STATE` → release → `GLOBALS_TEARDOWN_LOCK`, which would
/// invert the order relative to `env_freed` and can deadlock.
#[cfg(target_os = "windows")]
static GLOBALS_TEARDOWN_LOCK: Mutex<()> = Mutex::new(());

/// Holds the shared tokio runtime and driver client used by all ODBC
/// environments in this process.
///
/// ODBC requires an Environment handle before any Connection or Statement can
/// be created. An application may allocate multiple Environments (e.g. for
/// different global settings), but they all share the same underlying driver
/// state.
///
/// On Windows the ODBC Driver Manager unloads the driver DLL after the last
/// environment is freed, so `OdbcGlobals` is reference-counted by `env_count`
/// and torn down when the last `SQLFreeHandle(SQL_HANDLE_ENV)` runs.
///
/// On Unix, Driver Managers (unixODBC, iODBC) free the driver's `SQLHENV` as
/// soon as the last active connection disconnects even while the application
/// keeps its own environment handle alive. Keeping `OdbcGlobals` alive for the
/// lifetime of the process lets sequential connections reuse cached HTTP
/// clients, pooled sockets, root certificates, and the in-memory CRL cache.
///
/// The `client` is held behind an `Arc` so callers that want to invoke
/// protobuf RPCs (foreground SQL via [`block_on`](Self::block_on),
/// in-band telemetry via the same helper) do not force the generated
/// `DatabaseDriverClient` itself to be `Clone`.
///
/// # Single runtime
///
/// A single multi-threaded tokio runtime (`num_cpus` workers) drives
/// every interaction with sf_core through the protobuf client -
/// foreground SQL, connection lifecycle, **and** in-band telemetry
/// (see [`crate::api::telemetry`]). The wrapper holds **no** typed
/// sf_core handles: it talks to sf_core through the prost-generated
/// `DatabaseDriverClient` + request/response messages. The one exception
/// is result fetching, which takes the core `RecordBatchReader` from the
/// client's in-process transport to skip the Arrow C stream round trip.
pub struct OdbcGlobals {
    runtime: tokio::runtime::Runtime,
    client: Arc<DatabaseDriverClient>,
    dispatch: tracing::dispatcher::Dispatch,
    log_reload: Option<crate::api::log_reload::LogReloadState>,
    pub env_registry: HandleManager<crate::api::Env>,
    pub dbc_registry: HandleManager<crate::api::Dbc>,
    pub stmt_registry: HandleManager<crate::api::Statement>,
    pub desc_manager: HandleManager<DescLookup>,
}

impl OdbcGlobals {
    pub fn block_on<T>(&self, f: impl AsyncFnOnce(&DatabaseDriverClient) -> T) -> T {
        let _guard = tracing::dispatcher::set_default(&self.dispatch);
        self.runtime.block_on(f(&self.client))
    }

    pub fn spawn<F>(&self, f: F) -> tokio::task::JoinHandle<F::Output>
    where
        F: std::future::Future + Send + 'static,
        F::Output: Send + 'static,
    {
        let dispatch = self.dispatch.clone();
        self.runtime.spawn(f.with_subscriber(dispatch))
    }

    pub fn client(&self) -> Arc<DatabaseDriverClient> {
        Arc::clone(&self.client)
    }

    pub fn log_reload(&self) -> Option<&crate::api::log_reload::LogReloadState> {
        self.log_reload.as_ref()
    }
}

struct GlobalState {
    #[cfg(target_os = "windows")]
    env_count: usize,
    globals: Option<Arc<OdbcGlobals>>,
}

static STATE: RwLock<GlobalState> = RwLock::new(GlobalState {
    #[cfg(target_os = "windows")]
    env_count: 0,
    globals: None,
});

/// [`Arc::clone`] of the process-wide ODBC globals; [`global()`] does not keep `STATE`'s read
/// lock for the whole duration of [`OdbcGlobals::block_on`].
pub struct GlobalsGuard(Arc<OdbcGlobals>);

impl Deref for GlobalsGuard {
    type Target = OdbcGlobals;
    fn deref(&self) -> &OdbcGlobals {
        self.0.as_ref()
    }
}

#[derive(Debug, Snafu)]
pub enum OdbcRuntimeError {
    #[snafu(display("ODBC globals not initialized; allocate an environment handle first"))]
    NotInitialized {
        #[snafu(implicit)]
        location: Location,
    },

    #[snafu(display("ODBC globals RwLock poisoned"))]
    LockPoisoned {
        #[snafu(implicit)]
        location: Location,
    },

    #[snafu(display("Failed to create ODBC tokio runtime"))]
    RuntimeCreation {
        source: std::io::Error,
        #[snafu(implicit)]
        location: Location,
    },
}

pub fn global() -> Result<GlobalsGuard, OdbcRuntimeError> {
    let guard = STATE.read().map_err(|_| LockPoisonedSnafu.build())?;
    let Some(arc) = guard.globals.as_ref() else {
        return NotInitializedSnafu.fail();
    };
    let arc = Arc::clone(arc);
    drop(guard);
    Ok(GlobalsGuard(arc))
}

/// Installs the ODBC tracing dispatcher as the thread-local default for the
/// duration of the returned guard. Returns `None` when globals are not yet
/// initialized (e.g. during the very first `SQLAllocHandle(SQL_HANDLE_ENV)`).
pub fn dispatch_guard() -> Option<tracing::dispatcher::DefaultGuard> {
    #[cfg(test)]
    if crate::api::tracing_capture::is_capturing() {
        return None;
    }
    let g = global().ok()?;
    Some(tracing::dispatcher::set_default(&g.dispatch))
}

pub fn env_allocated() -> Result<(), OdbcRuntimeError> {
    #[cfg(target_os = "windows")]
    let _teardown = GLOBALS_TEARDOWN_LOCK.lock();
    let mut guard = STATE.write().map_err(|_| LockPoisonedSnafu.build())?;
    if guard.globals.is_some() {
        #[cfg(target_os = "windows")]
        {
            guard.env_count += 1;
        }
        return Ok(());
    }
    load_ini_config();
    let windows_utf32_ignored = crate::api::encoding::negotiate_from_config();
    let log_manager = sf_core::logging::LogManager::for_odbc();
    if let Some(lm) = &log_manager {
        crate::api::error_trace_flag::set_error_trace_enabled(lm.error_trace_enabled());
    }
    let dispatch = log_manager
        .as_ref()
        .map(|lm| lm.dispatch().clone())
        .unwrap_or_else(tracing::dispatcher::Dispatch::none);
    let reload_seed = log_manager.as_ref().and_then(|lm| {
        lm.reload_handle().map(|handle| {
            (
                handle,
                lm.is_troubleshooting(),
                lm.troubleshooting_report_dir().to_path_buf(),
            )
        })
    });
    let providers = DriverProviders {
        log_manager,
        wrapper_presets: WrapperPresets::odbc(),
        ..Default::default()
    };

    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .context(RuntimeCreationSnafu)?;
    let client = Arc::new(database_driver_client_with(providers));
    let _log_guard = tracing::dispatcher::set_default(&dispatch);
    let log_reload = reload_seed.map(|(handle, troubleshooting, report_dir)| {
        crate::api::log_reload::init_state(handle, troubleshooting, &report_dir)
    });
    guard.globals = Some(Arc::new(OdbcGlobals {
        runtime,
        client,
        dispatch,
        log_reload,
        env_registry: HandleManager::new(HandleKind::Env),
        dbc_registry: HandleManager::new(HandleKind::Dbc),
        stmt_registry: HandleManager::new(HandleKind::Stmt),
        desc_manager: HandleManager::new(HandleKind::Desc),
    }));
    tracing::info!("ODBC driver starting v{}", env!("CARGO_PKG_VERSION"));
    if windows_utf32_ignored {
        crate::api::encoding::warn_windows_utf32_ignored();
    }
    #[cfg(target_os = "windows")]
    {
        guard.env_count += 1;
    }
    Ok(())
}

pub fn env_freed() -> Result<(), OdbcRuntimeError> {
    #[cfg(target_os = "windows")]
    {
        let mut guard = STATE.write().map_err(|_| LockPoisonedSnafu.build())?;
        guard.env_count = guard.env_count.saturating_sub(1);
        if guard.env_count == 0 {
            let dispatch = guard.globals.as_ref().map(|g| g.dispatch.clone());
            let _log_guard = dispatch.as_ref().map(tracing::dispatcher::set_default);
            tracing::info!("Last ODBC environment freed, tearing down global state");
            let globals = guard.globals.take();
            drop(guard);
            if let Some(arc) = globals {
                let _teardown = GLOBALS_TEARDOWN_LOCK.lock();
                while Arc::strong_count(&arc) > 1 {
                    std::thread::yield_now();
                }
                // Dropping the globals drops the driver. Its CRL manager joins the
                // worker and refresher before we return; the Driver Manager may
                // unload the DLL as soon as we do.
                drop(arc);
            }
        }
    }
    Ok(())
}

/// Build the ordered candidate path list and seed `sf_core`'s process-wide
/// INI snapshot before logging initialisation. A subsequent environment
/// allocation in the same process re-enters this function; the underlying
/// `OnceLock` accepts only the first successful load, so the
/// `IniAlreadyLoaded` arm is benign and intentionally silenced.
fn load_ini_config() {
    let paths = crate::api::ini_paths::default_paths();
    match sf_core::config::load_ini_files(&paths) {
        Ok(()) | Err(sf_core::config::ConfigError::IniAlreadyLoaded { .. }) => {}
        Err(e) => {
            eprintln!("Failed to load sf.odbc.ini: {e:?}; using defaults");
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::api::handle_registry::{HandleKind, HandleManager};
    use crate::api::runtime::OdbcGlobals;
    use crate::api::tracing_capture::CaptureLayer;
    use sf_core::apis::database_driver_v1::DriverProviders;
    use sf_core::protobuf::apis::database_driver_v1::database_driver_client_with;
    use std::sync::Arc;
    use tracing_subscriber::layer::SubscriberExt;

    fn test_globals(dispatch: tracing::dispatcher::Dispatch) -> OdbcGlobals {
        test_globals_with_workers(dispatch, 1)
    }

    fn test_globals_with_workers(
        dispatch: tracing::dispatcher::Dispatch,
        worker_threads: usize,
    ) -> OdbcGlobals {
        OdbcGlobals {
            runtime: tokio::runtime::Builder::new_multi_thread()
                .worker_threads(worker_threads)
                .enable_all()
                .build()
                .expect("test runtime"),
            client: Arc::new(database_driver_client_with(DriverProviders::default())),
            dispatch,
            log_reload: None,
            env_registry: HandleManager::new(HandleKind::Env),
            dbc_registry: HandleManager::new(HandleKind::Dbc),
            stmt_registry: HandleManager::new(HandleKind::Stmt),
            desc_manager: HandleManager::new(HandleKind::Desc),
        }
    }

    #[test]
    fn spawn_propagates_tracing_dispatch_to_task() {
        let layer = CaptureLayer::new();
        let dispatch =
            tracing::dispatcher::Dispatch::new(tracing_subscriber::registry().with(layer.clone()));
        let globals = test_globals(dispatch);

        let handle = globals.spawn(async {
            tracing::info!("spawned_task_event");
        });
        globals.block_on(async move |_c| handle.await.expect("spawned task"));

        let captured = layer.snapshot();
        assert!(
            captured.iter().any(|m| m.contains("spawned_task_event")),
            "event emitted inside OdbcGlobals::spawn must reach the globals' \
             tracing dispatch; captured = {captured:?}"
        );
    }

    #[test]
    fn spawn_keeps_tracing_dispatch_after_await_on_other_worker() {
        use std::time::Duration;

        const AFTER: &str = "after_await_on_possibly_other_worker";

        for _ in 0..40 {
            let layer = CaptureLayer::new();
            let dispatch = tracing::dispatcher::Dispatch::new(
                tracing_subscriber::registry().with(layer.clone()),
            );
            let globals = test_globals_with_workers(dispatch, 4);
            let (tx, rx) = tokio::sync::oneshot::channel();
            let handle = globals.spawn(async move {
                let before = std::thread::current().id();
                let _ = rx.await;
                tracing::info!("after_await_on_possibly_other_worker");
                (before, std::thread::current().id())
            });
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(20));
                let _ = tx.send(());
            });
            let (before, after) =
                globals.block_on(async move |_c| handle.await.expect("spawned task"));
            let captured = layer.snapshot();
            if before == after {
                continue;
            }
            assert!(
                captured.iter().any(|m| m.contains(AFTER)),
                "post-await event must reach the dispatch after a worker hop; captured = {captured:?}"
            );
            return;
        }
        panic!("could not force a tokio worker hop in 40 attempts");
    }

    #[test]
    fn env_freed_globals_lifecycle() {
        let _guard = crate::api::HANDLE_ALLOC_TEST_MUTEX
            .lock()
            .unwrap_or_else(|e| e.into_inner());

        super::env_allocated().expect("first env_allocated");
        let first = super::global().expect("globals after first alloc").client();
        super::env_freed().expect("first env_freed");

        #[cfg(not(target_os = "windows"))]
        assert!(Arc::ptr_eq(
            &first,
            &super::global().expect("still alive").client()
        ));
        #[cfg(target_os = "windows")]
        assert!(matches!(
            super::global(),
            Err(super::OdbcRuntimeError::NotInitialized { .. })
        ));

        super::env_allocated().expect("second env_allocated");
        let second = super::global()
            .expect("globals after second alloc")
            .client();
        assert_eq!(Arc::ptr_eq(&first, &second), !cfg!(target_os = "windows"));
        super::env_freed().expect("second env_freed");
    }
}
