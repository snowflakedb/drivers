use std::collections::HashMap;
use std::sync::{Arc, RwLock};
use std::time::Duration;

use tokio::sync::Mutex;

use super::connection::Connection;
#[cfg(feature = "protobuf")]
use super::connection::WrapperIdentity;
use super::database::Database;
use super::result_set::ResultSet;
use super::statement::Statement;
use super::stream_transfer::{DownloadStream, UploadStreamSession};
use crate::config::ParamStore;
use crate::config::connection_config::DefaultAuthenticator;
use crate::config::param_registry::{DEFAULT_CHUNK_DOWNLOAD_READ_TIMEOUT_SECS, Wrapper};
use crate::crl::CrlManager;
use crate::fs_adapter::{FsAdapter, RealFs};
use crate::governor::{Governor, process_governor};
use crate::handle_manager::{Handle, HandleManager};
use crate::logging::LogManager;
use crate::rest::snowflake::prompt_lock::PromptLockMap;
use crate::telemetry::platform_detection::{DetectionConfig, PlatformDetector};
use crate::telemetry::session_telemetry::SessionTelemetry;
use crate::telemetry::snowflake_exporter::SessionRegistry;
use crate::tls::RootStoreProvider;
use crate::tls::client_slot::ClientSlot;
use crate::token_cache::{KeyringTokenCache, TokenCache, TokenCacheError};
use crate::utils::sync::RwLockRecoverExt;
use crate::xp_backend::{XpHost, XpSlot};

/// Telemetry context of a logged-in connection. Recording through it takes no lock, so
/// wrappers can report errors from threads that must not block.
#[cfg(feature = "protobuf")]
#[derive(Debug, Clone)]
pub struct WrapperTelemetry {
    telemetry_id: u64,
    identity: Option<WrapperIdentity>,
}

#[cfg(feature = "protobuf")]
impl WrapperTelemetry {
    pub fn record_error(&self, exception_type: &str, error_source: &str) {
        let span = crate::snowflake_op_span!("wrapper_error", Some(self.telemetry_id));
        let _guard = span.enter();
        if let Some(ref identity) = self.identity {
            crate::telemetry::record_wrapper_identity_on_span(identity);
        }
        crate::telemetry::record_exception(exception_type, error_source);
    }
}

/// Which shape the PUT/GET result set should take.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum PutGetResultsetFlavor {
    #[default]
    Python,
    Odbc,
    Jdbc,
    NodeJs,
    DotNet,
}

/// Immutable behavioural presets declared by each wrapper (Python, ODBC, JDBC,
/// Node.js, .NET) at startup. These are **not** exposed to end users — they capture
/// compile-time / init-time differences between wrappers so that shared Rust
/// code can branch on them without hard-coding wrapper knowledge everywhere.
#[derive(Debug, Clone)]
pub struct WrapperPresets {
    /// Which wrapper is talking to core. Used during the transitional period
    /// where core still remaps wire aliases via
    /// `ParamRegistry::resolve_for`.
    pub configuration_flavor: Wrapper,
    pub put_get_resultset_flavor: PutGetResultsetFlavor,
    /// When true, PUT auto-detect mirrors legacy libsnowflakeclient
    /// behavior: (1) unsupported compression formats are silently
    /// treated as uncompressed instead of erroring, and (2) magic-byte
    /// detection consults a short-prefix table (2-byte gzip, 2-byte
    /// zlib mapped to `Deflate`, 4-byte snowflake brotli marker) ahead
    /// of the `infer` crate.
    pub legacy_odbc_compression_autodetect: bool,
    /// Default for PUT_FASTFAIL/GET_FASTFAIL when unset (mirrors old ODBC's
    /// connection-string attrs). `true` = fail-fast (abort on first error);
    /// `false` = collect-all (ODBC's default; failures become ERROR rows).
    pub put_get_fastfail_default: bool,
    /// Gzip level for PUT AUTO_COMPRESS when `put_compress_level` is unset or
    /// outside 0–9.
    pub put_compress_level_default: u32,
    /// When true, GET of a staged path that matches no object returns an empty
    /// result set (legacy snowflake-jdbc, ODBC and .NET). When false, it errors with
    /// `RemoteFileNotFound` (Python and core).
    pub legacy_empty_get_on_missing: bool,
    /// When true, the client `enablePutGet` property and the server
    /// `JDBC_ENABLE_PUT_GET` session parameter can disable PUT/GET (rejected
    /// before dispatch with "File transfers have been disabled."). Both flags
    /// are JDBC-specific; legacy Python and other drivers honor neither, so this
    /// stays false for them and the disable gate never fires.
    pub honor_put_get_disable: bool,
    /// When `true`, receiving `queryContext: { entries: null }` in a response
    /// clears the client-side query context cache. When `false`, null entries
    /// are treated as absent (cache unchanged). JDBC and ODBC keeps `false` to match
    /// the original driver behavior.
    pub clear_query_context_on_null_entries: bool,
    /// When true, `ALTER SESSION SET` assignments are parsed out of the
    /// submitted SQL and written to the session-parameter cache without waiting
    /// for the server to echo them, which keeps Python's `_session_parameters`
    /// proxy in sync for parameters the response omits. When false, the cache
    /// only ever reflects parameters a response carries.
    pub optimistic_alter_session_param_cache: bool,
    pub honor_scoped_temp_bind_stage: bool,
    /// Default when the `serialize_session_operations` connection parameter is unset.
    /// When true, one in-flight session operation per connection.
    pub serialize_session_operations: bool,
    /// When true, a login with pre-acquired session and master tokens proves the pair
    /// with a token-request RENEW, which costs a round-trip, rotates the pair, and
    /// reports the session id that telemetry entries carry. When false the pair is
    /// adopted as handed over: telemetry is sent without a session id, and a gone
    /// session surfaces on the first real request. Only Node.js sets this false, for `deserializeConnection`.
    pub validate_session_token: bool,
    /// Value of `use_proxy_env` when the caller and any connection profile leave it
    /// unset. Python and Node.js read `HTTP_PROXY` / `HTTPS_PROXY` / `NO_PROXY`.
    /// JDBC, ODBC, and the shared default do not.
    pub use_proxy_env_default: bool,
    /// Inactivity timeout for result chunk downloads when
    /// `chunk_download_read_timeout` is unset. When `Some`, an explicit
    /// `retry_timeout` overrides it; when `None`, chunk downloads have no
    /// inactivity timer and `retry_timeout` does not apply to them.
    pub chunk_download_read_timeout_default: Option<Duration>,
    pub log_in_without_unavailable_token_cache: bool,
    /// Whether a connection applies its `telemetry_flush_size` and
    /// `telemetry_flush_interval_ms` settings, flushing its buffered telemetry
    /// every interval so a mostly idle connection does not hold it until it
    /// closes. When false, buffered telemetry is sent only when the buffer
    /// reaches the default size or the connection closes. Only dotnet sets it.
    pub periodic_telemetry_flush: bool,
    /// Login method when the caller leaves `authenticator` unset, matching the precedence
    /// the wrapper's old driver gives a password over a private key.
    pub default_authenticator: DefaultAuthenticator,
    pub use_database_resolves_identifier: bool,
}

