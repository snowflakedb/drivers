use crate::config::ConfigError;
use crate::config::param_names;
use crate::config::settings::Settings;
use chrono::Duration;
use std::path::PathBuf;

/// Maximum CRL download size in bytes.
pub const DEFAULT_CRL_DOWNLOAD_MAX_SIZE_BYTES: usize = 20 * 1024 * 1024; // 20 MB

/// Default max cache age, in seconds.
pub const DEFAULT_CRL_VALIDITY_TIME_SECS: i64 = 24 * 60 * 60;

/// Default delay, in seconds, before an expired CRL is purged from disk (kept
/// for debuggability). Matches the old Python driver and the design doc (7 days).
pub const DEFAULT_CRL_ON_DISK_CACHE_REMOVAL_DELAY_SECS: i64 = 7 * 24 * 60 * 60;

/// Default interval, in seconds, between background CRL cache cleanup passes.
pub const DEFAULT_CRL_CACHE_CLEANUP_INTERVAL_SECS: i64 = 60 * 60;

/// Shortest delay before a background CRL refresh, and the remaining lifetime at
/// or below which a cached CRL is no longer scheduled.
pub(crate) const MIN_REFRESH_RETRY: std::time::Duration = std::time::Duration::from_secs(60);

#[derive(Debug, Clone, PartialEq, Default)]
pub enum CertRevocationCheckMode {
    /// Default - disables CRL checking (TLS handshake still in place)
    #[default]
    Disabled,
    /// Fails the connection if certificate is revoked or there is other revocation status check issue
    Enabled,
    /// Fails the request for revoked certificate only. In case of any other problems
    /// (like connection issues with CRL endpoints, CRL parsing errors etc) assumes
    /// that the certificate is not revoked and allows to connect.
    Advisory,
}

#[derive(Debug, Clone)]
pub struct CrlConfig {
    pub check_mode: CertRevocationCheckMode,
    pub enable_disk_caching: bool,
    pub enable_memory_caching: bool,
    /// On-disk CRL cache directory. `None` means [`CrlConfig::default_cache_dir`].
    /// Inside a `CrlCache` this is the resolved directory and `None` means no disk cache.
    pub cache_dir: Option<PathBuf>,
    pub allow_certificates_without_crl_url: bool,
    /// Maximum number of bytes to download for a single CRL before aborting.
    pub max_download_size: usize,
    /// Maximum age of a cached CRL (in memory or on disk) before it must be
    /// re-fetched, regardless of the CRL's own `nextUpdate`.
    pub validity_time: Duration,
    /// How long an expired CRL is retained on disk (past its `nextUpdate`)
    /// before the background cleaner removes it.
    pub on_disk_cache_removal_delay: Duration,
    /// Interval between background cache cleanup passes.
    pub cache_cleanup_interval: Duration,
    /// Whether the background cache cleanup runs at all.
    pub cache_start_cleanup: bool,
    /// Skip verification that on-disk cache files/dir are owner-only (0600/0700).
    pub unsafe_skip_file_permissions_check: bool,
    pub http_timeout: Duration,
    pub connection_timeout: Duration,
    #[cfg(test)]
    pub(crate) min_refresh_retry: std::time::Duration,
}

impl Default for CrlConfig {
    fn default() -> Self {
        Self {
            check_mode: CertRevocationCheckMode::Disabled,
            enable_disk_caching: true,
            enable_memory_caching: true,
            cache_dir: None,
            allow_certificates_without_crl_url: false,
            max_download_size: DEFAULT_CRL_DOWNLOAD_MAX_SIZE_BYTES,
            validity_time: Duration::seconds(DEFAULT_CRL_VALIDITY_TIME_SECS),
            on_disk_cache_removal_delay: Duration::seconds(
                DEFAULT_CRL_ON_DISK_CACHE_REMOVAL_DELAY_SECS,
            ),
            cache_cleanup_interval: Duration::seconds(DEFAULT_CRL_CACHE_CLEANUP_INTERVAL_SECS),
            cache_start_cleanup: false,
            unsafe_skip_file_permissions_check: false,
            http_timeout: Duration::seconds(10),
            connection_timeout: Duration::seconds(10),
            #[cfg(test)]
            min_refresh_retry: MIN_REFRESH_RETRY,
        }
    }
}

impl CrlConfig {
    #[cfg(test)]
    pub(crate) fn min_refresh_retry(&self) -> std::time::Duration {
        self.min_refresh_retry
    }

    #[cfg(not(test))]
    pub(crate) fn min_refresh_retry(&self) -> std::time::Duration {
        MIN_REFRESH_RETRY
    }

    pub fn default_cache_dir() -> Option<PathBuf> {
        dirs::cache_dir().map(|mut p| {
            p.push("snowflake");
            p.push("crls");
            p
        })
    }

    /// Uses `default` only when disk caching is on and no `cache_dir` is set.
    pub(crate) fn with_resolved_cache_dir(mut self, default: Option<PathBuf>) -> Self {
        self.cache_dir = if self.enable_disk_caching {
            self.cache_dir.take().or(default)
        } else {
            None
        };
        self.enable_disk_caching = self.cache_dir.is_some();
        self
    }

