use std::ops::Deref;
use std::sync::{Arc, OnceLock, RwLock};

#[cfg(target_os = "windows")]
use parking_lot::Mutex;
use sf_core::protobuf::apis::database_driver_v1::{
    DatabaseDriverClient, DriverProviders, WrapperPresets, database_driver_client_with,
};
use snafu::{Location, ResultExt, Snafu};

use crate::api::handle_registry::{DescLookup, HandleKind, HandleManager};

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
    log_reload: Option<crate::api::log_reload::LogReloadState>,
    pub env_registry: HandleManager<crate::api::Env>,
    pub dbc_registry: HandleManager<crate::api::Dbc>,
    pub stmt_registry: HandleManager<crate::api::Statement>,
    pub desc_manager: HandleManager<DescLookup>,
}

impl OdbcGlobals {
    pub fn block_on<T>(&self, f: impl AsyncFnOnce(&DatabaseDriverClient) -> T) -> T {
        self.runtime.block_on(f(&self.client))
    }

    pub fn spawn<F>(&self, f: F) -> tokio::task::JoinHandle<F::Output>
    where
        F: std::future::Future + Send + 'static,
        F::Output: Send + 'static,
    {
        self.runtime.spawn(f)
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

/// Process-wide `LogManager` initialized once per DLL load alongside the global
/// tracing dispatcher.
///
/// On Windows, `env_freed` tears down `OdbcGlobals` (and its Tokio runtime)
/// before the Driver Manager can call `FreeLibrary`, while this static and the
/// global dispatcher stay alive if the DLL remains mapped across a re-init.
/// Reusing the same `LogManager` keeps `SessionRegistry`, `SessionTelemetry`,
/// and `LogReloadHandle` aligned with the installed subscriber. This remains
/// safe across `FreeLibrary` because ODBC's active layers (`RollingFileAppender`
/// and `SnowflakeSpanProcessor`) are synchronous with no background threads or
/// stored Tokio runtime handles, and `open_telemetry` is never enabled from
/// `sf.odbc.ini`.
static ODBC_LOG_MANAGER: OnceLock<Option<sf_core::logging::LogManager>> = OnceLock::new();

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
    let log_manager = ODBC_LOG_MANAGER
        .get_or_init(|| {
            let lm = sf_core::logging::LogManager::for_odbc();
            if let Some(lm) = &lm {
                crate::api::error_trace_flag::set_error_trace_enabled(lm.error_trace_enabled());
                if let Err(e) = tracing::dispatcher::set_global_default(lm.dispatch().clone()) {
                    // Logging bootstrap failure: tracing pipeline is unavailable, so report to stderr.
                    eprintln!("sfodbc: log dispatcher not installed: {e}");
                }
            }
            lm
        })
        .clone();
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
    let log_reload = reload_seed.map(|(handle, troubleshooting, report_dir)| {
        crate::api::log_reload::init_state(handle, troubleshooting, &report_dir)
    });
    guard.globals = Some(Arc::new(OdbcGlobals {
        runtime,
        client,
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
    use std::sync::Arc;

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