impl Default for WrapperPresets {
    /// Hand-written rather than derived: `#[derive(Default)]` would give
    /// `put_get_fastfail_default` `bool::default() == false`, flipping every
    /// wrapper but ODBC to collect-all by accident, and
    /// `put_compress_level_default` `u32::default() == 0` (store-only gzip).
    ///
    /// `configuration_flavor` is `Wrapper::Python`, so a wrapper resolving aliases
    /// under the Python flavor leaves its own scoped aliases in `sf_params_spec`
    /// inert. That covers [`Self::python`]. [`Self::dotnet`], [`Self::nodejs`],
    /// [`Self::odbc`] and [`Self::jdbc`] set their own flavors.
    fn default() -> Self {
        Self {
            configuration_flavor: Wrapper::Python,
            put_get_resultset_flavor: PutGetResultsetFlavor::default(),
            legacy_odbc_compression_autodetect: false,
            put_get_fastfail_default: true,
            put_compress_level_default: 9,
            legacy_empty_get_on_missing: false,
            honor_put_get_disable: false,
            clear_query_context_on_null_entries: true,
            optimistic_alter_session_param_cache: false,
            honor_scoped_temp_bind_stage: false,
            serialize_session_operations: false,
            validate_session_token: true,
            use_proxy_env_default: false,
            chunk_download_read_timeout_default: None,
            log_in_without_unavailable_token_cache: false,
            periodic_telemetry_flush: false,
            default_authenticator: DefaultAuthenticator::PreferKeyPair,
            use_database_resolves_identifier: false,
        }
    }
}

impl WrapperPresets {
    /// Presets for the Python connector.
    pub fn python() -> Self {
        Self {
            optimistic_alter_session_param_cache: true,
            honor_scoped_temp_bind_stage: true,
            use_proxy_env_default: true,
            chunk_download_read_timeout_default: Some(Duration::from_secs(
                DEFAULT_CHUNK_DOWNLOAD_READ_TIMEOUT_SECS,
            )),
            ..Self::default()
        }
    }

    /// Presets for the ODBC driver.
    pub fn odbc() -> Self {
        Self {
            configuration_flavor: Wrapper::Odbc,
            put_get_resultset_flavor: PutGetResultsetFlavor::Odbc,
            legacy_odbc_compression_autodetect: true,
            put_get_fastfail_default: false,
            put_compress_level_default: 6,
            legacy_empty_get_on_missing: true,
            clear_query_context_on_null_entries: false,
            serialize_session_operations: true,
            validate_session_token: true,
            chunk_download_read_timeout_default: Some(Duration::from_secs(
                DEFAULT_CHUNK_DOWNLOAD_READ_TIMEOUT_SECS,
            )),
            log_in_without_unavailable_token_cache: false,
            default_authenticator: DefaultAuthenticator::PreferPassword,
            use_database_resolves_identifier: false,
            ..Self::default()
        }
    }

    /// Presets for the JDBC bridge.
    pub fn jdbc() -> Self {
        Self {
            configuration_flavor: Wrapper::Jdbc,
            put_get_resultset_flavor: PutGetResultsetFlavor::Jdbc,
            legacy_empty_get_on_missing: true,
            honor_put_get_disable: true,
            clear_query_context_on_null_entries: false,
            put_compress_level_default: 6,
            chunk_download_read_timeout_default: Some(Duration::from_secs(
                DEFAULT_CHUNK_DOWNLOAD_READ_TIMEOUT_SECS,
            )),
            ..Self::default()
        }
    }

    /// Presets for the Node.js bridge.
    pub fn nodejs() -> Self {
        Self {
            configuration_flavor: Wrapper::NodeJs,
            put_get_resultset_flavor: PutGetResultsetFlavor::NodeJs,
            put_compress_level_default: 6,
            validate_session_token: false,
            use_proxy_env_default: true,
            chunk_download_read_timeout_default: Some(Duration::from_secs(
                DEFAULT_CHUNK_DOWNLOAD_READ_TIMEOUT_SECS,
            )),
            log_in_without_unavailable_token_cache: true,
            default_authenticator: DefaultAuthenticator::PreferPassword,
            ..Self::default()
        }
    }

    /// Presets for the dotnet wrapper.
    pub fn dotnet() -> Self {
        Self {
            configuration_flavor: Wrapper::DotNet,
            put_get_resultset_flavor: PutGetResultsetFlavor::DotNet,
            legacy_empty_get_on_missing: true,
            periodic_telemetry_flush: true,
            default_authenticator: DefaultAuthenticator::PreferPassword,
            log_in_without_unavailable_token_cache: true,
            use_database_resolves_identifier: true,
            ..Self::default()
        }
    }
}

/// Injection points for `DatabaseDriverV1`.
///
/// Each field is optional; `None` means "use the production default".
/// Add a new field (plus a default in `DatabaseDriverV1::new`) whenever
/// a new provider becomes injectable — call sites that use
/// `..Default::default()` won't need to change.
#[derive(Default)]
pub struct DriverProviders {
    pub fs: Option<Arc<dyn FsAdapter>>,
    /// `LogManager` instance created during logging initialization.
    /// Owns the `SdkTracerProvider`, `SessionRegistry`, and OS details.
    pub log_manager: Option<LogManager>,
    pub wrapper_presets: WrapperPresets,
    /// Inject a shared prompt-lock map so that multiple `DatabaseDriverV1`
    /// instances (each created by a separate `SnowflakeTestClient`) serialize
    /// interactive-auth prompts against the same lock entries.  Production code
    /// always uses `..Default::default()` and gets a fresh map.
    pub prompt_locks: Option<Arc<PromptLockMap>>,
    /// Inject a shared CRL manager so that multiple `DatabaseDriverV1`
    /// instances reuse the same worker and refresher. Production code always uses
    /// `..Default::default()` and gets a fresh manager.
    pub crl_manager: Option<CrlManager>,
    /// Inject a shared root-store provider so that multiple `DatabaseDriverV1`
    /// instances reuse one OS certificate load. Production code always uses
    /// `..Default::default()` and gets a fresh provider.
    pub root_store_provider: Option<RootStoreProvider>,
    /// Host-owned query/login transport. Production XP hosts register after
    /// construction via [`DatabaseDriverV1::register_xp_backend`].
    pub xp_backend: Option<Arc<dyn XpHost>>,
    /// When `None`, [`DatabaseDriverV1::with_providers`] reads
    /// [`crate::env_vars::SNOWFLAKE_RUNNING_INSIDE_XP`].
    pub running_inside_xp: Option<bool>,
    /// When `None`, [`DatabaseDriverV1::with_providers`] reads
    /// [`crate::env_vars::SNOWFLAKE_DISABLE_HTTP_CLIENT_CACHE`].
    pub disable_rest_client_cache: Option<bool>,
    /// Inject a token cache so a wrapper can store tokens outside the default
    /// keyring. Production code uses `None` and lazily constructs
    /// [`KeyringTokenCache`] on first [`DatabaseDriverV1::token_cache`] call.
    /// The protobuf C API selects a replacement through
    /// [`DatabaseDriverV1::set_token_cache_override`].
    pub token_cache: Option<Arc<dyn TokenCache>>,
    /// Inject a [`Governor`] so tests can use a private capacity and assert
    /// cross-driver sharing. Production (`None`) uses [`process_governor`].
    /// An explicit override isolates that driver from the default pool of
    /// this loaded `sf_core` image.
    pub governor: Option<Governor>,
}