    pub fn from_settings(settings: &dyn Settings) -> Result<Self, ConfigError> {
        let check_mode = match settings.get_string(param_names::CRL_CHECK_MODE).as_deref() {
            Some("0") | Some("DISABLED") | None => CertRevocationCheckMode::Disabled,
            Some("1") | Some("ENABLED") => CertRevocationCheckMode::Enabled,
            Some("2") | Some("ADVISORY") => CertRevocationCheckMode::Advisory,
            Some(other) => {
                tracing::warn!("Unknown crl_check_mode: {other}, using DISABLED");
                CertRevocationCheckMode::Disabled
            }
        };
        let enable_disk_caching = settings.get_bool_or(param_names::CRL_ENABLE_DISK_CACHING, true);
        let enable_memory_caching =
            settings.get_bool_or(param_names::CRL_ENABLE_MEMORY_CACHING, true);
        let cache_dir = settings
            .get_string(param_names::CRL_CACHE_DIR)
            .map(PathBuf::from);
        let allow_certificates_without_crl_url =
            settings.get_bool_or(param_names::CRL_ALLOW_CERTIFICATES_WITHOUT_CRL_URL, false);
        // Configured directly in bytes (matching gosnowflake and the old
        // Python driver, which both use bytes).
        let max_download_size = settings
            .get_int(param_names::CRL_MAX_DOWNLOAD_SIZE)
            .filter(|v| *v > 0)
            .map(|b| b as usize)
            .unwrap_or(DEFAULT_CRL_DOWNLOAD_MAX_SIZE_BYTES);
        // Cache lifetimes are configured in whole seconds.
        let validity_time = settings
            .get_int(param_names::CRL_VALIDITY_TIME)
            .filter(|v| *v >= 0)
            .map(Duration::seconds)
            .unwrap_or(Duration::seconds(DEFAULT_CRL_VALIDITY_TIME_SECS));
        let on_disk_cache_removal_delay = settings
            .get_int(param_names::CRL_ON_DISK_CACHE_REMOVAL_DELAY)
            .filter(|v| *v >= 0)
            .map(Duration::seconds)
            .unwrap_or(Duration::seconds(
                DEFAULT_CRL_ON_DISK_CACHE_REMOVAL_DELAY_SECS,
            ));
        let cache_cleanup_interval = settings
            .get_int(param_names::CRL_CACHE_CLEANUP_INTERVAL)
            .filter(|v| *v > 0)
            .map(Duration::seconds)
            .unwrap_or(Duration::seconds(DEFAULT_CRL_CACHE_CLEANUP_INTERVAL_SECS));
        let cache_start_cleanup = settings.get_bool_or(param_names::CRL_CACHE_START_CLEANUP, false);
        let unsafe_skip_file_permissions_check =
            settings.get_bool_or(param_names::CRL_UNSAFE_SKIP_FILE_PERMISSIONS_CHECK, false);
        let http_timeout = settings
            .get_int(param_names::CRL_HTTP_TIMEOUT)
            .map(Duration::seconds)
            .unwrap_or(Duration::seconds(10));
        let connection_timeout = settings
            .get_int(param_names::CRL_CONNECTION_TIMEOUT)
            .map(Duration::seconds)
            .unwrap_or(Duration::seconds(10));
        Ok(Self {
            check_mode,
            enable_disk_caching,
            enable_memory_caching,
            cache_dir,
            allow_certificates_without_crl_url,
            max_download_size,
            validity_time,
            on_disk_cache_removal_delay,
            cache_cleanup_interval,
            cache_start_cleanup,
            unsafe_skip_file_permissions_check,
            http_timeout,
            connection_timeout,
            #[cfg(test)]
            min_refresh_retry: MIN_REFRESH_RETRY,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::param_store::ParamStore;
    use crate::config::settings::Setting;

    #[test]
    fn defaults_match_gosnowflake() {
        let cfg = CrlConfig::default();
        assert_eq!(cfg.validity_time, Duration::hours(24));
        // Removal delay follows the old Python driver / design doc (7 days),
        // not gosnowflake's 7 hours.
        assert_eq!(cfg.on_disk_cache_removal_delay, Duration::days(7));
        assert_eq!(cfg.max_download_size, 20 * 1024 * 1024);
        assert_eq!(cfg.http_timeout, Duration::seconds(10));
        assert!(!cfg.unsafe_skip_file_permissions_check);
    }

    #[test]
    fn from_settings_reads_seconds_and_bytes() {
        let mut map = ParamStore::new();
        map.insert(param_names::CRL_VALIDITY_TIME, Setting::Int(3_600));
        map.insert(
            param_names::CRL_ON_DISK_CACHE_REMOVAL_DELAY,
            Setting::Int(600),
        );
        map.insert(param_names::CRL_MAX_DOWNLOAD_SIZE, Setting::Int(1_048_576));
        map.insert(param_names::CRL_CACHE_CLEANUP_INTERVAL, Setting::Int(120));
        map.insert(
            param_names::CRL_CACHE_START_CLEANUP,
            Setting::String("true".into()),
        );
        let cfg = CrlConfig::from_settings(&map).unwrap();
        assert_eq!(cfg.validity_time, Duration::seconds(3_600));
        assert_eq!(cfg.on_disk_cache_removal_delay, Duration::seconds(600));
        assert_eq!(cfg.max_download_size, 1_048_576);
        assert_eq!(cfg.cache_cleanup_interval, Duration::seconds(120));
        assert!(cfg.cache_start_cleanup);
    }

    #[test]
    fn from_settings_uses_defaults_when_absent() {
        let map = ParamStore::new();
        let cfg = CrlConfig::from_settings(&map).unwrap();
        assert_eq!(cfg.validity_time, Duration::hours(24));
        assert_eq!(cfg.on_disk_cache_removal_delay, Duration::days(7));
        assert_eq!(cfg.max_download_size, 20 * 1024 * 1024);
        assert_eq!(cfg.cache_cleanup_interval, Duration::hours(1));
        assert!(!cfg.cache_start_cleanup);
        assert!(!cfg.unsafe_skip_file_permissions_check);
    }
}