pub struct DatabaseDriverV1 {
    pub(super) databases: HandleManager<Mutex<Database>>,
    pub(super) connections: HandleManager<Mutex<Connection>>,
    pub(super) statements: HandleManager<Mutex<Statement>>,
    pub(super) results: HandleManager<Mutex<ResultSet>>,
    /// Pending chunked uploads; see `stream_transfer::UploadStreamSession` for
    /// the registration/mutation/consumption lifecycle. `UploadStreamSession`
    /// carries its own interior `Mutex` around the growing buffer (its
    /// `conn_handle`/`sql` fields are set once and never mutated), so it is
    /// stored directly rather than double-wrapped.
    pub(super) upload_streams: HandleManager<UploadStreamSession>,
    /// Pending chunked downloads; see `stream_transfer::DownloadStream` for
    /// the registration/mutation/teardown lifecycle (`download_stream_begin`,
    /// `download_stream_chunk`, `download_stream_close`).
    pub(super) download_streams: HandleManager<DownloadStream>,
    token_cache: once_cell::sync::OnceCell<Arc<dyn TokenCache>>,
    token_cache_override: RwLock<Option<Arc<dyn TokenCache>>>,
    fs: Arc<dyn FsAdapter>,
    pub(super) platform_detector: PlatformDetector,
    log_manager: Option<LogManager>,
    pub(super) wrapper_presets: WrapperPresets,
    /// Process-global per-[`crate::token_cache::CacheKey`] prompt locks
    /// (scoped by idp, snowflake, username, role, and token_type).
    /// Shared across all connections on this driver instance.
    pub(crate) prompt_locks: Arc<PromptLockMap>,
    /// CRL manager shared across all connections on this driver instance.
    pub(crate) crl_manager: CrlManager,
    pub(crate) root_store_provider: RootStoreProvider,
    /// The REST client most recently built by a login without diagnostics,
    /// reused by a later login whose settings resolve to an equal spec.
    pub(crate) rest_client_slot: ClientSlot,
    pub(crate) xp_slot: Arc<XpSlot>,
    /// Process-wide (or test-injected) transfer admission scheduler. Default
    /// construction shares [`process_governor`] across all driver roots.
    pub(crate) governor: Governor,
}

impl Default for DatabaseDriverV1 {
    fn default() -> Self {
        Self::new()
    }
}

fn http_client_cache_disabled(override_setting: Option<bool>) -> bool {
    override_setting.unwrap_or_else(|| {
        crate::utils::env_flag(crate::env_vars::SNOWFLAKE_DISABLE_HTTP_CLIENT_CACHE)
    })
}

impl DatabaseDriverV1 {
    pub fn new() -> Self {
        Self::with_providers(DriverProviders::default())
    }

    pub fn with_providers(providers: DriverProviders) -> Self {
        // Pin the rustls crypto backend before anything can build an HTTP
        // client, so every connection this driver makes -- including telemetry
        // and CRL fetches that run ahead of the first query -- shares one
        // provider. See `tls::ensure_crypto_provider`.
        crate::tls::ensure_crypto_provider();

        let xp_slot = Arc::new(match providers.running_inside_xp {
            Some(inside) => XpSlot::new(inside, providers.xp_backend),
            None => XpSlot::from_env(providers.xp_backend),
        });
        crate::xp_backend::registry::install_c_registration_target(Arc::clone(&xp_slot));
        let root_store_provider = providers.root_store_provider.unwrap_or_default();
        let disable_http_client_cache =
            http_client_cache_disabled(providers.disable_rest_client_cache);
        if disable_http_client_cache {
            tracing::warn!("HTTP client cache disabled");
        } else {
            tracing::debug!(disabled = false, "resolved the HTTP client cache setting");
        }
        Self {
            databases: HandleManager::new(),
            connections: HandleManager::new(),
            statements: HandleManager::new(),
            results: HandleManager::new(),
            upload_streams: HandleManager::new(),
            download_streams: HandleManager::new(),
            token_cache: providers
                .token_cache
                .map(once_cell::sync::OnceCell::from)
                .unwrap_or_default(),
            token_cache_override: RwLock::new(None),
            fs: providers.fs.unwrap_or_else(|| Arc::new(RealFs)),
            platform_detector: PlatformDetector::new(DetectionConfig::new(
                root_store_provider.clone(),
            )),
            log_manager: providers.log_manager,
            wrapper_presets: providers.wrapper_presets,
            prompt_locks: providers
                .prompt_locks
                .unwrap_or_else(|| Arc::new(std::sync::Mutex::new(HashMap::new()))),
            crl_manager: providers.crl_manager.unwrap_or_default(),
            root_store_provider,
            rest_client_slot: ClientSlot::new(disable_http_client_cache),
            xp_slot,
            governor: providers.governor.unwrap_or_else(process_governor),
        }
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn register_xp_backend(
        &self,
        backend: Arc<dyn XpHost>,
    ) -> Result<(), crate::xp_backend::XpHostError> {
        self.xp_slot.register(backend)
    }

    #[cfg(any(test, feature = "test-utils"))]
    pub fn xp_backend(&self) -> Result<Option<&Arc<dyn XpHost>>, crate::xp_backend::XpHostError> {
        self.xp_slot.active()
    }

    /// Returns the session registry if telemetry was configured via `DriverProviders`.
    pub(super) fn telemetry_sessions(&self) -> Option<&SessionRegistry> {
        self.log_manager.as_ref().map(|lm| lm.telemetry_sessions())
    }

    pub(super) fn session_telemetry(&self) -> Option<&SessionTelemetry> {
        self.log_manager.as_ref().map(|lm| lm.telemetry())
    }

    pub(super) fn start_platform_detection_with(&self, params: &ParamStore) {
        if self.log_manager.is_some() {
            self.platform_detector.start_with(params);
        }
    }

    /// Resolve the telemetry id for a connection handle by reading
    /// `Connection::telemetry_id` under the connection mutex. Returns `None`
    /// when the handle is unknown, login has not completed, or the connection
    /// has been released.
    pub(crate) async fn telemetry_id_for_conn(&self, conn_handle: Handle) -> Option<u64> {
        let conn_ptr = self.connections.get_obj(conn_handle)?;
        let conn = conn_ptr.lock().await;
        conn.telemetry_id
    }

    /// Read both `telemetry_id` and `wrapper_identity` under a single lock guard,
    /// eliminating the TOCTOU window that exists when the two fields are fetched
    /// with separate awaits.
    #[cfg(feature = "protobuf")]
    pub(crate) async fn telemetry_id_and_identity_for_conn(
        &self,
        conn_handle: Handle,
    ) -> (Option<u64>, Option<WrapperIdentity>) {
        let Some(conn_ptr) = self.connections.get_obj(conn_handle) else {
            return (None, None);
        };
        let conn = conn_ptr.lock().await;
        (conn.telemetry_id, conn.wrapper_identity.clone())
    }

    /// `None` until login assigns the connection a telemetry id, so errors raised before or
    /// during login are never recorded.
    #[cfg(feature = "protobuf")]
    pub async fn wrapper_telemetry(&self, conn_handle: Handle) -> Option<WrapperTelemetry> {
        match self.telemetry_id_and_identity_for_conn(conn_handle).await {
            (Some(telemetry_id), identity) => Some(WrapperTelemetry {
                telemetry_id,
                identity,
            }),
            (None, _) => None,
        }
    }

    /// Records a `wrapper_error` event for an error the wrapper surfaced to its caller.
    #[cfg(feature = "protobuf")]
    pub async fn record_wrapper_error(
        &self,
        conn_handle: Handle,
        exception_type: &str,
        error_source: &str,
    ) {
        if let Some(telemetry) = self.wrapper_telemetry(conn_handle).await {
            telemetry.record_error(exception_type, error_source);
        }
    }

    /// Buffer the platform-detection report for `telemetry_id` when detection
    /// produced one, then flush the connection's buffered telemetry, that report
    /// included.
    pub(super) async fn flush_telemetry_connection(&self, telemetry_id: u64) {
        if let Some(telemetry) = self.session_telemetry() {
            self.platform_detector.report(telemetry, telemetry_id);
        }
        if let Some(ref lm) = self.log_manager {
            lm.flush_connection(telemetry_id).await;
        }
    }

    /// Forward one caller-produced telemetry entry to the core's in-band batch.
    /// No-ops when telemetry is unconfigured or the telemetry id is not yet known
    /// (login incomplete / handle released). Core owns batching, flush threshold,
    /// and egress.
    pub async fn telemetry_send_log(
        &self,
        conn_handle: Handle,
        message_json: String,
        timestamp_ms: i64,
    ) {
        tracing::debug!("telemetry_send_log: entry");
        let Some(lm) = self.log_manager.as_ref() else {
            tracing::debug!("telemetry_send_log: exit");
            return;
        };
        let Some(telemetry_id) = self.telemetry_id_for_conn(conn_handle).await else {
            tracing::debug!("telemetry_send_log: exit");
            return;
        };
        lm.telemetry()
            .add_log(telemetry_id, message_json, timestamp_ms);
        tracing::debug!("telemetry_send_log: exit");
    }

    /// Buffer a span the wrapper recorded itself alongside the core's own spans
    /// for this connection. No-ops under the same conditions as
    /// [`Self::telemetry_send_log`].
    #[cfg(feature = "protobuf")]
    pub async fn telemetry_send_span(
        &self,
        conn_handle: Handle,
        span: crate::telemetry::wrapper_span::WrapperSpan,
    ) {
        let Some(lm) = self.log_manager.as_ref() else {
            return;
        };
        let (telemetry_id, wrapper_identity) =
            self.telemetry_id_and_identity_for_conn(conn_handle).await;
        let Some(telemetry_id) = telemetry_id else {
            return;
        };
        lm.telemetry()
            .add_wrapper_span(telemetry_id, span.into_span_data(wrapper_identity.as_ref()));
    }

    pub fn token_cache(&self) -> Result<Arc<dyn TokenCache>, TokenCacheError> {
        let override_cache = self.token_cache_override.read_recover().clone();
        if let Some(cache) = override_cache {
            return Ok(cache);
        }
        self.token_cache
            .get_or_try_init(|| {
                KeyringTokenCache::new().map(|c| Arc::new(c) as Arc<dyn TokenCache>)
            })
            .map(Arc::clone)
    }

    pub fn set_token_cache_override(
        &self,
        cache: Option<Arc<dyn TokenCache>>,
    ) -> Option<Arc<dyn TokenCache>> {
        let mut guard = self.token_cache_override.write_recover();
        let previous = std::mem::replace(&mut *guard, cache);
        drop(guard);
        previous
    }

    pub fn fs_adapter(&self) -> Arc<dyn FsAdapter> {
        self.fs.clone()
    }

    pub fn os_details(&self) -> Option<&HashMap<String, String>> {
        self.log_manager
            .as_ref()
            .and_then(|lm| lm.os_details().as_ref())
    }

    /// Whether troubleshooting mode is currently active. Delegates to the
    /// `LogManager` if one was injected; returns `false` otherwise.
    pub fn is_troubleshooting(&self) -> bool {
        self.log_manager
            .as_ref()
            .is_some_and(|lm| lm.is_troubleshooting())
    }

    /// Resolved troubleshooting log directory when troubleshooting is active.
    /// Used as a fallback for `DiagnosticConfig::log_path`.
    pub(crate) fn troubleshooting_path(&self) -> Option<std::path::PathBuf> {
        self.log_manager
            .as_ref()
            .and_then(|lm| lm.troubleshooting_path())
    }

    /// Process-wide default for `log_query_text`, sourced from the
    /// `LogManager` if one was injected (e.g. parsed from `sf.odbc.ini` or the
    /// `[log]` TOML section). `None` means "no global default; let the param
    /// registry default win".
    pub(crate) fn log_query_text(&self) -> Option<bool> {
        self.log_manager.as_ref().and_then(|lm| lm.log_query_text())
    }

    /// Process-wide default for `log_query_parameters`. See
    /// [`Self::log_query_text`] for precedence semantics.
    pub(crate) fn log_query_parameters(&self) -> Option<bool> {
        self.log_manager
            .as_ref()
            .and_then(|lm| lm.log_query_parameters())
    }
}

pub(super) fn login_token_cache(
    cache: Result<Arc<dyn TokenCache>, TokenCacheError>,
    log_in_without_unavailable_cache: bool,
) -> Result<Option<Arc<dyn TokenCache>>, TokenCacheError> {
    match cache {
        Ok(cache) => Ok(Some(cache)),
        Err(error) if log_in_without_unavailable_cache => {
            tracing::warn!(error = %error, "Token cache is unavailable; logging in without it");
            Ok(None)
        }
        Err(error) => Err(error),
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{OnceLock, Weak};

    use super::*;
    use crate::token_cache::{CacheKey, UnsupportedPlatformSnafu};
    use crate::xp_backend::TestBackend;
    use opentelemetry::KeyValue;

    #[test]
    fn only_the_dotnet_preset_starts_a_periodic_telemetry_flush() {
        assert!(WrapperPresets::dotnet().periodic_telemetry_flush);
        for presets in [
            WrapperPresets::default(),
            WrapperPresets::python(),
            WrapperPresets::odbc(),
            WrapperPresets::jdbc(),
            WrapperPresets::nodejs(),
        ] {
            assert!(!presets.periodic_telemetry_flush);
        }
    }

    #[test]
    fn platform_detector_reuses_the_injected_root_store_provider() {
        let roots = RootStoreProvider::new();
        let driver = DatabaseDriverV1::with_providers(DriverProviders {
            root_store_provider: Some(roots.clone()),
            ..Default::default()
        });
        assert!(
            roots.ptr_eq(&driver.root_store_provider),
            "the driver keeps the injected root-store provider"
        );
        assert!(
            roots.ptr_eq(driver.platform_detector.root_store_provider()),
            "platform detection uses the driver's root-store provider"
        );
    }

    #[test]
    fn environment_variable_disables_the_rest_client_cache_only_without_an_override() {
        let var = crate::env_vars::SNOWFLAKE_DISABLE_HTTP_CLIENT_CACHE;
        temp_env::with_var(var, Some("true"), || {
            assert!(http_client_cache_disabled(None));
            assert!(!http_client_cache_disabled(Some(false)));
        });
        temp_env::with_var_unset(var, || {
            assert!(!http_client_cache_disabled(None));
            assert!(http_client_cache_disabled(Some(true)));
        });
    }

    fn wrapper_identity(language_compiler: Option<&str>) -> WrapperIdentity {
        WrapperIdentity {
            driver_name: "snowflake-connector-python".to_string(),
            driver_version: "3.0.0".to_string(),
            language_runtime: "CPython".to_string(),
            language_version: "3.12.0".to_string(),
            language_compiler: language_compiler.map(str::to_string),
            release_type: None,
            application_path: None,
        }
    }

    fn wrapper_span() -> crate::telemetry::wrapper_span::WrapperSpan {
        crate::telemetry::wrapper_span::WrapperSpan {
            name: "ExecuteScalar".to_string(),
            scope: String::new(),
            start_unix_nanos: 1,
            end_unix_nanos: 2,
            status: opentelemetry::trace::Status::Unset,
            attributes: vec![opentelemetry::KeyValue::new(
                crate::telemetry::TELEMETRY_ID_FIELD,
                "999",
            )],
            events: vec![],
        }
    }

    async fn driver_with_connection(
        telemetry_id: Option<u64>,
        identity: Option<WrapperIdentity>,
    ) -> (DatabaseDriverV1, Handle) {
        let lm =
            crate::logging::LogManager::with_none_subscriber(Arc::new(crate::fs_adapter::RealFs));
        let driver = DatabaseDriverV1::with_providers(DriverProviders {
            log_manager: Some(lm),
            ..Default::default()
        });
        let handle = driver.connection_new();
        let conn_ptr = driver.connections.get_obj(handle).unwrap();
        let mut conn = conn_ptr.lock().await;
        conn.telemetry_id = telemetry_id;
        conn.wrapper_identity = identity;
        drop(conn);
        if let Some(id) = telemetry_id {
            driver
                .telemetry_sessions()
                .unwrap()
                .write()
                .unwrap()
                .insert(
                    id,
                    crate::telemetry::session_telemetry::tests::exporter_session(
                        "http://127.0.0.1:1",
                    ),
                );
        }
        (driver, handle)
    }

    fn register_telemetry_session(driver: &DatabaseDriverV1, telemetry_id: u64) {
        let session = crate::crl::disconnected_session_telemetry(telemetry_id)
            .sessions()
            .read_recover()
            .get(&telemetry_id)
            .cloned()
            .unwrap();
        driver
            .telemetry_sessions()
            .unwrap()
            .write_recover()
            .insert(telemetry_id, session);
    }

    async fn driver_with_registered_connection(
        identity: Option<WrapperIdentity>,
    ) -> (DatabaseDriverV1, Handle) {
        let (driver, handle) = driver_with_connection(Some(7), identity).await;
        register_telemetry_session(&driver, 7);
        (driver, handle)
    }

    fn telemetry(driver: &DatabaseDriverV1) -> &SessionTelemetry {
        driver.session_telemetry().unwrap()
    }

    #[tokio::test]
    async fn telemetry_send_span_buffers_the_span_with_wrapper_identity() {
        let (driver, handle) =
            driver_with_registered_connection(Some(wrapper_identity(Some("MSVC")))).await;

        driver.telemetry_send_span(handle, wrapper_span()).await;

        let spans = telemetry(&driver).buffered_spans(7);
        assert_eq!(spans.len(), 1);
        assert_eq!(
            spans[0].attributes,
            vec![
                KeyValue::new("service.name", "snowflake-connector-python"),
                KeyValue::new("service.version", "3.0.0"),
                KeyValue::new("process.runtime.name", "CPython"),
                KeyValue::new("process.runtime.version", "3.12.0"),
                KeyValue::new("process.runtime.compiler", "MSVC"),
                KeyValue::new("event_kind", "span"),
            ],
            "the wrapper-supplied telemetry id is dropped"
        );
    }

    #[tokio::test]
    async fn telemetry_send_span_omits_compiler_when_identity_has_none() {
        let (driver, handle) =
            driver_with_registered_connection(Some(wrapper_identity(None))).await;

        driver.telemetry_send_span(handle, wrapper_span()).await;

        let spans = telemetry(&driver).buffered_spans(7);
        assert!(
            spans[0]
                .attributes
                .iter()
                .all(|kv| kv.key.as_str() != "process.runtime.compiler"),
            "no compiler attribute is sent when the identity has no compiler"
        );
    }

    #[tokio::test]
    async fn telemetry_send_span_without_wrapper_identity_sends_no_identity_attributes() {
        let (driver, handle) = driver_with_registered_connection(None).await;

        driver.telemetry_send_span(handle, wrapper_span()).await;

        assert_eq!(
            telemetry(&driver).buffered_spans(7)[0].attributes,
            vec![KeyValue::new("event_kind", "span")]
        );
    }

    #[tokio::test]
    async fn telemetry_send_span_is_dropped_without_a_connection_telemetry_id() {
        let (driver, handle) = driver_with_connection(None, None).await;
        register_telemetry_session(&driver, 999);

        driver.telemetry_send_span(handle, wrapper_span()).await;

        assert_eq!(
            telemetry(&driver).buffered_record_count(),
            0,
            "the wrapper-supplied telemetry id is not used for routing"
        );
    }

    #[tokio::test]
    async fn connection_release_unregisters_telemetry_and_stops_periodic_flush() {
        let (driver, handle) = driver_with_periodic_flush().await;

        driver.connection_release(handle).unwrap();

        assert_telemetry_unregistered(&driver, handle.id);
    }

    #[tokio::test]
    async fn unregister_telemetry_stops_periodic_flush() {
        let (driver, handle) = driver_with_periodic_flush().await;

        driver.unregister_telemetry(handle.id);
        assert_telemetry_unregistered(&driver, handle.id);
    }

    async fn driver_with_periodic_flush() -> (DatabaseDriverV1, Handle) {
        let (driver, handle) = driver_with_connection(None, None).await;
        let telemetry_id = handle.id;
        driver
            .connections
            .get_obj(handle)
            .unwrap()
            .lock()
            .await
            .telemetry_id = Some(telemetry_id);
        driver
            .telemetry_sessions()
            .unwrap()
            .write()
            .unwrap()
            .insert(
                telemetry_id,
                crate::telemetry::session_telemetry::tests::exporter_session("http://127.0.0.1:1"),
            );
        let telemetry = driver.session_telemetry().unwrap();
        telemetry.register_connection_for_periodic_flush(
            telemetry_id,
            crate::telemetry::flush_config::TelemetryFlushConfig {
                size: 100,
                interval: Duration::from_secs(3600),
            },
        );
        assert!(telemetry.has_periodic_flush(telemetry_id));
        (driver, handle)
    }

    fn assert_telemetry_unregistered(driver: &DatabaseDriverV1, telemetry_id: u64) {
        assert!(
            !driver
                .telemetry_sessions()
                .unwrap()
                .read()
                .unwrap()
                .contains_key(&telemetry_id)
        );
        assert!(
            !driver
                .session_telemetry()
                .unwrap()
                .has_periodic_flush(telemetry_id)
        );
    }

    #[tokio::test]
    async fn telemetry_send_span_is_dropped_after_the_connection_deregisters() {
        let (driver, handle) = driver_with_registered_connection(None).await;
        driver
            .telemetry_sessions()
            .unwrap()
            .write_recover()
            .remove(&7);

        driver.telemetry_send_span(handle, wrapper_span()).await;

        assert_eq!(telemetry(&driver).buffered_record_count(), 0);
    }

    #[tokio::test]
    async fn platform_detection_stays_idle_without_a_log_manager() {
        let driver = DatabaseDriverV1::new();
        driver.start_platform_detection_with(&ParamStore::new());
        assert!(
            !driver.platform_detector.has_started(),
            "detection starts only when a LogManager can receive the result"
        );
    }

    #[test]
    fn token_cache_lazy_init_succeeds() {
        let driver = DatabaseDriverV1::new();
        let result = driver.token_cache();
        assert!(
            result.is_ok(),
            "token_cache() should succeed: {:?}",
            result.err()
        );
    }

    #[test]
    fn token_cache_returns_same_instance() {
        let driver = DatabaseDriverV1::new();
        let first = driver.token_cache().expect("first call failed");
        let second = driver.token_cache().expect("second call failed");
        assert!(
            Arc::ptr_eq(&first, &second),
            "token_cache() should return the same instance on repeated calls"
        );
    }

    #[test]
    fn token_cache_returns_injected_instance() {
        use crate::token_cache::{CacheKey, TokenType, build_cache_key};
        use std::collections::HashMap;
        use std::sync::Mutex;

        struct StubTokenCache {
            store: Mutex<HashMap<String, String>>,
        }

        impl TokenCache for StubTokenCache {
            fn add_token(&self, key: &CacheKey, token_value: &str) -> Result<(), TokenCacheError> {
                self.store
                    .lock()
                    .unwrap()
                    .insert(build_cache_key(key), token_value.to_string());
                Ok(())
            }

            fn remove_token(&self, key: &CacheKey) -> Result<(), TokenCacheError> {
                self.store.lock().unwrap().remove(&build_cache_key(key));
                Ok(())
            }

            fn get_token(&self, key: &CacheKey) -> Result<Option<String>, TokenCacheError> {
                Ok(self
                    .store
                    .lock()
                    .unwrap()
                    .get(&build_cache_key(key))
                    .cloned())
            }
        }

        let injected: Arc<dyn TokenCache> = Arc::new(StubTokenCache {
            store: Mutex::new(HashMap::new()),
        });
        let driver = DatabaseDriverV1::with_providers(DriverProviders {
            token_cache: Some(Arc::clone(&injected)),
            ..Default::default()
        });

        let first = driver
            .token_cache()
            .expect("injected cache should be available");
        assert!(
            Arc::ptr_eq(&first, &injected),
            "token_cache() should return the injected instance, not KeyringTokenCache"
        );

        let key = CacheKey {
            token_type: TokenType::MfaToken,
            idp: String::new(),
            snowflake: "acct.snowflakecomputing.com".into(),
            username: "test_user".into(),
            role: String::new(),
        };
        first
            .add_token(&key, "mfa-token")
            .expect("add through injected cache");
        assert_eq!(
            first
                .get_token(&key)
                .expect("get through injected cache")
                .as_deref(),
            Some("mfa-token")
        );
        first
            .remove_token(&key)
            .expect("remove through injected cache");
        assert_eq!(
            first.get_token(&key).expect("get after remove").as_deref(),
            None
        );

        let second = driver.token_cache().expect("second call failed");
        assert!(
            Arc::ptr_eq(&first, &second),
            "repeated token_cache() calls should keep returning the injected instance"
        );
    }

    #[test]
    fn crl_manager_lazy_init_succeeds() {
        let driver = DatabaseDriverV1::new();
        let worker = driver.crl_manager.worker();
        assert!(Arc::strong_count(&worker) >= 1);
    }

    #[test]
    fn crl_manager_returns_same_instance() {
        let driver = DatabaseDriverV1::new();
        let first = driver.crl_manager.worker();
        let second = driver.crl_manager.worker();
        assert!(
            Arc::ptr_eq(&first, &second),
            "worker() on one manager returns the same handle"
        );
    }

    #[test]
    fn drivers_share_a_crl_manager_only_when_one_is_injected() {
        let left = DatabaseDriverV1::new();
        let right = DatabaseDriverV1::new();
        assert!(
            !Arc::ptr_eq(&left.crl_manager.worker(), &right.crl_manager.worker()),
            "two drivers must not share a CRL worker"
        );

        let owned = DatabaseDriverV1::new();
        let cache = owned
            .crl_manager
            .cache(memory_crl_config(), &owned.root_store_provider.snapshot())
            .expect("cache");
        cache.wait_for_scheduler(true);
        drop(owned);
        cache.wait_for_scheduler(false);

        let shared = CrlManager::new();
        let injected_left = DatabaseDriverV1::with_providers(DriverProviders {
            crl_manager: Some(shared.clone()),
            ..Default::default()
        });
        let injected_right = DatabaseDriverV1::with_providers(DriverProviders {
            crl_manager: Some(shared.clone()),
            ..Default::default()
        });
        assert!(
            Arc::ptr_eq(
                &injected_left.crl_manager.worker(),
                &injected_right.crl_manager.worker()
            ),
            "drivers given the same manager must share one CRL worker"
        );
        let shared_cache = injected_left
            .crl_manager
            .cache(
                memory_crl_config(),
                &injected_left.root_store_provider.snapshot(),
            )
            .expect("shared cache");
        shared_cache.wait_for_scheduler(true);
        drop(injected_left);
        assert!(
            shared_cache.scheduler_is_published(),
            "a remaining driver must keep crl-refresh running"
        );
        drop(injected_right);
        assert!(
            shared_cache.scheduler_is_published(),
            "the injected manager must keep crl-refresh running after both drivers drop"
        );
        drop(shared);
        shared_cache.wait_for_scheduler(false);
    }

    fn memory_crl_config() -> crate::crl::config::CrlConfig {
        crate::crl::config::CrlConfig {
            enable_memory_caching: true,
            enable_disk_caching: false,
            ..crate::crl::config::CrlConfig::default()
        }
    }

    #[test]
    fn driver_state_is_send_and_sync() {
        fn assert_send_sync<T: Send + Sync>() {}
        assert_send_sync::<DatabaseDriverV1>();
    }

    #[test]
    fn only_jdbc_honors_put_get_disable() {
        // The `enablePutGet` client property and `JDBC_ENABLE_PUT_GET` server
        // param are JDBC-specific; only the JDBC preset opts the shared gate in.
        assert!(WrapperPresets::jdbc().honor_put_get_disable);
        assert!(!WrapperPresets::python().honor_put_get_disable);
        assert!(!WrapperPresets::odbc().honor_put_get_disable);
        assert!(!WrapperPresets::default().honor_put_get_disable);
    }

    #[test]
    fn only_python_honors_scoped_temp_bind_stage() {
        assert!(WrapperPresets::python().honor_scoped_temp_bind_stage);
        assert!(!WrapperPresets::jdbc().honor_scoped_temp_bind_stage);
        assert!(!WrapperPresets::odbc().honor_scoped_temp_bind_stage);
        assert!(!WrapperPresets::nodejs().honor_scoped_temp_bind_stage);
        assert!(!WrapperPresets::default().honor_scoped_temp_bind_stage);
    }

    #[test]
    fn session_rpc_serialization_follows_wrapper() {
        assert!(!WrapperPresets::default().serialize_session_operations);
        assert!(!WrapperPresets::python().serialize_session_operations);
        assert!(!WrapperPresets::jdbc().serialize_session_operations);
        assert!(!WrapperPresets::nodejs().serialize_session_operations);
        assert!(WrapperPresets::odbc().serialize_session_operations);
    }

    #[test]
    fn put_compress_level_default_follows_wrapper() {
        assert_eq!(WrapperPresets::odbc().put_compress_level_default, 6);
        assert_eq!(WrapperPresets::python().put_compress_level_default, 9);
        assert_eq!(WrapperPresets::jdbc().put_compress_level_default, 6);
        assert_eq!(WrapperPresets::nodejs().put_compress_level_default, 6);
        assert_eq!(WrapperPresets::default().put_compress_level_default, 9);
    }

    #[test]
    fn default_authenticator_follows_wrapper() {
        use DefaultAuthenticator::{PreferKeyPair, PreferPassword};
        assert_eq!(
            WrapperPresets::default().default_authenticator,
            PreferKeyPair
        );
        assert_eq!(
            WrapperPresets::python().default_authenticator,
            PreferKeyPair
        );
        assert_eq!(WrapperPresets::jdbc().default_authenticator, PreferKeyPair);
        assert_eq!(
            WrapperPresets::nodejs().default_authenticator,
            PreferPassword
        );
        assert_eq!(WrapperPresets::odbc().default_authenticator, PreferPassword);
        assert_eq!(
            WrapperPresets::dotnet().default_authenticator,
            PreferPassword
        );
    }

    #[test]
    fn nodejs_resolves_options_as_nodejs() {
        assert_eq!(
            WrapperPresets::nodejs().configuration_flavor,
            Wrapper::NodeJs
        );
    }

    #[test]
    fn dotnet_resolves_options_as_dotnet() {
        assert_eq!(
            WrapperPresets::dotnet().configuration_flavor,
            Wrapper::DotNet
        );
    }

    #[test]
    fn use_proxy_env_default_follows_wrapper() {
        assert!(WrapperPresets::python().use_proxy_env_default);
        assert!(WrapperPresets::nodejs().use_proxy_env_default);
        assert!(!WrapperPresets::jdbc().use_proxy_env_default);
        assert!(!WrapperPresets::odbc().use_proxy_env_default);
        assert!(!WrapperPresets::default().use_proxy_env_default);
    }

    #[test]
    fn only_nodejs_adopts_session_tokens_unvalidated() {
        assert!(!WrapperPresets::nodejs().validate_session_token);
        assert!(WrapperPresets::python().validate_session_token);
        assert!(WrapperPresets::odbc().validate_session_token);
        assert!(WrapperPresets::jdbc().validate_session_token);
        assert!(WrapperPresets::default().validate_session_token);
    }

    #[test]
    fn odbc_jdbc_and_dotnet_return_empty_get_on_missing() {
        assert!(WrapperPresets::jdbc().legacy_empty_get_on_missing);
        assert!(WrapperPresets::odbc().legacy_empty_get_on_missing);
        assert!(WrapperPresets::dotnet().legacy_empty_get_on_missing);
        assert!(!WrapperPresets::python().legacy_empty_get_on_missing);
        assert!(!WrapperPresets::default().legacy_empty_get_on_missing);
    }

    #[test]
    fn chunk_download_idle_timeout_default_follows_wrapper() {
        assert_eq!(
            WrapperPresets::jdbc().chunk_download_read_timeout_default,
            Some(Duration::from_secs(30))
        );
        assert_eq!(
            WrapperPresets::python().chunk_download_read_timeout_default,
            Some(Duration::from_secs(30))
        );
        assert_eq!(
            WrapperPresets::odbc().chunk_download_read_timeout_default,
            Some(Duration::from_secs(30))
        );
        assert_eq!(
            WrapperPresets::nodejs().chunk_download_read_timeout_default,
            Some(Duration::from_secs(30))
        );
        assert_eq!(
            WrapperPresets::default().chunk_download_read_timeout_default,
            None
        );
    }

    #[test]
    fn dotnet_chunk_download_timeout_is_unset_by_default() {
        assert_eq!(
            WrapperPresets::dotnet().chunk_download_read_timeout_default,
            None
        );
    }

    #[test]
    fn xp_mode_without_backend_fails_closed() {
        let driver = DatabaseDriverV1::with_providers(DriverProviders {
            running_inside_xp: Some(true),
            ..Default::default()
        });
        let err = match driver.xp_backend() {
            Err(err) => err,
            Ok(_) => panic!("XP mode should require a backend"),
        };
        assert_eq!(err.code, crate::xp_backend::error_codes::NOT_REGISTERED);
    }

    #[test]
    fn http_mode_has_no_backend() {
        let driver = DatabaseDriverV1::with_providers(DriverProviders {
            running_inside_xp: Some(false),
            ..Default::default()
        });
        assert!(driver.xp_backend().unwrap().is_none());
    }

    #[test]
    fn injected_backend_is_active_in_xp() {
        let backend: Arc<dyn XpHost> = Arc::new(TestBackend);
        let driver = DatabaseDriverV1::with_providers(DriverProviders {
            running_inside_xp: Some(true),
            xp_backend: Some(Arc::clone(&backend)),
            ..Default::default()
        });
        let active = match driver.xp_backend() {
            Ok(Some(active)) => active,
            Ok(None) => panic!("XP mode should use the backend"),
            Err(err) => panic!("registered backend should be active: {err}"),
        };
        assert!(Arc::ptr_eq(active, &backend));
    }

    #[test]
    fn register_xp_backend_attaches_after_construction() {
        let driver = DatabaseDriverV1::with_providers(DriverProviders {
            running_inside_xp: Some(true),
            ..Default::default()
        });
        let backend: Arc<dyn XpHost> = Arc::new(TestBackend);
        driver
            .register_xp_backend(Arc::clone(&backend))
            .expect("registration should succeed");
        let active = match driver.xp_backend() {
            Ok(Some(active)) => active,
            Ok(None) => panic!("XP mode should use the backend"),
            Err(err) => panic!("registered backend should be active: {err}"),
        };
        assert!(Arc::ptr_eq(active, &backend));
    }

    #[tokio::test]
    async fn connection_new_shares_the_driver_slot() {
        let backend: Arc<dyn XpHost> = Arc::new(TestBackend);
        let driver = DatabaseDriverV1::with_providers(DriverProviders {
            running_inside_xp: Some(true),
            xp_backend: Some(Arc::clone(&backend)),
            ..Default::default()
        });
        let handle = driver.connection_new();
        let conn = driver.connections.get_obj(handle).unwrap();
        let conn = conn.lock().await;
        let active = match conn.xp_slot.active() {
            Ok(Some(active)) => active,
            Ok(None) => panic!("XP mode should use the backend"),
            Err(err) => panic!("connection should see the driver backend: {err}"),
        };
        assert!(Arc::ptr_eq(active, &backend));
    }

    #[test]
    fn default_drivers_share_process_governor() {
        let a = DatabaseDriverV1::new();
        let b = DatabaseDriverV1::new();
        assert!(
            Governor::ptr_eq(&a.governor, &b.governor),
            "default DatabaseDriverV1 roots must share process_governor()"
        );
        assert!(Governor::ptr_eq(&a.governor, &process_governor()));
    }

    #[test]
    fn injected_governor_is_shared_across_driver_roots() {
        let governor = Governor::try_with_capacity(3).expect("test capacity");
        let a = DatabaseDriverV1::with_providers(DriverProviders {
            governor: Some(governor.clone()),
            ..DriverProviders::default()
        });
        let b = DatabaseDriverV1::with_providers(DriverProviders {
            governor: Some(governor.clone()),
            ..DriverProviders::default()
        });
        assert!(Governor::ptr_eq(&a.governor, &governor));
        assert!(Governor::ptr_eq(&a.governor, &b.governor));
        assert_eq!(a.governor.capacity(), Some(3));
    }

    struct EmptyTokenCache;

    impl TokenCache for EmptyTokenCache {
        fn add_token(&self, _key: &CacheKey, _token_value: &str) -> Result<(), TokenCacheError> {
            Ok(())
        }

        fn remove_token(&self, _key: &CacheKey) -> Result<(), TokenCacheError> {
            Ok(())
        }

        fn get_token(&self, _key: &CacheKey) -> Result<Option<String>, TokenCacheError> {
            Ok(None)
        }
    }

    fn driver_with_default_cache(default: &Arc<dyn TokenCache>) -> DatabaseDriverV1 {
        DatabaseDriverV1::with_providers(DriverProviders {
            token_cache: Some(Arc::clone(default)),
            ..Default::default()
        })
    }

    #[test]
    fn should_return_override_instead_of_default_token_cache() {
        let default: Arc<dyn TokenCache> = Arc::new(EmptyTokenCache);
        let custom: Arc<dyn TokenCache> = Arc::new(EmptyTokenCache);
        let driver = driver_with_default_cache(&default);

        driver.set_token_cache_override(Some(Arc::clone(&custom)));

        let cache = driver.token_cache().unwrap();
        assert!(Arc::ptr_eq(&cache, &custom));
    }

    #[test]
    fn should_return_default_token_cache_after_override_is_cleared() {
        let default: Arc<dyn TokenCache> = Arc::new(EmptyTokenCache);
        let driver = driver_with_default_cache(&default);
        driver.set_token_cache_override(Some(Arc::new(EmptyTokenCache)));

        driver.set_token_cache_override(None);

        let cache = driver.token_cache().unwrap();
        assert!(Arc::ptr_eq(&cache, &default));
    }

    struct DropProbe {
        driver: Arc<OnceLock<Weak<DatabaseDriverV1>>>,
        lock_free_on_drop: Arc<AtomicBool>,
    }

    impl Drop for DropProbe {
        fn drop(&mut self) {
            let free = self
                .driver
                .get()
                .and_then(Weak::upgrade)
                .is_some_and(|driver| driver.token_cache_override.try_write().is_ok());
            self.lock_free_on_drop.store(free, Ordering::Relaxed);
        }
    }

    impl TokenCache for DropProbe {
        fn add_token(&self, _key: &CacheKey, _token_value: &str) -> Result<(), TokenCacheError> {
            Ok(())
        }

        fn remove_token(&self, _key: &CacheKey) -> Result<(), TokenCacheError> {
            Ok(())
        }

        fn get_token(&self, _key: &CacheKey) -> Result<Option<String>, TokenCacheError> {
            Ok(None)
        }
    }

    #[test]
    fn should_drop_replaced_override_after_releasing_the_lock() {
        let slot = Arc::new(OnceLock::new());
        let freed = Arc::new(AtomicBool::new(false));
        let driver = Arc::new(DatabaseDriverV1::new());
        assert!(slot.set(Arc::downgrade(&driver)).is_ok());
        driver.set_token_cache_override(Some(Arc::new(DropProbe {
            driver: Arc::clone(&slot),
            lock_free_on_drop: Arc::clone(&freed),
        })));

        driver.set_token_cache_override(None);

        assert!(freed.load(Ordering::Relaxed));
    }

    #[test]
    fn should_fail_login_when_default_token_cache_is_unavailable() {
        let result = login_token_cache(UnsupportedPlatformSnafu.fail(), false);

        assert!(matches!(
            result,
            Err(TokenCacheError::UnsupportedPlatform { .. })
        ));
    }

    #[test]
    fn should_log_in_without_token_cache_when_preset_allows_it() {
        let result = login_token_cache(UnsupportedPlatformSnafu.fail(), true);

        assert!(matches!(result, Ok(None)));
    }

    #[test]
    fn should_log_in_without_unavailable_token_cache_for_nodejs_and_dotnet() {
        assert!(WrapperPresets::nodejs().log_in_without_unavailable_token_cache);
        assert!(WrapperPresets::dotnet().log_in_without_unavailable_token_cache);
        assert!(!WrapperPresets::python().log_in_without_unavailable_token_cache);
        assert!(!WrapperPresets::default().log_in_without_unavailable_token_cache);
        assert!(!WrapperPresets::odbc().log_in_without_unavailable_token_cache);
        assert!(!WrapperPresets::jdbc().log_in_without_unavailable_token_cache);
    }

    #[test]
    fn should_resolve_use_database_name_as_identifier_only_for_dotnet() {
        assert!(WrapperPresets::dotnet().use_database_resolves_identifier);
        assert!(!WrapperPresets::python().use_database_resolves_identifier);
        assert!(!WrapperPresets::default().use_database_resolves_identifier);
        assert!(!WrapperPresets::odbc().use_database_resolves_identifier);
        assert!(!WrapperPresets::jdbc().use_database_resolves_identifier);
        assert!(!WrapperPresets::nodejs().use_database_resolves_identifier);
    }
}
