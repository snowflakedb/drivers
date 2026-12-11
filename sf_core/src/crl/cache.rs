use crate::config::retry::RetryPolicy;
use crate::crl::config::CrlConfig;
use crate::crl::error::{
    CrlDistributionPointSnafu, CrlDownloadSnafu, CrlError, InvalidCrlSignatureSnafu,
    MutexPoisonedSnafu, TlsConfigBuildSnafu, VerificationTaskSnafu,
};
use crate::crl::refresh_schedule::{RefreshSchedule, RefreshTasks};
use crate::crl::stats_buffer::PreSessionStatsBuffer;
use crate::http::retry::{HttpContext, HttpError, execute_bytes_with_retry_capped};
#[cfg(any(test, feature = "test-utils"))]
use crate::tls::RootStoreProvider;
use crate::utils::sync::MutexRecoverExt;
use aws_lc_rs::digest;
use chrono::{DateTime, Utc};
use opentelemetry::metrics::{Counter, Histogram, Meter};
use opentelemetry::{KeyValue, global};
use reqwest::Method;
use snafu::ResultExt;
use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use tracing::instrument::WithSubscriber;

const TEMP_PREFIX: &str = ".crl-tmp-";
const TEMP_SUFFIX: &str = ".tmp";

/// Filename prefix for the sweeper's short-lived clock-probe temp files (see
/// [`crate::fs_lock::filesystem_now`] and `sweep_orphan_temp_files`).
/// Deliberately does NOT match the orphan temp pattern (`.crl-tmp-*.tmp`) nor a
/// 64-hex cache entry, so a probe momentarily visible to a concurrent sweeper
/// is never reaped nor read as a cache entry.
const PROBE_PREFIX: &str = ".crl-probe-";

/// Age past which an orphan temp is eligible for the lock-less age backstop.
/// Deliberately generous: it must dwarf a live write's duration, NFS
/// attribute-cache lag, and coarse mtime granularity. The sweep runs roughly
/// every 30 minutes, so a one-hour floor still reaps orphans promptly relative
/// to their (unbounded) lifetime while never threatening a live writer.
const ORPHAN_AGE_THRESHOLD: std::time::Duration = std::time::Duration::from_secs(60 * 60);
const MAX_REFRESH_DELAY: std::time::Duration = std::time::Duration::from_secs(24 * 60 * 60);

#[derive(Debug, Clone)]
pub struct CachedCrl {
    pub crl: Vec<u8>,
    pub download_time: DateTime<Utc>,
    pub url: String,
    pub expires_at: DateTime<Utc>,
    pub crl_number: Option<u128>,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct OutcomeKey {
    serial: Vec<u8>,
    issuer_hash: Vec<u8>,
}

#[derive(Debug, Clone)]
struct OutcomeEntry {
    outcome: crate::tls::revocation::RevocationOutcome,
    expires_at: DateTime<Utc>,
}

#[derive(Debug)]
pub struct CrlCache {
    config: CrlConfig,
    memory_cache: Option<Arc<Mutex<HashMap<String, CachedCrl>>>>,
    outcome_cache: Option<Arc<Mutex<HashMap<OutcomeKey, OutcomeEntry>>>>,
    url_locks: Arc<Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>>,
    backoff: Arc<Mutex<HashMap<String, (u32, std::time::Instant)>>>,
    http_client: reqwest::Client,
    // Scheduler control channel to wake DelayQueue loop on updates. Set by
    // each running refresher and cleared when it stops.
    scheduler_tx: Mutex<Option<tokio::sync::mpsc::Sender<SchedulerMsg>>>,
    metrics: CrlMetrics,
}

pub(crate) struct BackgroundRefresher {
    cancel: tokio_util::sync::CancellationToken,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl BackgroundRefresher {
    pub(crate) fn is_finished(&self) -> bool {
        self.thread
            .as_ref()
            .is_none_or(std::thread::JoinHandle::is_finished)
    }

    #[cfg(test)]
    pub(crate) fn cancel(&self) {
        self.cancel.cancel();
    }
}

impl Drop for BackgroundRefresher {
    fn drop(&mut self) {
        self.cancel.cancel();
        if let Some(thread) = self.thread.take()
            && thread.thread().id() != std::thread::current().id()
        {
            let _ = thread.join();
        }
    }
}

struct SchedulerGuard {
    cache: Arc<CrlCache>,
    tx: tokio::sync::mpsc::Sender<SchedulerMsg>,
}

impl Drop for SchedulerGuard {
    fn drop(&mut self) {
        {
            let mut published = self.cache.scheduler_tx.lock_recover();
            if published
                .as_ref()
                .is_some_and(|tx| tx.same_channel(&self.tx))
            {
                *published = None;
            }
        }
        if std::thread::panicking() {
            tracing::error!(target: "sf_core::crl", "CRL background refresher stopped after a panic");
        }
    }
}

#[derive(Debug)]
enum SchedulerMsg {
    Schedule(String),
}

#[derive(Debug, Clone)]
struct CrlMetrics {
    get_total: Counter<u64>,
    get_ms: Histogram<u64>,
    fetch_total: Counter<u64>,
    fetch_ms: Histogram<u64>,
    fetch_error_total: Counter<u64>,
}

/// Atomic write: write to a `tempfile::NamedTempFile` in `dir` (identifiable
/// `.crl-tmp-*` prefix and `.tmp` suffix), hold a best-effort advisory lock for
/// sweeper coordination, `sync_all`, then `persist` to `dir.join(file_name)`
/// (atomic replace: `rename(2)` on POSIX, `MoveFileExW` with
/// `MOVEFILE_REPLACE_EXISTING` on Windows). Concurrent processes/readers see
/// either the complete old file or the complete new file, never a torn one.
///
/// The caller passes `dir` and `file_name` separately (rather than a joined
/// path) so the temp file is always created in the same directory as its final
/// destination — a prerequisite for the rename to be atomic — with no
/// non-atomic fallback. We deliberately do NOT fsync the directory: it is not
/// portable (fails on Windows) and the disk cache is fully re-derivable, so a
/// rename lost to a crash just triggers a network re-fetch. On Windows,
/// `persist` cannot replace a target another process holds open (fails rather
/// than tears).
pub(crate) fn write_crl_atomic(dir: &Path, file_name: &str, data: &[u8]) -> std::io::Result<()> {
    let mut tmp = tempfile::Builder::new()
        .prefix(TEMP_PREFIX)
        .suffix(TEMP_SUFFIX)
        .tempfile_in(dir)?;
    if let Err(e) = crate::fs_lock::try_lock_exclusive(tmp.as_file()) {
        tracing::debug!(
            target: "sf_core::crl",
            error = %e,
            "Best-effort advisory lock on CRL temp file failed; continuing"
        );
    }
    tmp.as_file_mut().write_all(data)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        // Narrow the mode through the file descriptor (fchmod) rather than by
        // path: the 0600 mode is applied directly to the open fd, independent of
        // path resolution and the process umask. Matches the established pattern
        // in `file_manager/mod.rs`.
        tmp.as_file()
            .set_permissions(std::fs::Permissions::from_mode(0o600))?;
    }
    // `sync_all` flushes the temp's contents before the rename so a crash
    // cannot publish a rename pointing at unflushed (empty/partial) data.
    // Risk: this runs on the `spawn_blocking` write that `get()` awaits, so on
    // a hung/degraded shared filesystem the fsync can stall a revocation check
    // — the CRL fetch's network timeout does not cover it. Accepted because the
    // cache is fully re-derivable (a lost write only costs a re-fetch); revisit
    // (bounded timeout or fire-and-forget) if fsync stalls are seen in prod.
    tmp.as_file().sync_all()?;
    tmp.persist(dir.join(file_name)).map_err(|e| e.error)?;
    Ok(())
}

fn is_orphan_temp_name(name: &str) -> bool {
    name.starts_with(TEMP_PREFIX) && name.ends_with(TEMP_SUFFIX)
}

/// On Unix, `true` iff `meta` grants no group/other access (`mode & 0o077 == 0`),
/// matching the old Python driver's `_check_permissions`. Always `true` on
/// non-Unix, where file permissions work differently and are not checked.
fn permissions_owner_only(meta: &std::fs::Metadata) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        meta.permissions().mode() & 0o077 == 0
    }
    #[cfg(not(unix))]
    {
        let _ = meta;
        true
    }
}

/// Create the on-disk cache directory. On Unix newly-created components get
/// `0700` (owner-only), matching the old Python driver's `mkdir(mode=0o700)`.
/// An existing directory is not re-chmod-ed here; its permissions are verified
/// on read instead.
fn create_cache_dir(dir: &Path) -> std::io::Result<()> {
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(dir)
}

/// Remove orphaned temp files left behind when a writer crashes between
/// temp-file creation and `persist`.
///
/// Writers coordinate with this sweeper via a best-effort advisory exclusive
/// lock (`flock` / `LockFileEx`) held from immediately after the temp file is
/// opened through `rename`. The lock is a kernel/filesystem-level signal: it crosses process,
/// PID-namespace (container), and same-server host boundaries — exactly the
/// shared-cache-directory deployment — whereas a PID is only meaningful on the
/// same host *and* in the same PID namespace.
///
/// **Fail-closed on the lock:** a candidate is deleted outright only when
/// `try_lock_exclusive` succeeds (no live writer holds the lock). Contention
/// (`WouldBlock`) means a live writer is present, so the file is *never*
/// reaped. On a filesystem with working advisory locks this is authoritative.
///
/// **Age backstop for lock-less filesystems:** some backends (NFS
/// `local_lock`, 9p/virtiofs) make `try_lock` *error* rather than contend,
/// which would otherwise leak orphans forever. In that case only — a genuine
/// lock error, never mere contention — the file is reaped if it is older than
/// [`ORPHAN_AGE_THRESHOLD`]. Age is measured filesystem-relative via
/// [`crate::fs_lock::filesystem_now`] (a probe file's mtime), so the comparison
/// stays in one clock domain and is immune to client/server clock skew. If the
/// probe cannot be created the backstop is disabled for the pass (fail closed —
/// we never fall back to the local clock). The threshold dwarfs a *healthy*
/// live write (milliseconds), so the backstop only risks a writer that has
/// itself stalled for over an hour on a lock-less filesystem (e.g. a wedged
/// `fsync` or a `SIGSTOP`-ed process) — and even then the cost is a wasted
/// re-fetch, never corruption.
///
/// **Lenient cleanup is acceptable here:** the CRL disk cache is fully
/// re-derivable from the network; an orphan is a few kilobytes; deleting a
/// live temp (should it ever happen) or losing a rename to crash only costs a
/// re-fetch, never cache corruption. That makes the main downside of
/// flock-based coordination — delayed lock release on some NFS mounts — a
/// non-issue for this workload.
///
/// **Residual risk:** NFS mounted with `local_lock` (or a lock-less backend
/// that reports success without cross-client enforcement) can make a lock look
/// *free* to another client and allow deleting a live temp via the `Ok` branch
/// — the age backstop only guards the lock-*error* branch, not a false success.
/// The consequence is at worst a wasted network re-fetch, and it indicates a
/// misconfiguration.
///
/// Best-effort, bounded (`budget` candidates per pass), jittered (see the
/// background refresher), and off the hot path.
pub(crate) fn sweep_orphan_temp_files(dir: &Path, budget: usize) -> usize {
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(_) => return 0,
    };

    // Filesystem-relative "now" for the age backstop, computed lazily and at
    // most once per pass — only when a candidate actually reports a lock error,
    // so working-lock filesystems (the common case) never pay for the probe.
    // The outer `None` means "not yet computed"; the inner `None` means the
    // probe failed and the backstop is disabled for the pass (fail closed).
    let mut now_fs: Option<Option<std::time::SystemTime>> = None;

    let mut removed = 0usize;
    let mut processed = 0usize;

    for entry in entries.flatten() {
        if processed >= budget {
            break;
        }
        if entry.file_type().is_ok_and(|t| t.is_dir()) {
            continue;
        }
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        if !is_orphan_temp_name(&name_str) {
            continue;
        }
        processed += 1;

        let path = entry.path();
        let Ok(file) = crate::fs_lock::open_read_nofollow_nonblock(&path) else {
            continue;
        };
        let lock = match crate::fs_lock::try_lock_exclusive(&file) {
            Ok(()) => LockOutcome::Free,
            Err(ref e) if crate::fs_lock::is_lock_contention(e) => LockOutcome::Contended,
            Err(e) => {
                tracing::debug!(
                    target: "sf_core::crl",
                    error = %e,
                    "Advisory lock unusable on CRL cache temp; using age backstop"
                );
                LockOutcome::Unsupported
            }
        };
        let (now, mtime) = match lock {
            LockOutcome::Unsupported => (
                *now_fs
                    .get_or_insert_with(|| crate::fs_lock::filesystem_now(dir, PROBE_PREFIX).ok()),
                file.metadata().and_then(|m| m.modified()).ok(),
            ),
            LockOutcome::Free | LockOutcome::Contended => (None, None),
        };
        if should_reap(lock, now, mtime, ORPHAN_AGE_THRESHOLD)
            && std::fs::remove_file(&path).is_ok()
        {
            removed += 1;
        }
    }

    tracing::debug!(
        target: "sf_core::crl",
        removed,
        dir = %dir.display(),
        "Swept orphaned CRL cache temp files"
    );
    removed
}

/// Result of trying to take the writer's advisory lock on an orphan candidate.
#[derive(Clone, Copy)]
enum LockOutcome {
    /// Lock acquired: no live writer holds it.
    Free,
    /// Lock held by another handle: a live writer is present right now.
    Contended,
    /// Advisory locking errored — not usable on this filesystem.
    Unsupported,
}

/// Pure reap decision for one orphan candidate. Kept free of I/O so the core
/// invariant is unit-testable: **contention is never overridden by age**, and
/// the age backstop applies only when locking is `Unsupported`.
///
/// For the `Unsupported` case, `true` requires a filesystem-relative `now` and
/// an `mtime` at least `threshold` in the past. Anything ambiguous — no probe
/// time, unreadable `mtime`, or a future-dated `mtime` (`duration_since`
/// errors) — is `false` (fail closed).
fn should_reap(
    lock: LockOutcome,
    now_fs: Option<std::time::SystemTime>,
    mtime: Option<std::time::SystemTime>,
    threshold: std::time::Duration,
) -> bool {
    match lock {
        LockOutcome::Free => true,
        LockOutcome::Contended => false,
        LockOutcome::Unsupported => match (now_fs, mtime) {
            (Some(now), Some(m)) => now.duration_since(m).is_ok_and(|age| age >= threshold),
            _ => false,
        },
    }
}

impl CrlMetrics {
    fn init(meter: &Meter) -> Self {
        Self {
            get_total: meter.u64_counter("crl_get_total").build(),
            get_ms: meter.u64_histogram("crl_get_ms").build(),
            fetch_total: meter.u64_counter("crl_fetch_total").build(),
            fetch_ms: meter.u64_histogram("crl_fetch_ms").build(),
            fetch_error_total: meter.u64_counter("crl_fetch_error_total").build(),
        }
    }
}

fn crl_http_client_builder(
    roots: &crate::tls::RootStoreSnapshot<'_>,
) -> Result<reqwest::ClientBuilder, CrlError> {
    crate::tls::client::default_verified_client_builder_from_snapshot(roots)
        .context(TlsConfigBuildSnafu)
}

async fn crl_parse_counts(
    crl_der: Vec<u8>,
) -> Result<(Vec<u8>, Option<i64>, Option<i64>), CrlError> {
    let join = tokio::task::spawn_blocking(move || {
        use x509_parser::prelude::{CertificateRevocationList, FromDer};
        let parse_start = std::time::Instant::now();
        let parsed = CertificateRevocationList::from_der(&crl_der).ok();
        let parse_ms = parsed
            .as_ref()
            .map(|_| parse_start.elapsed().as_millis() as i64);
        let revoked = parsed.map(|(_, crl)| crl.tbs_cert_list.revoked_certificates.len() as i64);
        (crl_der, parse_ms, revoked)
    })
    .await;
    match join {
        Ok(parsed) => Ok(parsed),
        Err(error) if error.is_panic() => std::panic::resume_unwind(error.into_panic()),
        Err(error) => Err(error).context(VerificationTaskSnafu),
    }
}

impl CrlCache {
    // Compute remaining duration until half-life. None if expired or invalid.
    fn compute_half_life_duration(
        entry: &CachedCrl,
        now: DateTime<Utc>,
    ) -> Option<std::time::Duration> {
        if now >= entry.expires_at {
            return None;
        }
        let total_ms = (entry.expires_at - entry.download_time).num_milliseconds();
        if total_ms <= 0 {
            return None;
        }
        let half_ms = total_ms / 2;
        let half_time = entry.download_time + chrono::Duration::milliseconds(half_ms);
        if now >= half_time {
            Some(std::time::Duration::from_secs(0))
        } else {
            (half_time - now).to_std().ok()
        }
    }

    fn next_refresh_delay(
        entry: &CachedCrl,
        min_retry: std::time::Duration,
        now: DateTime<Utc>,
    ) -> Option<std::time::Duration> {
        let remaining = (entry.expires_at - now).to_std().ok()?;
        if remaining <= min_retry {
            return None;
        }
        let delay = Self::compute_half_life_duration(entry, now)?;
        let delay = if delay.is_zero() {
            remaining / 2
        } else {
            delay
        };
        Some(delay.max(min_retry).min(MAX_REFRESH_DELAY))
    }

    #[cfg(test)]
    pub(crate) fn test_put_outcome(
        &self,
        serial: &[u8],
        cert_der: &[u8],
        outcome: crate::tls::revocation::RevocationOutcome,
        expires_at: DateTime<Utc>,
    ) {
        if let Some(issuer_hash) = crate::tls::x509_utils::issuer_der_hash(cert_der) {
            let key = OutcomeKey {
                serial: serial.to_vec(),
                issuer_hash,
            };
            self.outcome_put(key, outcome, expires_at);
        }
    }

    // Reschedule a URL in the delay queue based on current cache state
    async fn reschedule_url(&self, schedule: &mut RefreshSchedule, url: &str) {
        if let Ok(Some(entry)) = self.get_from_memory_cache(url).await
            && let Some(delay) =
                Self::next_refresh_delay(&entry, self.config.min_refresh_retry(), Utc::now())
        {
            schedule.schedule(url, delay);
        } else {
            schedule.unschedule(url);
        }
    }

    async fn refresh_one(self: Arc<Self>, url: String) {
        let Ok(lock) = self.get_url_lock(&url) else {
            return;
        };
        let _guard = lock.lock().await;
        if let Ok(Some(entry)) = self.get_from_memory_cache(&url).await
            && Utc::now() < entry.expires_at
        {
            let _ = self.fetch_from_network_and_cache(&url).await;
        }
    }

    // Spawn a singleton scheduler using DelayQueue keyed to CRL half-life deadlines,
    // plus jittered orphan-temp sweeps when disk caching is enabled.
    pub(crate) fn spawn_background_refresher(this: Arc<Self>) -> Option<BackgroundRefresher> {
        let disk_cache_dir = this.config.cache_dir.clone();
        if this.memory_cache.is_none() && disk_cache_dir.is_none() {
            return None;
        }
        let memory_enabled = this.memory_cache.is_some();

        let cancel = tokio_util::sync::CancellationToken::new();
        let thread_cancel = cancel.clone();
        let thread_name = "crl-refresh".to_string();
        let dispatch = tracing::dispatcher::get_default(|d| d.clone());
        let thread = std::thread::Builder::new()
            .name(thread_name)
            .spawn(move || {
                let _log_guard = tracing::dispatcher::set_default(&dispatch);
                let rt = match tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                {
                    Ok(rt) => rt,
                    Err(error) => {
                        tracing::error!(
                            target: "sf_core::crl",
                            error_type = std::any::type_name_of_val(&error),
                            kind = ?error.kind(),
                            "CRL background refresher could not start its runtime"
                        );
                        tracing::debug!(
                            target: "sf_core::crl",
                            %error,
                            "CRL background refresher could not start its runtime"
                        );
                        return;
                    }
                };
                let (tx, mut rx) = tokio::sync::mpsc::channel::<SchedulerMsg>(128);
                let _scheduler_guard = SchedulerGuard {
                    cache: this.clone(),
                    tx: tx.clone(),
                };
                let refresh = async move {
                    if let Some(dir) = disk_cache_dir {
                        tokio::spawn(async move {
                            const SWEEP_BUDGET: usize = 256;
                            // Sweeping is cheap (bounded, off the hot path), so
                            // run it often; jitter spreads passes across
                            // processes sharing a cache dir.
                            const THIRTY_MINUTES: u64 = 30 * 60;
                            const FIVE_MINUTES: u64 = 5 * 60;

                            tokio::time::sleep(std::time::Duration::from_secs(
                                rand::random::<u64>() % 30,
                            ))
                            .await;
                            loop {
                                let dir = dir.clone();
                                if let Err(error) = tokio::task::spawn_blocking(move || {
                                    sweep_orphan_temp_files(&dir, SWEEP_BUDGET)
                                })
                                .await
                                {
                                    tracing::warn!(
                                        target: "sf_core::crl",
                                        error_type = std::any::type_name_of_val(&error),
                                        panicked = error.is_panic(),
                                        "CRL cache temp-file sweep failed"
                                    );
                                    tracing::debug!(
                                        target: "sf_core::crl",
                                        %error,
                                        "CRL cache temp-file sweep failed"
                                    );
                                }
                                let jitter = std::time::Duration::from_secs(
                                    rand::random::<u64>() % FIVE_MINUTES,
                                );
                                tokio::time::sleep(
                                    std::time::Duration::from_secs(THIRTY_MINUTES) + jitter,
                                )
                                .await;
                            }
                        });
                    }

                    if !memory_enabled {
                        loop {
                            tokio::time::sleep(std::time::Duration::from_secs(3600)).await;
                        }
                    }

                    // publish tx to instance so put()/fetch can notify
                    *this.scheduler_tx.lock_recover() = Some(tx);

                    let mut schedule = RefreshSchedule::default();
                    let mut refreshes = RefreshTasks::default();

                    // Periodic cache cleanup. The first tick fires immediately,
                    // so stale entries left over from a previous process are
                    // pruned shortly after startup. The interval is configurable
                    // and the whole pass is gated on `cache_start_cleanup`.
                    let cleanup_secs =
                        this.config.cache_cleanup_interval.num_seconds().max(1) as u64;
                    let start_cleanup = this.config.cache_start_cleanup;
                    let mut cleanup_interval =
                        tokio::time::interval(std::time::Duration::from_secs(cleanup_secs));

                    // Seed existing entries
                    let cached_urls: Vec<String> = this
                        .memory_cache
                        .as_ref()
                        .map(|memory| memory.lock_recover().keys().cloned().collect())
                        .unwrap_or_default();
                    for url in cached_urls {
                        this.reschedule_url(&mut schedule, &url).await;
                    }

                    loop {
                        tokio::select! {
                            // Periodic cleanup of expired in-memory and on-disk
                            // entries, only when enabled via cache_start_cleanup.
                            _ = cleanup_interval.tick(), if start_cleanup => {
                                this.cleanup_in_memory_cache();
                                this.cleanup_on_disk_cache().await;
                            }
                            // Next scheduled refresh
                            Some(url) = schedule.next(), if !schedule.is_empty() => {
                                let task = Self::refresh_one(this.clone(), url.clone())
                                    .with_current_subscriber();
                                refreshes.start(url, task);
                            }
                            Some(url) = refreshes.next_finished(), if !refreshes.is_empty() => {
                                this.reschedule_url(&mut schedule, &url).await;
                            }
                            // Updates from cache changes
                            Some(msg) = rx.recv() => {
                                match msg {
                                    SchedulerMsg::Schedule(url) => {
                                        this.reschedule_url(&mut schedule, &url).await;
                                    }
                                }
                            }
                            else => {
                                // If nothing scheduled yet, idle briefly to avoid busy loop
                                tokio::time::sleep(std::time::Duration::from_secs(10)).await;
                            }
                        }
                    }
                };
                rt.block_on(async {
                    tokio::select! {
                        () = thread_cancel.cancelled() => {}
                        () = refresh => {}
                    }
                });
            })
            .ok()?;
        Some(BackgroundRefresher {
            cancel,
            thread: Some(thread),
        })
    }

    pub(crate) fn open_cache(
        config: CrlConfig,
        default_cache_dir: Option<PathBuf>,
        roots: &crate::tls::RootStoreSnapshot<'_>,
    ) -> Result<Arc<CrlCache>, CrlError> {
        let cache = match CrlCache::from_snapshot(config, default_cache_dir.clone(), roots) {
            Ok(c) => c,
            Err(e) => {
                tracing::error!(target: "sf_core::crl", "Failed to initialize CRL cache: {e}. Falling back to default config");
                CrlCache::from_snapshot(CrlConfig::default(), default_cache_dir, roots).map_err(|e2| {
                    tracing::error!(target: "sf_core::crl", "Failed to initialize fallback CRL cache: {e2}");
                    e2
                })?
            }
        };
        Ok(Arc::new(cache))
    }

    // Decide if a CRL with the given IDP scope applies to the target certificate and URL
    fn crl_applicable_for_cert(
        scope_opt: Option<crate::tls::x509_utils::IdpScope>,
        is_ca_cert: bool,
        url: &str,
    ) -> bool {
        if let Some(scope) = scope_opt {
            if let Some(uris) = &scope.dp_uris {
                // BRs: CRL partitioned by DP must include a URI that matches cert CRLDP; empty URIs (RelativeName) are non-compliant for DP matching
                if uris.is_empty() || !uris.iter().any(|u| u == url) {
                    return false;
                }
            }
            if scope.only_ca && !is_ca_cert {
                return false;
            }
            if scope.only_user && is_ca_cert {
                return false;
            }
        }
        true
    }
    fn record_revocation_outcome(
        &self,
        serial: &[u8],
        cert_der: &[u8],
        min_expires: Option<DateTime<Utc>>,
        outcome: &crate::tls::revocation::RevocationOutcome,
    ) {
        if let Some(issuer_hash) = crate::tls::x509_utils::issuer_der_hash(cert_der) {
            let key = OutcomeKey {
                serial: serial.to_owned(),
                issuer_hash,
            };
            let expires_at = min_expires.unwrap_or_else(|| Utc::now() + self.config.validity_time);
            self.outcome_put(key, outcome.clone(), expires_at);
        }
    }
    fn outcome_get(&self, key: &OutcomeKey) -> Option<crate::tls::revocation::RevocationOutcome> {
        if let Some(cache) = &self.outcome_cache
            && let Ok(mut guard) = cache.lock()
        {
            if let Some(entry) = guard.get(key)
                && Utc::now() <= entry.expires_at
            {
                return Some(entry.outcome.clone());
            }
            guard.remove(key);
        }
        None
    }

    fn outcome_put(
        &self,
        key: OutcomeKey,
        outcome: crate::tls::revocation::RevocationOutcome,
        expires_at: DateTime<Utc>,
    ) {
        if let Some(cache) = &self.outcome_cache
            && let Ok(mut guard) = cache.lock()
        {
            guard.insert(
                key,
                OutcomeEntry {
                    outcome,
                    expires_at,
                },
            );
        }
    }

    pub(crate) async fn check_revocation(
        &self,
        cert_der: &[u8],
        issuer_der: Option<&[u8]>,
        issuer_candidates: Option<&[&[u8]]>,
        root_store: Option<Arc<rustls::RootCertStore>>,
        crl_stats: Option<&PreSessionStatsBuffer>,
    ) -> Result<crate::tls::revocation::RevocationOutcome, crate::tls::revocation::RevocationError>
    {
        use crate::tls::revocation::RevocationOutcome;
        // Check outcome cache first for a definitive answer (e.g., EE revoked), regardless of CRLDP presence
        let serial = crate::crl::certificate_parser::get_certificate_serial_number(cert_der)
            .context(crate::tls::revocation::CrlOperationSnafu)?;
        if let Some(issuer_hash) = crate::tls::x509_utils::issuer_der_hash(cert_der) {
            let key = OutcomeKey {
                serial: serial.clone(),
                issuer_hash,
            };
            if let Some(hit) = self.outcome_get(&key) {
                return Ok(hit);
            }
        }
        let crl_urls = crate::crl::certificate_parser::extract_crl_distribution_points(cert_der)
            .context(crate::tls::revocation::DistributionPointsSnafu)?;
        if crl_urls.is_empty() {
            return Ok(RevocationOutcome::NotDetermined);
        }
        let is_ca_cert =
            crate::crl::certificate_parser::is_ca_certificate(cert_der).unwrap_or(false);
        let mut any_verified = false;
        let mut any_full_coverage = false;
        let mut min_expires: Option<DateTime<Utc>> = None;
        // Remember the last URL whose CRL failed verification alongside its error.
        // We propagate BOTH so callers receive an error that identifies which
        // distribution point failed (via CrlDistributionPoint), not just the
        // underlying cause. See CrlError::CrlDistributionPoint in error.rs.
        let mut last_verify_error: Option<(String, CrlError)> = None;
        for url in crl_urls.iter() {
            let (bytes, download_ms) = match self.get_with_source(url).await {
                Ok(got) => got,
                Err(error) => {
                    if matches!(
                        error,
                        CrlError::CrlDownload { .. }
                            | CrlError::DownloadSizeExceeded { .. }
                            | CrlError::HttpTimeout { .. }
                    ) && let Some(crl_stats) = crl_stats
                    {
                        crl_stats.record(url, None, None, None, None);
                    }
                    return Err(error).context(crate::tls::revocation::CrlOperationSnafu);
                }
            };
            let bytes = match (crl_stats, download_ms) {
                (Some(crl_stats), Some(download_time_ms)) => {
                    let (bytes, parse_time_ms, revoked_certificates) = crl_parse_counts(bytes)
                        .await
                        .context(crate::tls::revocation::CrlOperationSnafu)?;
                    crl_stats.record(
                        url,
                        Some(bytes.len() as i64),
                        revoked_certificates,
                        Some(download_time_ms as i64),
                        parse_time_ms,
                    );
                    bytes
                }
                _ => bytes,
            };
            let scope = crate::tls::x509_utils::extract_crl_idp_scope(&bytes)
                .ok()
                .flatten();
            if !Self::crl_applicable_for_cert(scope.clone(), is_ca_cert, url) {
                continue;
            }
            if let Ok(Some(dt)) = crate::tls::x509_utils::extract_crl_next_update(&bytes) {
                min_expires = Some(match min_expires {
                    Some(cur) => cur.min(dt),
                    None => dt,
                });
            }
            match Self::verify_and_check_crl(
                bytes,
                &serial,
                issuer_der,
                issuer_candidates,
                root_store.clone(),
            )
            .await
            {
                Ok(Some(outcome)) => {
                    self.record_revocation_outcome(&serial, cert_der, min_expires, &outcome);
                    return Ok(outcome);
                }
                Ok(None) => {
                    any_verified = true;
                    let full_coverage = match &scope {
                        Some(scope) => !scope.has_only_some_reasons && !scope.only_attribute,
                        None => true,
                    };
                    if full_coverage {
                        any_full_coverage = true;
                    }
                }
                Err(e) => {
                    tracing::warn!(
                        target: "sf_core::crl",
                        url = %url,
                        error = %e,
                        "CRL verification failed for distribution point"
                    );
                    last_verify_error = Some((url.clone(), e));
                }
            }
        }
        if !any_verified {
            // If CRL URLs existed but none could be verified, propagate the error
            // rather than returning NotDetermined (which could be misinterpreted as
            // "no CRL distribution points available"). Wrap with the CRLDP URL so
            // callers can identify which endpoint failed without parsing logs.
            if let Some((failed_url, err)) = last_verify_error {
                return Err(Box::new(err))
                    .context(CrlDistributionPointSnafu { url: failed_url })
                    .context(crate::tls::revocation::CrlOperationSnafu);
            }
            return Ok(RevocationOutcome::NotDetermined);
        }
        let outcome = if any_full_coverage {
            RevocationOutcome::NotRevoked
        } else {
            RevocationOutcome::NotDetermined
        };
        self.record_revocation_outcome(&serial, cert_der, min_expires, &outcome);
        Ok(outcome)
    }

    async fn verify_and_check_crl(
        crl_bytes: Vec<u8>,
        serial: &[u8],
        issuer_der: Option<&[u8]>,
        issuer_candidates: Option<&[&[u8]]>,
        root_store: Option<Arc<rustls::RootCertStore>>,
    ) -> Result<Option<crate::tls::revocation::RevocationOutcome>, CrlError> {
        use crate::tls::revocation::RevocationOutcome;

        // The CRL signature verification (RSA/ECDSA, looped over issuer candidates
        // plus the anchor fallback) and the revoked-serial scan are CPU-bound and
        // run on the TLS-handshake path, so do them on the blocking pool — a large
        // CRL must not stall a runtime worker. Only owned inputs cross the
        // boundary: `crl_bytes` is *moved* (no copy of the potentially multi-MB
        // CRL), the root store is a cheap `Arc` clone, and the serial / issuer
        // DERs are small.
        let serial = serial.to_vec();
        let issuer_der = issuer_der.map(<[u8]>::to_vec);
        let issuer_candidates =
            issuer_candidates.map(|c| c.iter().map(|d| d.to_vec()).collect::<Vec<Vec<u8>>>());

        let join = tokio::task::spawn_blocking(
            move || -> Result<Option<RevocationOutcome>, CrlError> {
                let mut verified = crate::tls::x509_utils::verify_crl_signature(
                    &crl_bytes,
                    issuer_der.as_deref(),
                )
                .is_ok();
                if !verified && let Some(cands) = &issuer_candidates {
                    for cand in cands {
                        if crate::tls::x509_utils::verify_crl_signature(&crl_bytes, Some(cand))
                            .is_ok()
                        {
                            verified = true;
                            break;
                        }
                    }
                }
                // If still not verified, try configured root store to resolve a matching anchor and verify via its SPKI
                let mut attempted_anchor = false;
                if !verified
                    && let Some(store) = root_store.as_deref()
                    && let Some(anchor) =
                        crate::tls::x509_utils::resolve_anchor_issuer_key(&crl_bytes, store)
                {
                    attempted_anchor = true;
                    verified = crate::tls::x509_utils::verify_crl_sig_with_name_and_spki(
                        &crl_bytes,
                        anchor.subject.as_ref(),
                        anchor.subject_public_key_info.as_ref(),
                    )
                    .is_ok();
                }

                if !verified {
                    // Diagnostic only — emitted at debug level to avoid duplicating the
                    // warn emitted by the caller ("CRL verification failed for distribution
                    // point"), which includes the URL context that's more useful for ops.
                    // The failure itself is propagated via InvalidCrlSignatureSnafu and logged
                    // with full error chain by the caller.
                    tracing::debug!(
                        target: "sf_core::crl",
                        "Unable to verify CRL signature (serial={}, issuer_provided={}, anchor_attempted={})",
                        hex::encode(&serial),
                        issuer_der.is_some(),
                        attempted_anchor
                    );
                    return InvalidCrlSignatureSnafu {}.fail();
                }

                let is_revoked =
                    crate::crl::certificate_parser::check_certificate_in_crl(&serial, &crl_bytes)?;
                if is_revoked {
                    Ok(Some(RevocationOutcome::Revoked {
                        reason: None,
                        revocation_time: None,
                    }))
                } else {
                    Ok(None)
                }
            },
        )
        .await;

        match join {
            Ok(result) => result,
            // A panic in the pure-CPU verification closure is a bug; re-raise it so
            // it propagates exactly as it would have on the runtime thread before
            // this work was moved onto the blocking pool.
            Err(e) if e.is_panic() => std::panic::resume_unwind(e.into_panic()),
            Err(e) => Err(e).context(VerificationTaskSnafu),
        }
    }

    #[cfg(any(test, feature = "test-utils"))]
    pub fn new(config: CrlConfig, roots: &RootStoreProvider) -> Result<Self, CrlError> {
        Self::from_snapshot(config, CrlConfig::default_cache_dir(), &roots.snapshot())
    }

    pub(crate) fn from_snapshot(
        config: CrlConfig,
        default_cache_dir: Option<PathBuf>,
        roots: &crate::tls::RootStoreSnapshot<'_>,
    ) -> Result<Self, CrlError> {
        // The CRL worker and refresh threads must not read the environment.
        let config = config.with_resolved_cache_dir(default_cache_dir);
        let memory_cache = if config.enable_memory_caching {
            Some(Arc::new(Mutex::new(HashMap::new())))
        } else {
            None
        };
        let http_client = crl_http_client_builder(roots)?
            .timeout(std::time::Duration::from_secs(
                config.http_timeout.num_seconds() as u64,
            ))
            .connect_timeout(std::time::Duration::from_secs(
                config.connection_timeout.num_seconds() as u64,
            ))
            .build()
            .context(crate::crl::error::HttpClientBuildSnafu)?;

        let meter = global::meter("sf_core.crl");
        Ok(Self {
            config: config.clone(),
            memory_cache,
            outcome_cache: if config.enable_memory_caching {
                Some(Arc::new(Mutex::new(HashMap::new())))
            } else {
                None
            },
            url_locks: Arc::new(Mutex::new(HashMap::new())),
            backoff: Arc::new(Mutex::new(HashMap::new())),
            http_client,
            scheduler_tx: Mutex::new(None),
            metrics: CrlMetrics::init(&meter),
        })
    }

    #[cfg(test)]
    pub(crate) fn scheduler_is_published(&self) -> bool {
        self.scheduler_tx.lock_recover().is_some()
    }

    #[cfg(test)]
    pub(crate) fn wait_for_scheduler(&self, published: bool) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while self.scheduler_is_published() != published {
            assert!(
                std::time::Instant::now() < deadline,
                "timed out waiting for crl-refresh scheduler published={published}"
            );
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }

    pub fn url_digest(url: &str) -> String {
        hex::encode(digest::digest(&digest::SHA256, url.as_bytes()).as_ref())
    }

    #[cfg(test)]
    pub fn clear_caches_for_tests(&self) {
        if let Some(memory) = &self.memory_cache
            && let Ok(mut cache) = memory.lock()
        {
            cache.clear();
        }
        if let Some(outcomes) = &self.outcome_cache
            && let Ok(mut cache) = outcomes.lock()
        {
            cache.clear();
        }
        // backoff/url_locks are not critical for test isolation
    }

    pub fn get_cached(&self, url: &str) -> Result<Option<CachedCrl>, CrlError> {
        if let Some(memory) = &self.memory_cache
            && let Ok(mut cache) = memory.lock()
        {
            if let Some(entry) = cache.get(url)
                && Utc::now() <= entry.expires_at
            {
                return Ok(Some(entry.clone()));
            }
            cache.remove(url);
        }
        Ok(None)
    }

    fn should_replace_cached_crl(&self, prev: &CachedCrl, new: &CachedCrl) -> bool {
        if let (Some(prev_num), Some(new_num)) = (prev.crl_number, new.crl_number) {
            return new_num > prev_num;
        }
        // Prefer comparing thisUpdate when crlNumber is absent, as it reflects issuance time
        if let (Ok((prev_this, _)), Ok((new_this, _))) = (
            crate::tls::x509_utils::crl_times(&prev.crl),
            crate::tls::x509_utils::crl_times(&new.crl),
        ) {
            return new_this > prev_this;
        }
        true // Default to replacing if comparison is not possible
    }

    pub fn put(&self, cached_crl: CachedCrl) -> Result<(), CrlError> {
        let url_key = cached_crl.url.clone();
        if let Some(memory) = &self.memory_cache
            && let Ok(mut cache) = memory.lock()
        {
            match cache.get_mut(&cached_crl.url) {
                Some(prev) if prev.crl == cached_crl.crl => {
                    prev.download_time = prev.download_time.max(cached_crl.download_time);
                    prev.expires_at = prev.expires_at.max(cached_crl.expires_at);
                }
                Some(prev) if !self.should_replace_cached_crl(prev, &cached_crl) => {
                    return Ok(());
                }
                _ => {
                    cache.insert(url_key.clone(), cached_crl);
                }
            }
        }
        let tx = {
            let guard = self.scheduler_tx.lock_recover();
            guard.clone()
        };
        if let Some(tx) = tx
            && self.memory_cache.as_ref().is_some_and(|memory| {
                memory
                    .lock()
                    .is_ok_and(|cache| cache.contains_key(&url_key))
            })
            && let Err(tokio::sync::mpsc::error::TrySendError::Full(_)) =
                tx.try_send(SchedulerMsg::Schedule(url_key.clone()))
        {
            tracing::warn!(
                target: "sf_core::crl",
                "CRL refresh scheduler queue is full; {} will refresh on demand",
                crate::logging::url_for_log(&url_key)
            );
        }
        Ok(())
    }

    async fn get_from_memory_cache(&self, url: &str) -> Result<Option<CachedCrl>, CrlError> {
        if let Some(memory) = &self.memory_cache
            && let Ok(mut cache) = memory.lock()
        {
            if let Some(entry) = cache.get(url) {
                // Fresh only if both the CRL's own nextUpdate is in the future
                // AND the entry hasn't exceeded the configured max cache age.
                let age = Utc::now() - entry.download_time;
                if Utc::now() <= entry.expires_at && age <= self.config.validity_time {
                    return Ok(Some(entry.clone()));
                }
            }
            cache.remove(url);
        }
        Ok(None)
    }

    async fn get_from_disk_cache(&self, url: &str) -> Result<Option<Vec<u8>>, CrlError> {
        if let Some(dir) = self.config.cache_dir.as_deref() {
            let verify_perms = !self.config.unsafe_skip_file_permissions_check;
            if !verify_perms {
                tracing::warn!(
                    target: "sf_core::crl",
                    "File permission check is disabled for CRL cache (SNOW-3548057)"
                );
            }
            // Reject a group/other-accessible cache directory (Unix) — a loose
            // dir lets another user swap cache files even when the files are
            // 0600. Matches the old Python driver's directory check.
            if verify_perms
                && let Ok(dir_meta) = tokio::fs::metadata(dir).await
                && !permissions_owner_only(&dir_meta)
            {
                tracing::warn!(
                    target: "sf_core::crl",
                    dir = %dir.display(),
                    "CRL cache directory has insecure permissions; ignoring disk cache (set crl_unsafe_skip_file_permissions_check to override)"
                );
                return Ok(None);
            }
            let file_name = Self::url_digest(url);
            let path = dir.join(file_name);
            // Open through the O_NOFOLLOW hardened opener (the same pattern this
            // file uses for cache-adjacent files) so a planted symlink at the
            // cache-entry path is rejected rather than followed; the subsequent
            // metadata and read then operate on that same fd. The sync opener
            // runs on the blocking pool.
            let open_path = path.clone();
            let std_file = match tokio::task::spawn_blocking(move || {
                crate::fs_lock::open_read_nofollow_nonblock(&open_path)
            })
            .await
            {
                Ok(Ok(f)) => f,
                // Missing entry, a symlink rejected by O_NOFOLLOW, or a join
                // failure: treat as a cache miss and re-fetch.
                _ => return Ok(None),
            };
            let mut file = tokio::fs::File::from_std(std_file);
            let meta = file.metadata().await.ok();
            // Reject a group/other-accessible cache file (Unix): it may have
            // been tampered with, so don't trust its contents — treat as a
            // miss and re-fetch (the re-fetch rewrites it 0600, self-healing).
            if verify_perms && meta.as_ref().is_some_and(|m| !permissions_owner_only(m)) {
                tracing::warn!(
                    target: "sf_core::crl",
                    path = %path.display(),
                    "CRL cache file has insecure permissions; ignoring it (set crl_unsafe_skip_file_permissions_check to override)"
                );
                return Ok(None);
            }
            let mut bytes = Vec::new();
            {
                use tokio::io::AsyncReadExt;
                if file.read_to_end(&mut bytes).await.is_err() {
                    return Ok(None);
                }
            }
            // Use the file's mtime as the download time (same approach as
            // gosnowflake, which relies on `stat.ModTime()`), so the max
            // cache-age check reflects the real age rather than "now".
            let download_time = meta
                .and_then(|m| m.modified().ok())
                .map(DateTime::<Utc>::from)
                .unwrap_or_else(Utc::now);
            let expires_at = match crate::tls::x509_utils::extract_crl_next_update(&bytes) {
                Ok(Some(dt)) => dt,
                _ => download_time + self.config.validity_time,
            };
            let age = Utc::now() - download_time;
            if Utc::now() <= expires_at && age <= self.config.validity_time {
                let _ = self.put(CachedCrl {
                    crl: bytes.clone(),
                    download_time,
                    url: url.to_string(),
                    expires_at,
                    crl_number: crate::tls::x509_utils::extract_crl_number(&bytes)
                        .ok()
                        .flatten(),
                });
                return Ok(Some(bytes));
            }
            tracing::debug!(target: "sf_core::crl", "Disk cache entry expired for {url}, refetching");
        }
        Ok(None)
    }

    async fn fetch_from_network_and_cache(&self, url: &str) -> Result<(Vec<u8>, u64), CrlError> {
        let (fetched, download_ms) = self.fetch(url).await?;
        if let Some(dir) = self.config.cache_dir.as_deref() {
            if let Err(e) = create_cache_dir(dir) {
                let error_type = std::any::type_name_of_val(&e);
                tracing::warn!(
                    target: "sf_core::crl",
                    dir = %dir.display(),
                    error_type,
                    "Failed to create CRL cache directory"
                );
                tracing::debug!(
                    target: "sf_core::crl",
                    dir = %dir.display(),
                    error = %e,
                    "Failed to create CRL cache directory"
                );
            }
            let file_name = Self::url_digest(url);
            let data = fetched.clone();
            let dir_for_write = dir.to_path_buf();
            let name_for_write = file_name.clone();
            match tokio::task::spawn_blocking(move || {
                write_crl_atomic(&dir_for_write, &name_for_write, &data)
            })
            .await
            {
                Ok(Ok(())) => {}
                Ok(Err(e)) => {
                    let error_type = std::any::type_name_of_val(&e);
                    tracing::warn!(
                        target: "sf_core::crl",
                        path = %dir.join(&file_name).display(),
                        error_type,
                        "Failed to write CRL cache to disk"
                    );
                    tracing::debug!(
                        target: "sf_core::crl",
                        path = %dir.join(&file_name).display(),
                        error = %e,
                        "Failed to write CRL cache to disk"
                    );
                }
                Err(e) => {
                    let error_type = std::any::type_name_of_val(&e);
                    tracing::warn!(
                        target: "sf_core::crl",
                        path = %dir.join(&file_name).display(),
                        error_type,
                        "CRL cache disk-write task failed"
                    );
                    tracing::debug!(
                        target: "sf_core::crl",
                        path = %dir.join(&file_name).display(),
                        error = %e,
                        "CRL cache disk-write task failed"
                    );
                }
            }
        }
        let expires_at = match crate::tls::x509_utils::extract_crl_next_update(&fetched) {
            Ok(Some(dt)) => dt,
            _ => Utc::now() + self.config.validity_time,
        };
        if let Err(e) = self.put(CachedCrl {
            crl: fetched.clone(),
            download_time: Utc::now(),
            url: url.to_string(),
            expires_at,
            crl_number: crate::tls::x509_utils::extract_crl_number(&fetched)
                .ok()
                .flatten(),
        }) {
            tracing::warn!(
                target: "sf_core::crl",
                "Failed to put CRL into memory cache for url {url}: {e}"
            );
        }
        Ok((fetched, download_ms))
    }

    pub async fn get(&self, url: &str) -> Result<Vec<u8>, CrlError> {
        self.get_with_source(url).await.map(|(bytes, _)| bytes)
    }

    /// `Some` is the HTTP GET and body read. A memory or disk hit returns `None`.
    pub(crate) async fn get_with_source(
        &self,
        url: &str,
    ) -> Result<(Vec<u8>, Option<u64>), CrlError> {
        let start = std::time::Instant::now();
        if let Some(mem) = self.get_from_memory_cache(url).await? {
            let ms = start.elapsed().as_millis() as u64;
            self.metrics
                .get_ms
                .record(ms, &[KeyValue::new("source", "memory")]);
            self.metrics
                .get_total
                .add(1, &[KeyValue::new("source", "memory")]);
            return Ok((mem.crl, None));
        }
        let lock = self.get_url_lock(url)?;
        let _guard = lock.lock().await;
        if let Some(mem) = self.get_from_memory_cache(url).await? {
            return Ok((mem.crl, None));
        }

        if let Some(disk) = self.get_from_disk_cache(url).await? {
            let ms = start.elapsed().as_millis() as u64;
            self.metrics
                .get_ms
                .record(ms, &[KeyValue::new("source", "disk")]);
            self.metrics
                .get_total
                .add(1, &[KeyValue::new("source", "disk")]);
            return Ok((disk, None));
        }

        let (fetched, download_ms) = self.fetch_from_network_and_cache(url).await?;
        let ms = start.elapsed().as_millis() as u64;
        self.metrics
            .get_ms
            .record(ms, &[KeyValue::new("source", "network")]);
        self.metrics
            .get_total
            .add(1, &[KeyValue::new("source", "network")]);
        Ok((fetched, Some(download_ms)))
    }

    fn get_url_lock(&self, url: &str) -> Result<Arc<tokio::sync::Mutex<()>>, CrlError> {
        let mut locks = self.url_locks.lock().map_err(|e| {
            MutexPoisonedSnafu {
                message: format!("url_locks map poisoned: {e}"),
            }
            .build()
        })?;
        Ok(locks
            .entry(url.to_string())
            .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(())))
            .clone())
    }

    async fn fetch(&self, url: &str) -> Result<(Vec<u8>, u64), CrlError> {
        let start = std::time::Instant::now();
        self.maybe_sleep_backoff(url).await?;

        let http_ctx = HttpContext::new(Method::GET, url.to_string());
        let req_builder = || self.http_client.get(url);
        // Stream the body against a fixed size limit so an oversized CRL
        // response is bounded.
        let download_start = std::time::Instant::now();
        let bytes = match execute_bytes_with_retry_capped(
            req_builder,
            &http_ctx,
            &RetryPolicy::crl_download(std::time::Duration::from_secs(
                self.config.http_timeout.num_seconds() as u64,
            )),
            self.config.max_download_size,
        )
        .await
        {
            Ok(b) => b,
            Err(e) => {
                self.metrics.fetch_error_total.add(1, &[]);
                self.record_backoff_failure(url);
                return match e {
                    HttpError::ResponseTooLarge { size, max_size, .. } => {
                        crate::crl::error::DownloadSizeExceededSnafu {
                            url: url.to_string(),
                            size,
                            max_size,
                        }
                        .fail()
                    }
                    HttpError::Transport { source, .. } => Err(source).context(CrlDownloadSnafu {
                        url: url.to_string(),
                    }),
                    HttpError::DeadlineExceeded { .. }
                    | HttpError::TransportDeadlineExceeded { .. }
                    | HttpError::BodyReadDeadlineExceeded { .. }
                    | HttpError::RetryAfterExceeded { .. }
                    | HttpError::ResponseTimeout { .. }
                    | HttpError::BodyReadTimeout { .. }
                    | HttpError::MaxAttempts { .. } => {
                        crate::crl::error::HttpTimeoutSnafu {}.fail()
                    }
                };
            }
        };
        self.record_backoff_success(url)?;
        let download_ms = download_start.elapsed().as_millis() as u64;
        let ms = start.elapsed().as_millis() as u64;
        self.metrics.fetch_ms.record(ms, &[]);
        self.metrics.fetch_total.add(1, &[]);
        Ok((bytes, download_ms))
    }

    async fn maybe_sleep_backoff(&self, url: &str) -> Result<(), CrlError> {
        let (failures, last) = {
            let guard = self.backoff.lock().map_err(|e| {
                MutexPoisonedSnafu {
                    message: format!("backoff map poisoned: {e}"),
                }
                .build()
            })?;
            guard
                .get(url)
                .cloned()
                .unwrap_or((0, std::time::Instant::now()))
        };
        if failures == 0 {
            return Ok(());
        }
        let base_ms = 100u64;
        let cap_ms = 5_000u64;
        let exp: u32 = failures.min(5u32);
        let factor = 1u64.checked_shl(exp).unwrap_or(u64::MAX);
        let delay_ms = base_ms.saturating_mul(factor).min(cap_ms);
        let jitter = (rand::random::<u32>() % 100) as u64;
        let total_ms = delay_ms + jitter;
        let elapsed = last.elapsed();
        let needed = std::time::Duration::from_millis(total_ms);
        if elapsed < needed {
            tokio::time::sleep(needed - elapsed).await;
        }
        Ok(())
    }

    fn record_backoff_success(&self, url: &str) -> Result<(), CrlError> {
        let mut guard = self.backoff.lock().map_err(|e| {
            MutexPoisonedSnafu {
                message: format!("backoff map poisoned: {e}"),
            }
            .build()
        })?;
        guard.remove(url);
        Ok(())
    }

    fn record_backoff_failure(&self, url: &str) {
        let mut guard = self.backoff.lock_recover();
        let entry = guard
            .entry(url.to_string())
            .or_insert((0, std::time::Instant::now()));
        entry.0 = entry.0.saturating_add(1);
        entry.1 = std::time::Instant::now();
    }

    /// Evict in-memory CRLs that are past their `nextUpdate` or older than the
    /// configured cache validity time.
    fn cleanup_in_memory_cache(&self) {
        let now = Utc::now();
        let validity = self.config.validity_time;
        if let Some(memory) = &self.memory_cache
            && let Ok(mut cache) = memory.lock()
        {
            cache.retain(|url, entry| {
                let expired = now > entry.expires_at;
                let evicted = (now - entry.download_time) > validity;
                if expired || evicted {
                    tracing::debug!(
                        target: "sf_core::crl",
                        "evicting in-memory CRL for {url} (expired={expired}, evicted={evicted})"
                    );
                    false
                } else {
                    true
                }
            });
        }
    }

    /// Remove on-disk CRL files whose `nextUpdate` is older than
    /// `on_disk_cache_removal_delay` ago. Expired files are kept for that delay
    /// to aid debugging. Failures are logged, never fatal.
    async fn cleanup_on_disk_cache(&self) {
        let Some(dir) = self.config.cache_dir.as_deref() else {
            return;
        };
        let removal_delay = self.config.on_disk_cache_removal_delay;
        let now = Utc::now();

        let mut entries = match tokio::fs::read_dir(dir).await {
            Ok(e) => e,
            Err(e) => {
                tracing::debug!(
                    target: "sf_core::crl",
                    dir = %dir.display(),
                    error = %e,
                    "failed to read CRL cache dir for cleanup"
                );
                return;
            }
        };

        while let Ok(Some(entry)) = entries.next_entry().await {
            let path = entry.path();
            match entry.metadata().await {
                Ok(m) if m.is_file() => {}
                _ => continue,
            }
            let Ok(bytes) = tokio::fs::read(&path).await else {
                continue;
            };
            // Only remove files we can parse and that are past nextUpdate +
            // removal_delay; unparseable files are left untouched (they may be
            // partially written or belong to another tool).
            if let Ok(Some(next_update)) = crate::tls::x509_utils::extract_crl_next_update(&bytes)
                && now > next_update + removal_delay
            {
                if let Err(e) = tokio::fs::remove_file(&path).await {
                    let error_type = std::any::type_name_of_val(&e);
                    tracing::warn!(
                        target: "sf_core::crl",
                        path = %path.display(),
                        error_type,
                        "failed to remove expired CRL file"
                    );
                    tracing::debug!(
                        target: "sf_core::crl",
                        path = %path.display(),
                        error = %e,
                        "failed to remove expired CRL file"
                    );
                } else {
                    tracing::debug!(
                        target: "sf_core::crl",
                        path = %path.display(),
                        "removed expired CRL file"
                    );
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::crl::config::MIN_REFRESH_RETRY;
    use crate::tls::revocation::RevocationOutcome;
    use tokio::runtime::Builder;
    use tokio::time::timeout;

    #[test]
    fn url_digest_preserves_disk_cache_filename() {
        assert_eq!(
            CrlCache::url_digest("https://example.com/foo.crl"),
            "68ca88702d45a2e76f4994133f55d850551fe8f064465e97cef9b390620003a9"
        );
    }

    fn test_config() -> CrlConfig {
        CrlConfig {
            enable_memory_caching: true,
            enable_disk_caching: false,
            ..Default::default()
        }
    }

    #[test]
    fn is_orphan_temp_name_matches_crl_temp_pattern_only() {
        assert!(is_orphan_temp_name(&format!(
            "{TEMP_PREFIX}abc{TEMP_SUFFIX}"
        )));
        assert!(!is_orphan_temp_name(&"a".repeat(64)));
        // A clock-probe temp must never be seen as an orphan.
        assert!(!is_orphan_temp_name(&format!("{PROBE_PREFIX}abc")));
    }

    #[test]
    fn should_reap_never_overrides_a_live_writer() {
        use std::time::{Duration, SystemTime};
        let threshold = Duration::from_secs(60 * 60);
        let now = SystemTime::now();
        let ancient = Some(now - Duration::from_secs(24 * 60 * 60));

        // Lock free -> reap, authoritatively, regardless of age inputs.
        assert!(should_reap(LockOutcome::Free, None, None, threshold));
        // Contention means a live writer holds it: NEVER reap, no matter how
        // "old" the file looks. This is the core invariant.
        assert!(!should_reap(
            LockOutcome::Contended,
            Some(now),
            ancient,
            threshold
        ));
    }

    #[test]
    fn should_reap_age_backstop_is_fail_closed() {
        use std::time::{Duration, SystemTime};
        let threshold = Duration::from_secs(60 * 60);
        let now = SystemTime::now();
        let old = Some(now - Duration::from_secs(2 * 60 * 60));

        // Unsupported + demonstrably old in the FS clock domain -> reap.
        assert!(should_reap(
            LockOutcome::Unsupported,
            Some(now),
            old,
            threshold
        ));
        // Too young -> keep.
        assert!(!should_reap(
            LockOutcome::Unsupported,
            Some(now),
            Some(now - Duration::from_secs(60)),
            threshold
        ));
        // No filesystem clock (probe failed) -> fail closed.
        assert!(!should_reap(LockOutcome::Unsupported, None, old, threshold));
        // Unreadable mtime -> fail closed.
        assert!(!should_reap(
            LockOutcome::Unsupported,
            Some(now),
            None,
            threshold
        ));
        // Future-dated mtime (skew/tampering) -> fail closed.
        assert!(!should_reap(
            LockOutcome::Unsupported,
            Some(now),
            Some(now + Duration::from_secs(60 * 60)),
            threshold
        ));
    }

    #[test]
    fn crl_applicability_enforces_dp_and_type() {
        // EE cert case, DP URI must match when present
        let is_ca = false;
        let url = "http://example/crl";
        let scope_match = crate::tls::x509_utils::IdpScope {
            only_user: true,
            only_ca: false,
            only_attribute: false,
            indirect_crl: false,
            has_only_some_reasons: false,
            dp_uris: Some(vec![url.to_string()]),
        };
        let scope_mismatch = crate::tls::x509_utils::IdpScope {
            dp_uris: Some(vec!["http://other".into()]),
            ..scope_match.clone()
        };
        let scope_relname = crate::tls::x509_utils::IdpScope {
            dp_uris: Some(vec![]),
            ..scope_match.clone()
        };
        let scope_type_mismatch = crate::tls::x509_utils::IdpScope {
            only_user: false,
            only_ca: true,
            dp_uris: None,
            ..scope_match.clone()
        };

        assert!(CrlCache::crl_applicable_for_cert(
            Some(scope_match.clone()),
            is_ca,
            url
        ));
        assert!(!CrlCache::crl_applicable_for_cert(
            Some(scope_mismatch),
            is_ca,
            url
        ));
        assert!(!CrlCache::crl_applicable_for_cert(
            Some(scope_relname),
            is_ca,
            url
        ));
        assert!(!CrlCache::crl_applicable_for_cert(
            Some(scope_type_mismatch),
            is_ca,
            url
        ));

        // CA cert case: only_user should reject
        let is_ca = true;
        let scope_only_user = crate::tls::x509_utils::IdpScope {
            only_user: true,
            only_ca: false,
            dp_uris: None,
            ..scope_match.clone()
        };
        assert!(!CrlCache::crl_applicable_for_cert(
            Some(scope_only_user),
            is_ca,
            url
        ));

        // No DP (None) and no type flags => applicable
        let is_ca = false;
        let scope_no_dp = crate::tls::x509_utils::IdpScope {
            only_user: false,
            only_ca: false,
            only_attribute: false,
            indirect_crl: false,
            has_only_some_reasons: false,
            dp_uris: None,
        };
        assert!(CrlCache::crl_applicable_for_cert(
            Some(scope_no_dp),
            is_ca,
            url
        ));
    }

    #[test]
    fn put_prefers_higher_crl_number() {
        let cache = CrlCache::new(test_config(), &RootStoreProvider::new()).expect("cache");
        let url = "http://example/crl".to_string();
        let future = Utc::now() + chrono::Duration::hours(1);

        let high = CachedCrl {
            crl: vec![1],
            download_time: Utc::now(),
            url: url.clone(),
            expires_at: future,
            crl_number: Some(11),
        };
        let low = CachedCrl {
            crl: vec![],
            download_time: Utc::now(),
            url: url.clone(),
            expires_at: future,
            crl_number: Some(10),
        };

        cache.put(low).expect("put low");
        cache.put(high).expect("put high");
        let got = cache.get_cached(&url).expect("ok").expect("present");
        assert_eq!(got.crl_number, Some(11));
    }

    #[test]
    fn put_ignores_lower_or_equal_crl_number() {
        let cache = CrlCache::new(test_config(), &RootStoreProvider::new()).expect("cache");
        let url = "http://example/crl".to_string();
        let future = Utc::now() + chrono::Duration::hours(1);

        let high = CachedCrl {
            crl: vec![],
            download_time: Utc::now(),
            url: url.clone(),
            expires_at: future,
            crl_number: Some(20),
        };
        let eq = CachedCrl {
            crl: vec![],
            download_time: Utc::now(),
            url: url.clone(),
            expires_at: future,
            crl_number: Some(20),
        };
        let low = CachedCrl {
            crl: vec![],
            download_time: Utc::now(),
            url: url.clone(),
            expires_at: future,
            crl_number: Some(19),
        };

        cache.put(high).expect("put high");
        cache.put(eq).expect("put eq");
        cache.put(low).expect("put low");
        let got = cache.get_cached(&url).expect("ok").expect("present");
        assert_eq!(got.crl_number, Some(20));
    }

    #[tokio::test]
    async fn should_advance_download_time_when_the_same_crl_is_put_again() {
        let signed_der = crl_fixture(CrlBytes::Signed {
            revoked_serials: vec![],
        })
        .await
        .crl_der()
        .to_vec();
        let cache = CrlCache::new(test_config(), &RootStoreProvider::new()).expect("cache");
        let now = Utc::now();
        let crl = |url: &str, crl_number, bytes: &[u8], download_time| CachedCrl {
            crl: bytes.to_vec(),
            download_time,
            url: url.to_string(),
            expires_at: now + chrono::Duration::days(7),
            crl_number,
        };
        let cached = |url: &str| cache.get_cached(url).expect("ok").expect("present");
        let downloaded = |url: &str| cached(url).download_time;
        let earlier = now - chrono::Duration::hours(10);

        let numbered = "http://example/numbered.crl";
        cache.put(crl(numbered, Some(20), b"a", earlier)).unwrap();
        cache
            .put(crl(
                numbered,
                Some(19),
                b"b",
                now - chrono::Duration::hours(1),
            ))
            .unwrap();
        assert_eq!(downloaded(numbered), earlier);
        cache.put(crl(numbered, Some(20), b"a", now)).unwrap();
        assert_eq!(downloaded(numbered), now);
        cache
            .put(crl(
                numbered,
                Some(20),
                b"c",
                now + chrono::Duration::hours(1),
            ))
            .unwrap();
        assert_eq!(downloaded(numbered), now);
        assert_eq!(cached(numbered).crl, b"a");

        let unnumbered = "http://example/unnumbered.crl";
        cache
            .put(crl(unnumbered, None, &signed_der, earlier))
            .unwrap();
        cache
            .put(CachedCrl {
                expires_at: now + chrono::Duration::days(8),
                ..crl(unnumbered, None, &signed_der, now)
            })
            .unwrap();
        assert_eq!(downloaded(unnumbered), now);
        assert_eq!(
            cached(unnumbered).expires_at,
            now + chrono::Duration::days(8)
        );
    }

    #[test]
    fn half_life_helpers_work_before_and_after_threshold() {
        let now = Utc::now();
        let entry = CachedCrl {
            crl: vec![],
            download_time: now - chrono::Duration::hours(1),
            url: "http://example/crl".to_string(),
            expires_at: now + chrono::Duration::hours(1),
            crl_number: Some(1),
        };
        // Half-life is exactly `now`
        let before =
            CrlCache::compute_half_life_duration(&entry, now - chrono::Duration::seconds(1));
        assert!(before.is_some());
        assert!(before.unwrap() > std::time::Duration::from_millis(0));
        assert!(
            CrlCache::compute_half_life_duration(&entry, now - chrono::Duration::seconds(1))
                .unwrap()
                > std::time::Duration::from_millis(0)
        );

        let at = CrlCache::compute_half_life_duration(&entry, now);
        assert_eq!(at, Some(std::time::Duration::from_secs(0)));
        assert_eq!(
            CrlCache::compute_half_life_duration(&entry, now),
            Some(std::time::Duration::from_secs(0))
        );

        let after =
            CrlCache::compute_half_life_duration(&entry, now + chrono::Duration::seconds(1));
        assert_eq!(after, Some(std::time::Duration::from_secs(0)));
        assert_eq!(
            CrlCache::compute_half_life_duration(&entry, now + chrono::Duration::seconds(1)),
            Some(std::time::Duration::from_secs(0))
        );
    }

    #[test]
    fn should_bound_the_next_refresh_delay() {
        use chrono::Duration as Age;
        use std::time::Duration;

        let now = Utc::now();
        let delay = |downloaded_ago: Age, expires_in: Age| {
            CrlCache::next_refresh_delay(
                &CachedCrl {
                    crl: vec![],
                    download_time: now - downloaded_ago,
                    url: "http://example/crl".to_string(),
                    expires_at: now + expires_in,
                    crl_number: Some(1),
                },
                MIN_REFRESH_RETRY,
                now,
            )
        };

        assert_eq!(
            delay(Age::hours(1), Age::hours(3)),
            Some(Duration::from_secs(3600))
        );
        assert_eq!(
            delay(Age::hours(3), Age::hours(1)),
            Some(Duration::from_secs(1800))
        );
        assert_eq!(
            delay(Age::hours(3), Age::seconds(90)),
            Some(MIN_REFRESH_RETRY)
        );
        assert_eq!(delay(Age::hours(3), Age::seconds(60)), None);
        assert_eq!(
            delay(Age::zero(), Age::seconds(90)),
            Some(MIN_REFRESH_RETRY)
        );
        assert_eq!(delay(Age::zero(), Age::seconds(60)), None);
        assert_eq!(delay(Age::hours(3), Age::hours(-1)), None);
        assert_eq!(delay(Age::zero(), Age::days(3650)), Some(MAX_REFRESH_DELAY));
    }

    #[tokio::test(start_paused = true)]
    async fn should_back_off_when_a_refresh_leaves_the_entry_unchanged() {
        use std::time::Duration;

        let cache = CrlCache::new(test_config(), &RootStoreProvider::new()).expect("cache");
        let now = Utc::now();
        let mut schedule = RefreshSchedule::default();
        let tolerance = Duration::from_secs(1);

        for (url, expires_in, expected) in [
            (
                "http://example/hours.crl",
                chrono::Duration::hours(4),
                Duration::from_secs(2 * 60 * 60),
            ),
            (
                "http://example/seconds.crl",
                chrono::Duration::seconds(90),
                MIN_REFRESH_RETRY,
            ),
        ] {
            cache
                .put(CachedCrl {
                    crl: vec![],
                    download_time: now - chrono::Duration::hours(20),
                    url: url.to_string(),
                    expires_at: now + expires_in,
                    crl_number: Some(1),
                })
                .expect("put");
            let before = tokio::time::Instant::now();

            cache.reschedule_url(&mut schedule, url).await;

            let delay = schedule
                .deadline(url)
                .expect("reschedule_url should schedule the entry")
                - before;
            assert!(
                delay >= MIN_REFRESH_RETRY && delay <= expected && delay + tolerance >= expected,
                "{url}: expected about {expected:?}, scheduled after {delay:?}"
            );
        }
    }

    #[tokio::test(start_paused = true)]
    async fn should_reschedule_a_popped_url_at_half_its_remaining_lifetime() {
        use std::time::Duration;

        let cache = CrlCache::new(test_config(), &RootStoreProvider::new()).expect("cache");
        let url = "http://example/crl";
        let now = Utc::now();
        cache
            .put(CachedCrl {
                crl: vec![],
                download_time: now - chrono::Duration::hours(3),
                url: url.to_string(),
                expires_at: now + chrono::Duration::hours(1),
                crl_number: Some(1),
            })
            .expect("put");
        let mut schedule = RefreshSchedule::default();
        schedule.schedule(url, Duration::ZERO);
        let popped = schedule.next().await.expect("due");
        let before = tokio::time::Instant::now();

        cache.reschedule_url(&mut schedule, &popped).await;

        assert_eq!(schedule.len(), 1);
        let delay = schedule
            .deadline(url)
            .expect("reschedule_url should schedule a cached URL")
            - before;
        let half_remaining = Duration::from_secs(30 * 60);
        assert!(
            delay <= half_remaining && delay + Duration::from_secs(1) >= half_remaining,
            "scheduled in {delay:?}, expected about {half_remaining:?}"
        );
    }

    #[tokio::test]
    async fn should_unschedule_a_url_that_is_no_longer_cached() {
        let cache = CrlCache::new(test_config(), &RootStoreProvider::new()).expect("cache");
        let url = "http://example/crl";
        let mut schedule = RefreshSchedule::default();
        schedule.schedule(url, std::time::Duration::from_secs(3600));

        cache.reschedule_url(&mut schedule, url).await;

        assert!(schedule.is_empty());
    }

    #[tokio::test(start_paused = true)]
    async fn should_unschedule_a_cached_crl_that_expires_within_the_retry_floor() {
        let cache = CrlCache::new(test_config(), &RootStoreProvider::new()).expect("cache");
        let url = "http://example/crl";
        let now = Utc::now();
        cache
            .put(CachedCrl {
                crl: vec![],
                download_time: now - chrono::Duration::hours(1),
                url: url.to_string(),
                expires_at: now + chrono::Duration::seconds(30),
                crl_number: Some(1),
            })
            .expect("put");
        let mut schedule = RefreshSchedule::default();
        schedule.schedule(url, std::time::Duration::from_secs(3600));

        cache.reschedule_url(&mut schedule, url).await;

        assert!(schedule.is_empty());
    }

    #[tokio::test]
    async fn should_reschedule_a_crl_whose_refresh_download_fails() {
        use std::time::Duration;
        use wiremock::matchers::method;
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(404))
            .expect(1)
            .mount(&server)
            .await;
        let cache =
            Arc::new(CrlCache::new(test_config(), &RootStoreProvider::new()).expect("cache"));
        let url = format!("{}/crl", server.uri());
        let now = Utc::now();
        cache
            .put(CachedCrl {
                crl: vec![],
                download_time: now - chrono::Duration::hours(3),
                url: url.clone(),
                expires_at: now + chrono::Duration::hours(1),
                crl_number: Some(1),
            })
            .expect("put");

        Arc::clone(&cache).refresh_one(url.clone()).await;
        let mut schedule = RefreshSchedule::default();
        let before = tokio::time::Instant::now();
        cache.reschedule_url(&mut schedule, &url).await;

        let delay = schedule
            .deadline(&url)
            .expect("a failed refresh keeps the cached CRL scheduled")
            - before;
        let half_remaining = Duration::from_secs(30 * 60);
        let tolerance = Duration::from_secs(5);
        assert!(
            delay <= half_remaining + tolerance && delay + tolerance >= half_remaining,
            "scheduled in {delay:?}, expected about {half_remaining:?}"
        );
    }

    #[test]
    #[tracing_test::traced_test]
    fn should_clear_the_scheduler_and_log_when_the_refresher_panics() {
        let cache =
            Arc::new(CrlCache::new(test_config(), &RootStoreProvider::new()).expect("cache"));
        let (tx, _rx) = tokio::sync::mpsc::channel(1);
        *cache.scheduler_tx.lock_recover() = Some(tx.clone());
        let guard = SchedulerGuard {
            cache: Arc::clone(&cache),
            tx,
        };
        let dispatch = tracing::dispatcher::get_default(|d| d.clone());
        let span = tracing::Span::current();

        let joined = std::thread::spawn(move || {
            let _log_guard = tracing::dispatcher::set_default(&dispatch);
            let _span = span.enter();
            let _guard = guard;
            panic!("refresher bug");
        })
        .join();

        assert!(joined.is_err());
        assert!(!cache.scheduler_is_published());
        assert!(logs_contain(
            "CRL background refresher stopped after a panic"
        ));
    }

    #[test]
    fn should_keep_a_newer_scheduler_when_an_old_refresher_exits() {
        let cache =
            Arc::new(CrlCache::new(test_config(), &RootStoreProvider::new()).expect("cache"));
        let (old_tx, _old_rx) = tokio::sync::mpsc::channel(1);
        let (new_tx, _new_rx) = tokio::sync::mpsc::channel(1);
        let old_guard = SchedulerGuard {
            cache: Arc::clone(&cache),
            tx: old_tx,
        };
        *cache.scheduler_tx.lock_recover() = Some(new_tx.clone());

        drop(old_guard);

        assert!(
            cache
                .scheduler_tx
                .lock_recover()
                .as_ref()
                .is_some_and(|published| published.same_channel(&new_tx))
        );
    }

    fn cached_crl_for(url: &str) -> CachedCrl {
        let now = Utc::now();
        CachedCrl {
            crl: vec![],
            download_time: now,
            url: url.to_string(),
            expires_at: now + chrono::Duration::days(7),
            crl_number: Some(1),
        }
    }

    #[test]
    #[tracing_test::traced_test]
    fn should_warn_when_the_refresh_schedule_queue_is_full() {
        let cache = CrlCache::new(test_config(), &RootStoreProvider::new()).expect("cache");
        let (tx, _rx) = tokio::sync::mpsc::channel(1);
        tx.try_send(SchedulerMsg::Schedule("http://example/other.crl".into()))
            .expect("fill the queue");
        *cache.scheduler_tx.lock_recover() = Some(tx);

        cache
            .put(cached_crl_for("http://example/full.crl?token=secret"))
            .expect("put");

        assert!(logs_contain(
            "CRL refresh scheduler queue is full; example/full.crl will refresh on demand"
        ));
        assert!(!logs_contain("token=secret"));
    }

    #[test]
    #[tracing_test::traced_test]
    fn should_not_warn_when_the_refresh_scheduler_has_stopped() {
        let cache = CrlCache::new(test_config(), &RootStoreProvider::new()).expect("cache");
        let (tx, rx) = tokio::sync::mpsc::channel(1);
        drop(rx);
        *cache.scheduler_tx.lock_recover() = Some(tx);

        cache
            .put(cached_crl_for("http://example/stopped.crl"))
            .expect("put");

        assert!(!logs_contain("CRL refresh scheduler queue is full"));
    }

    #[test]
    fn cancelled_refresher_thread_exits_and_clears_scheduler() {
        let cache =
            Arc::new(CrlCache::new(test_config(), &RootStoreProvider::new()).expect("cache"));
        let refresher =
            CrlCache::spawn_background_refresher(cache.clone()).expect("refresher thread");
        cache.wait_for_scheduler(true);

        let (done_tx, done_rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            drop(refresher);
            let _ = done_tx.send(());
        });
        done_rx
            .recv_timeout(std::time::Duration::from_secs(10))
            .expect("dropping the refresher should return once its thread has exited");
        assert!(cache.scheduler_tx.lock_recover().is_none());
    }

    #[test]
    fn a_new_manager_publishes_a_new_scheduler_channel() {
        let first = crate::crl::CrlManager::new();
        let first_cache = first
            .cache(test_config(), &RootStoreProvider::new().snapshot())
            .expect("first cache");
        first_cache.wait_for_scheduler(true);
        let first_tx = first_cache
            .scheduler_tx
            .lock_recover()
            .clone()
            .expect("first scheduler");
        drop(first);
        first_cache.wait_for_scheduler(false);
        assert!(
            first_tx
                .try_send(SchedulerMsg::Schedule("stale".into()))
                .is_err(),
            "dropping the manager must drop the previous scheduler receiver"
        );

        let second = crate::crl::CrlManager::new();
        let second_cache = second
            .cache(test_config(), &RootStoreProvider::new().snapshot())
            .expect("second cache");
        second_cache.wait_for_scheduler(true);
        let second_tx = second_cache
            .scheduler_tx
            .lock_recover()
            .clone()
            .expect("second scheduler");
        assert!(
            second_tx
                .try_send(SchedulerMsg::Schedule("restarted".into()))
                .is_ok()
        );
        drop(second);
    }

    #[test]
    fn scheduler_is_notified_on_put() {
        let cache = CrlCache::new(test_config(), &RootStoreProvider::new()).expect("cache");
        let (tx, mut rx) = tokio::sync::mpsc::channel::<SchedulerMsg>(1);
        // Set scheduler sender for test
        *cache.scheduler_tx.lock_recover() = Some(tx);

        let url = "http://example/crl".to_string();
        let entry = CachedCrl {
            crl: vec![1, 2, 3],
            download_time: Utc::now(),
            url: url.clone(),
            expires_at: Utc::now() + chrono::Duration::hours(1),
            crl_number: Some(1),
        };
        cache.put(entry).expect("put");

        // Await a notification briefly
        let rt = Builder::new_current_thread().enable_all().build().unwrap();
        rt.block_on(async {
            let msg = timeout(std::time::Duration::from_millis(200), rx.recv())
                .await
                .expect("timed out");
            match msg {
                Some(SchedulerMsg::Schedule(u)) => assert_eq!(u, url),
                other => panic!("unexpected msg: {:?}", other),
            }
        });
    }

    #[cfg(unix)]
    #[test]
    fn should_write_crl_with_owner_only_permissions() {
        use std::os::unix::fs::PermissionsExt;
        use tempfile::TempDir;
        let dir = TempDir::new().unwrap();
        write_crl_atomic(dir.path(), "test-entry", b"crl data").unwrap();
        let path = dir.path().join("test-entry");
        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(
            mode, 0o600,
            "CRL cache file must have owner-only (0o600) permissions"
        );
    }

    /// Disk cleanup must never delete files it cannot parse as a CRL — those may
    /// be partially written, or belong to another tool sharing the cache dir —
    /// and must be a safe no-op when disk caching is disabled or the directory
    /// is absent.
    #[tokio::test]
    async fn cleanup_on_disk_cache_is_safe() {
        use tempfile::TempDir;
        let dir = TempDir::new().unwrap();
        let garbage = dir
            .path()
            .join(CrlCache::url_digest("http://example/foo.crl"));
        tokio::fs::write(&garbage, b"not a crl").await.unwrap();
        let foreign = dir.path().join("some-other-file.txt");
        tokio::fs::write(&foreign, b"hello").await.unwrap();

        let cfg = CrlConfig {
            enable_disk_caching: true,
            enable_memory_caching: false,
            cache_dir: Some(dir.path().to_path_buf()),
            ..Default::default()
        };
        let cache = CrlCache::new(cfg, &RootStoreProvider::new()).unwrap();
        cache.cleanup_on_disk_cache().await;

        // Unparseable and foreign files are preserved.
        assert!(garbage.exists(), "unparseable CRL file must not be removed");
        assert!(foreign.exists(), "foreign file must not be removed");

        // Disabled disk caching → no-op even if a dir is configured.
        let disabled = CrlCache::new(
            CrlConfig {
                enable_disk_caching: false,
                enable_memory_caching: false,
                cache_dir: Some(dir.path().to_path_buf()),
                ..Default::default()
            },
            &RootStoreProvider::new(),
        )
        .unwrap();
        disabled.cleanup_on_disk_cache().await;
        assert!(garbage.exists());

        // Missing directory → no panic.
        let missing = CrlCache::new(
            CrlConfig {
                enable_disk_caching: true,
                enable_memory_caching: false,
                cache_dir: Some(dir.path().join("does-not-exist")),
                ..Default::default()
            },
            &RootStoreProvider::new(),
        )
        .unwrap();
        missing.cleanup_on_disk_cache().await;
    }

    #[tokio::test]
    #[tracing_test::traced_test]
    async fn should_warn_when_file_permission_check_is_disabled() {
        use tempfile::TempDir;
        let dir = TempDir::new().unwrap();
        let cfg = CrlConfig {
            enable_disk_caching: true,
            enable_memory_caching: false,
            cache_dir: Some(dir.path().to_path_buf()),
            unsafe_skip_file_permissions_check: true,
            ..Default::default()
        };
        let cache = CrlCache::new(cfg, &RootStoreProvider::new()).unwrap();
        let server = wiremock::MockServer::start().await;
        wiremock::Mock::given(wiremock::matchers::method("GET"))
            .respond_with(wiremock::ResponseTemplate::new(404))
            .mount(&server)
            .await;
        let _ = cache.get(&format!("{}/test.crl", server.uri())).await;
        assert!(logs_contain(
            "File permission check is disabled for CRL cache"
        ));
    }

    /// Production CRL download honors `CrlConfig::max_download_size` (the
    /// user-tunable `crl_max_download_size`): a CRL whose body exceeds the cap
    /// is rejected as `DownloadSizeExceeded` instead of being buffered, so an
    /// oversized response is bounded.
    #[tokio::test]
    async fn fetch_rejects_crl_body_exceeding_max_download_size() {
        use wiremock::matchers::method;
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        let max_download_size = 1024usize;
        let oversized = vec![0u8; max_download_size + 1];
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(oversized))
            .mount(&server)
            .await;

        let cache = CrlCache::new(
            CrlConfig {
                max_download_size,
                ..test_config()
            },
            &RootStoreProvider::new(),
        )
        .expect("cache");

        let url = format!("{}/some.crl", server.uri());
        let err = cache
            .fetch(&url)
            .await
            .expect_err("oversized CRL must be rejected");
        assert!(
            matches!(
                err,
                CrlError::DownloadSizeExceeded { max_size, .. } if max_size == max_download_size
            ),
            "expected DownloadSizeExceeded with max_size={max_download_size}, got: {err:?}"
        );
    }

    #[cfg(unix)]
    struct HomeChangeRun {
        home_at_creation: tempfile::TempDir,
        home_later: tempfile::TempDir,
        default_dir: PathBuf,
        url: String,
        from_disk: Option<Vec<u8>>,
    }

    #[cfg(unix)]
    async fn fetch_after_home_changes(cache_dir: Option<PathBuf>) -> HomeChangeRun {
        use crate::crl::CrlManager;
        use crate::env_vars::{HOME, XDG_CACHE_HOME};
        use wiremock::matchers::method;
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(b"crl".to_vec()))
            .mount(&server)
            .await;
        let home_at_creation = tempfile::tempdir().unwrap();
        let home_later = tempfile::tempdir().unwrap();

        let (manager, default_dir) = temp_env::with_vars(
            [
                (HOME, Some(home_at_creation.path())),
                (XDG_CACHE_HOME, None),
            ],
            || {
                (
                    CrlManager::new(),
                    CrlConfig::default_cache_dir().expect("default dir"),
                )
            },
        );

        let url = format!("{}/some.crl", server.uri());
        let from_disk = temp_env::async_with_vars(
            [(HOME, Some(home_later.path())), (XDG_CACHE_HOME, None)],
            async {
                let cache = manager
                    .cache(
                        CrlConfig {
                            enable_disk_caching: true,
                            cache_dir,
                            ..test_config()
                        },
                        &RootStoreProvider::new().snapshot(),
                    )
                    .expect("cache");
                cache
                    .fetch_from_network_and_cache(&url)
                    .await
                    .expect("fetch");
                cache.get_from_disk_cache(&url).await.expect("disk read")
            },
        )
        .await;

        HomeChangeRun {
            home_at_creation,
            home_later,
            default_dir,
            url,
            from_disk,
        }
    }

    #[cfg(unix)]
    fn dir_is_empty(dir: &Path) -> bool {
        std::fs::read_dir(dir).unwrap().next().is_none()
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn should_use_the_default_disk_cache_dir_resolved_at_manager_creation() {
        let run = fetch_after_home_changes(None).await;

        assert!(
            run.default_dir
                .join(CrlCache::url_digest(&run.url))
                .exists(),
            "CRL should be written under the directory resolved at manager creation"
        );
        assert_eq!(run.from_disk.as_deref(), Some(b"crl".as_slice()));
        assert!(
            dir_is_empty(run.home_later.path()),
            "nothing should be written under the HOME set after manager creation"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn should_prefer_an_explicit_disk_cache_dir_over_the_default() {
        let explicit_parent = tempfile::tempdir().unwrap();
        let explicit = explicit_parent.path().join("crl");

        let run = fetch_after_home_changes(Some(explicit.clone())).await;

        assert!(
            explicit.join(CrlCache::url_digest(&run.url)).exists(),
            "CRL should be written under the explicit cache_dir"
        );
        assert_eq!(run.from_disk.as_deref(), Some(b"crl".as_slice()));
        assert!(
            dir_is_empty(run.home_at_creation.path()),
            "nothing should be written under the HOME set at manager creation"
        );
        assert!(
            dir_is_empty(run.home_later.path()),
            "nothing should be written under the HOME set after manager creation"
        );
    }

    #[tokio::test]
    async fn should_not_write_to_disk_when_disk_caching_is_disabled() {
        use wiremock::matchers::method;
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(b"crl".to_vec()))
            .mount(&server)
            .await;
        let dir = tempfile::tempdir().unwrap();
        let cache = CrlCache::new(
            CrlConfig {
                enable_disk_caching: false,
                cache_dir: Some(dir.path().to_path_buf()),
                ..test_config()
            },
            &RootStoreProvider::new(),
        )
        .expect("cache");

        cache
            .fetch_from_network_and_cache(&format!("{}/some.crl", server.uri()))
            .await
            .expect("fetch");

        assert!(
            std::fs::read_dir(dir.path()).unwrap().next().is_none(),
            "disabled disk caching must not write to the configured cache_dir"
        );
    }

    /// A CRL within the configured cap downloads normally, confirming
    /// `max_download_size` is an upper bound rather than a fixed size.
    #[tokio::test]
    async fn fetch_accepts_crl_body_within_max_download_size() {
        use wiremock::matchers::method;
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        let max_download_size = 1024usize;
        let body = vec![7u8; max_download_size / 2];
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(body.clone()))
            .mount(&server)
            .await;

        let cache = CrlCache::new(
            CrlConfig {
                max_download_size,
                ..test_config()
            },
            &RootStoreProvider::new(),
        )
        .expect("cache");

        let url = format!("{}/some.crl", server.uri());
        let (bytes, _) = cache
            .fetch(&url)
            .await
            .expect("within-cap CRL must download");
        assert_eq!(bytes, body);
    }

    /// A symlinked cache entry is treated as a cache miss: the `O_NOFOLLOW`
    /// opener refuses to follow it, so `get_from_disk_cache` returns `None`
    /// rather than the symlink target's contents.
    #[cfg(unix)]
    #[tokio::test]
    async fn get_from_disk_cache_rejects_symlinked_entry() {
        use std::os::unix::fs::{PermissionsExt, symlink};
        use tempfile::TempDir;

        let dir = TempDir::new().unwrap();
        // Keep the cache dir owner-only so it passes the directory check and the
        // symlink — not directory permissions — is what forces the rejection.
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();

        // A regular file outside the cache dir, owner-only, as the symlink target.
        let target = dir.path().join("symlink-target");
        tokio::fs::write(&target, b"non-CRL bytes").await.unwrap();
        std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o600)).unwrap();

        // Plant a symlink at the exact path the cache derives for this URL.
        let url = "http://example/symlink.crl";
        let entry = dir.path().join(CrlCache::url_digest(url));
        symlink(&target, &entry).unwrap();

        let cache = CrlCache::new(
            CrlConfig {
                enable_disk_caching: true,
                enable_memory_caching: false,
                cache_dir: Some(dir.path().to_path_buf()),
                ..Default::default()
            },
            &RootStoreProvider::new(),
        )
        .unwrap();

        let got = cache
            .get_from_disk_cache(url)
            .await
            .expect("disk cache lookup must not error");
        assert!(
            got.is_none(),
            "a symlinked cache entry must be rejected (O_NOFOLLOW), got {got:?}"
        );
    }

    #[tokio::test]
    async fn should_emit_client_crl_stats_after_network_fetch() {
        let f = crl_fixture(CrlBytes::Signed {
            revoked_serials: vec![0xDEAD_BEEF],
        })
        .await;
        assert_eq!(
            f.check().await.expect("network check"),
            RevocationOutcome::NotRevoked
        );
        assert_eq!(
            f.check().await.expect("outcome-cache hit"),
            RevocationOutcome::NotRevoked
        );
        let memory_hit = f
            .cache
            .check_revocation(
                &f.ee_der,
                None,
                None,
                Some(Arc::clone(&f.roots)),
                Some(&f.crl.stats()),
            )
            .await
            .expect("memory-cache hit");
        assert_eq!(memory_hit, RevocationOutcome::NotRevoked);
        assert_eq!(f.server.received_requests().await.unwrap().len(), 1);
        assert_downloaded(&f.one_stat(), &f, 1);
    }

    #[tokio::test]
    async fn should_report_zero_revoked_certificates_for_an_empty_crl() {
        let f = crl_fixture(CrlBytes::Signed {
            revoked_serials: vec![],
        })
        .await;
        assert_eq!(
            f.check().await.expect("revocation check"),
            RevocationOutcome::NotRevoked
        );
        assert_downloaded(&f.one_stat(), &f, 0);
    }

    #[tokio::test]
    async fn should_emit_crl_stats_when_the_download_exceeds_the_cap() {
        let max_download_size = 1024usize;
        let f = crl_fixture_with(
            CrlBytes::Raw(vec![0u8; max_download_size + 1]),
            None,
            CrlConfig {
                max_download_size,
                ..test_config()
            },
            200,
            None,
        )
        .await;
        f.check().await.expect_err("oversized CRL must be rejected");
        assert_only_url(&f.one_stat(), &f.url);
    }

    #[tokio::test]
    async fn should_emit_crl_stats_when_the_body_is_not_a_crl() {
        let f = crl_fixture(CrlBytes::Raw(b"not-a-crl".to_vec())).await;
        f.check()
            .await
            .expect_err("a body that is not a CRL fails the check");
        let stat = f.one_stat();
        assert_eq!(stat["crl_url"], f.url);
        assert_eq!(stat["crl_bytes"], f.crl_der().len() as i64);
        assert!(
            stat["crl_download_time_ms"]
                .as_i64()
                .is_some_and(|ms| ms >= 0)
        );
        assert!(stat.get("crl_parse_time_ms").is_none());
        assert!(stat.get("crl_revoked_certificates").is_none());
    }

    #[tokio::test]
    async fn should_emit_crl_stats_when_the_signature_check_fails() {
        let f = crl_fixture(CrlBytes::Signed {
            revoked_serials: vec![1],
        })
        .await;
        f.cache
            .check_revocation(&f.ee_der, None, None, None, Some(&f.crl.stats()))
            .await
            .expect_err("a CRL with no issuer fails the signature check");
        assert_downloaded(&f.one_stat(), &f, 1);
    }

    #[tokio::test]
    async fn should_emit_crl_stats_when_the_certificate_is_revoked() {
        let serial = 0xDEAD_BEEFu64;
        let f = crl_fixture_with(
            CrlBytes::Signed {
                revoked_serials: vec![serial],
            },
            Some(serial),
            test_config(),
            200,
            None,
        )
        .await;
        assert_eq!(
            f.check().await.expect("revocation check"),
            RevocationOutcome::Revoked {
                reason: None,
                revocation_time: None,
            }
        );
        assert_downloaded(&f.one_stat(), &f, 1);
    }

    #[tokio::test]
    async fn should_not_retry_crl_download_or_handshake_when_certificate_is_revoked() {
        use crate::config::retry::{BackoffConfig, Jitter, RetryPolicy};
        use crate::crl::config::CertRevocationCheckMode;
        use crate::http::retry::{HttpContext, execute_with_retry};
        use crate::tls::config::TlsConfig;
        use crate::tls::create_tls_client_with_config;
        use crate::tls::test_helpers::tls_server::RevokedLeafFixture;
        use std::time::Duration;

        let fixture = RevokedLeafFixture::start().await;
        let client = create_tls_client_with_config(
            TlsConfig {
                custom_root_store_path: Some(fixture.root_pem_path().to_path_buf()),
                crl_config: CrlConfig {
                    check_mode: CertRevocationCheckMode::Enabled,
                    enable_memory_caching: false,
                    enable_disk_caching: false,
                    allow_certificates_without_crl_url: true,
                    ..Default::default()
                },
                ..Default::default()
            },
            crate::crl::CrlManager::new().connection_crl(),
            RootStoreProvider::new(),
        )
        .unwrap();
        let policy = RetryPolicy {
            backoff: BackoffConfig {
                base: Duration::from_millis(1),
                factor: 1.0,
                cap: Duration::from_millis(1),
                jitter: Jitter::None,
            },
            ..RetryPolicy::default()
        };
        let target_url = fixture.server.url("/session/v1/login-request");
        let http_ctx =
            HttpContext::new(Method::POST, "/session/v1/login-request").allow_post_retry();

        let err = execute_with_retry(
            || client.post(&target_url),
            &http_ctx,
            &policy,
            |r| async move { Ok(r) },
        )
        .await
        .expect_err("revoked cert must fail");

        assert_eq!(
            fixture.server.handshakes(),
            1,
            "revoked cert must not retry TLS handshakes"
        );
        assert_eq!(
            fixture.crl_downloads().await,
            1,
            "revoked cert must download CRL only once"
        );
        assert!(
            format!("{err:?}").contains("end-entity certificate revoked"),
            "unexpected error: {err:?}"
        );
    }

    #[tokio::test]
    async fn should_emit_crl_stats_when_the_download_returns_not_found() {
        let f = crl_fixture_with(
            CrlBytes::Raw(b"missing".to_vec()),
            None,
            test_config(),
            404,
            None,
        )
        .await;
        f.check().await.expect_err("a 404 does not yield a CRL");
        assert_only_url(&f.one_stat(), &f.url);
    }

    #[tokio::test(start_paused = true)]
    async fn should_emit_crl_stats_when_the_connection_fails() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let closed = format!("http://{}/test-ca.crl", listener.local_addr().unwrap());
        drop(listener);
        let f = crl_fixture_with(
            CrlBytes::Raw(b"crl".to_vec()),
            None,
            test_config(),
            200,
            Some(closed),
        )
        .await;
        f.check()
            .await
            .expect_err("a closed CRL endpoint fails the download");
        assert_only_url(&f.one_stat(), &f.url);
    }

    #[tokio::test]
    async fn should_not_emit_crl_stats_on_a_disk_cache_hit() {
        let dir = tempfile::TempDir::new().unwrap();
        let f = crl_fixture_with(
            CrlBytes::Signed {
                revoked_serials: vec![],
            },
            None,
            CrlConfig {
                enable_memory_caching: false,
                enable_disk_caching: true,
                cache_dir: Some(dir.path().to_path_buf()),
                unsafe_skip_file_permissions_check: true,
                ..test_config()
            },
            200,
            None,
        )
        .await;
        f.check().await.expect("first check downloads the CRL");
        f.check().await.expect("second check reads the disk cache");
        assert_eq!(f.server.received_requests().await.unwrap().len(), 1);
        assert_downloaded(&f.one_stat(), &f, 0);
    }

    #[tokio::test]
    async fn should_emit_crl_stats_when_the_crl_covers_only_some_reasons() {
        let body = include_bytes!(
            "../../third_party/rustls-webpki/tests/crls/crl.idp.only_some_reasons.der"
        )
        .to_vec();
        let f = crl_fixture(CrlBytes::Raw(body)).await;
        let checked = f.check().await;
        assert!(
            matches!(checked, Ok(RevocationOutcome::NotDetermined)),
            "a reasons-limited CRL is not a full revocation answer, got {checked:?}"
        );
        let stat = f.one_stat();
        assert_eq!(stat["crl_url"], f.url);
        assert_eq!(stat["crl_bytes"], f.crl_der().len() as i64);
        assert!(stat["crl_download_time_ms"].is_number());
        assert!(stat["crl_parse_time_ms"].is_number());
        assert!(stat["crl_revoked_certificates"].is_number());
    }

    #[tokio::test]
    async fn outcome_cache_keys_a_top_intermediate_by_its_issuer_dn() {
        use crate::tls::test_helpers::x509 as th;
        use crate::tls::x509_utils::{issuer_der_hash, subject_der_hash};

        th::test_setup();
        let root_key = th::gen_key();
        let root = th::sign_cert(
            &th::gen_req("Root", &root_key),
            &th::make_name("Root"),
            &root_key,
            true,
        );
        let inter_key = th::gen_key();
        let inter = th::sign_cert(
            &th::gen_req("Inter", &inter_key),
            root.subject_name(),
            &root_key,
            true,
        );
        let root_der = root.to_der().unwrap();
        let inter_der = inter.to_der().unwrap();
        assert_eq!(issuer_der_hash(&inter_der), subject_der_hash(&root_der));
        assert_ne!(issuer_der_hash(&inter_der), subject_der_hash(&inter_der));

        let crl = crate::crl::CrlManager::new();
        let cache = crl
            .cache(
                test_config(),
                &crate::tls::RootStoreProvider::new().snapshot(),
            )
            .unwrap();
        cache.test_put_outcome(
            &th::serial_of(&inter),
            &inter_der,
            RevocationOutcome::Revoked {
                reason: None,
                revocation_time: None,
            },
            Utc::now() + chrono::Duration::days(5),
        );

        let checked = cache
            .check_revocation(
                &inter_der,
                Some(&inter_der),
                None,
                Some(Arc::new(th::make_root_store(&root_der))),
                None,
            )
            .await;
        assert!(
            matches!(checked, Ok(RevocationOutcome::Revoked { .. })),
            "a top intermediate whose issuer is in the root store hits the outcome cache, got {checked:?}"
        );
    }

    fn short_retry_config() -> CrlConfig {
        CrlConfig {
            min_refresh_retry: std::time::Duration::from_secs(1),
            ..test_config()
        }
    }

    async fn wait_for_scheduler_async(cache: &CrlCache, published: bool) {
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(10);
        while cache.scheduler_is_published() != published {
            assert!(
                tokio::time::Instant::now() < deadline,
                "scheduler published state did not become {published}"
            );
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    }

    async fn was_requested(server: &wiremock::MockServer, path: &str) -> bool {
        server
            .received_requests()
            .await
            .expect("wiremock records requests")
            .iter()
            .any(|request| request.url.path() == path)
    }

    fn per_request_crls() -> CrlBytes {
        CrlBytes::PerRequest {
            valid_for: time::Duration::seconds(8),
        }
    }

    #[tokio::test]
    async fn should_keep_refreshing_after_repeated_half_life_refreshes() {
        use tokio::time::Instant;

        let f = crl_fixture_with(per_request_crls(), None, short_retry_config(), 200, None).await;
        wait_for_scheduler_async(&f.cache, true).await;
        let tx = f
            .cache
            .scheduler_tx
            .lock_recover()
            .clone()
            .expect("scheduler published");
        f.check().await.expect("revocation check");

        let deadline = Instant::now() + std::time::Duration::from_secs(30);
        let mut second_download = None;
        let third_download = loop {
            assert!(!tx.is_closed(), "crl-refresh stopped");
            let downloads = f.downloads().await;
            if downloads >= 2 {
                second_download.get_or_insert_with(Instant::now);
            }
            if downloads >= 3 {
                break Instant::now();
            }
            assert!(
                Instant::now() < deadline,
                "only {downloads} CRL downloads in 30 s"
            );
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        };

        let gap = third_download - second_download.expect("second download observed");
        assert!(
            gap >= std::time::Duration::from_secs(2),
            "refreshes {gap:?} apart; the 1 s retry floor would put them about 1 s apart"
        );
    }

    #[tokio::test]
    async fn should_resume_refreshing_a_cached_crl_after_the_refresher_restarts() {
        let roots = RootStoreProvider::new();
        let f = crl_fixture_with(per_request_crls(), None, short_retry_config(), 200, None).await;
        wait_for_scheduler_async(&f.cache, true).await;
        f.check().await.expect("revocation check");
        f.crl.cancel_refresher();
        wait_for_scheduler_async(&f.cache, false).await;
        let downloads_before_restart = f.downloads().await;

        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(10);
        while !f.cache.scheduler_is_published() {
            f.crl
                .cache(short_retry_config(), &roots.snapshot())
                .expect("cache");
            assert!(
                tokio::time::Instant::now() < deadline,
                "cache() did not replace the finished refresher"
            );
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }

        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(30);
        while f.downloads().await <= downloads_before_restart {
            assert!(
                tokio::time::Instant::now() < deadline,
                "the restarted refresher did not refresh the cached CRL"
            );
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
    }

    #[tokio::test]
    async fn should_refresh_another_crl_while_a_slow_refresh_is_downloading() {
        use std::time::Duration;
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/slow.crl"))
            .respond_with(ResponseTemplate::new(200).set_delay(Duration::from_secs(8)))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/fast.crl"))
            .respond_with(ResponseTemplate::new(200))
            .mount(&server)
            .await;
        let cache = Arc::new(
            CrlCache::new(short_retry_config(), &RootStoreProvider::new()).expect("cache"),
        );
        let _refresher =
            CrlCache::spawn_background_refresher(Arc::clone(&cache)).expect("refresher thread");
        wait_for_scheduler_async(&cache, true).await;
        let due_in_a_second = |path: &str| {
            let now = Utc::now();
            CachedCrl {
                crl: vec![],
                download_time: now - chrono::Duration::seconds(10),
                url: format!("{}{path}", server.uri()),
                expires_at: now + chrono::Duration::seconds(3),
                crl_number: Some(1),
            }
        };

        cache.put(due_in_a_second("/slow.crl")).expect("put");
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        while !was_requested(&server, "/slow.crl").await {
            assert!(
                tokio::time::Instant::now() < deadline,
                "the slow refresh did not start"
            );
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        cache.put(due_in_a_second("/fast.crl")).expect("put");

        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        while !was_requested(&server, "/fast.crl").await {
            assert!(
                tokio::time::Instant::now() < deadline,
                "the fast refresh waited for the slow download"
            );
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    #[tokio::test]
    async fn should_retry_a_crl_whose_background_refresh_failed() {
        use std::time::Duration;
        use wiremock::matchers::method;
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(404))
            .mount(&server)
            .await;
        let cache = Arc::new(
            CrlCache::new(short_retry_config(), &RootStoreProvider::new()).expect("cache"),
        );
        let _refresher =
            CrlCache::spawn_background_refresher(Arc::clone(&cache)).expect("refresher thread");
        wait_for_scheduler_async(&cache, true).await;
        let now = Utc::now();

        cache
            .put(CachedCrl {
                crl: vec![],
                download_time: now - chrono::Duration::seconds(10),
                url: format!("{}/retry.crl", server.uri()),
                expires_at: now + chrono::Duration::seconds(6),
                crl_number: Some(1),
            })
            .expect("put");

        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        loop {
            let attempts = server
                .received_requests()
                .await
                .expect("wiremock records requests")
                .len();
            if attempts >= 2 {
                break;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "only {attempts} refresh attempts for a CRL whose download keeps failing"
            );
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    enum CrlBytes {
        Raw(Vec<u8>),
        Signed { revoked_serials: Vec<u64> },
        PerRequest { valid_for: time::Duration },
    }

    struct CrlFixture {
        // Declared before `server`: dropping `crl` stops the refresher before
        // wiremock returns `server` to its shared pool.
        crl: crate::crl::ConnectionCrl,
        server: wiremock::MockServer,
        cache: Arc<CrlCache>,
        ee_der: Vec<u8>,
        ca_der: Vec<u8>,
        roots: Arc<rustls::RootCertStore>,
        url: String,
        crl_der: Option<Vec<u8>>,
    }

    impl CrlFixture {
        fn crl_der(&self) -> &[u8] {
            self.crl_der
                .as_deref()
                .expect("the fixture serves the same CRL on every request")
        }

        async fn downloads(&self) -> usize {
            self.server
                .received_requests()
                .await
                .expect("wiremock records requests")
                .len()
        }

        async fn check(
            &self,
        ) -> Result<RevocationOutcome, crate::tls::revocation::RevocationError> {
            self.cache
                .check_revocation(
                    &self.ee_der,
                    Some(&self.ca_der),
                    None,
                    Some(Arc::clone(&self.roots)),
                    Some(&self.crl.stats()),
                )
                .await
        }

        fn one_stat(&self) -> serde_json::Value {
            let telemetry = super::super::stats_buffer::disconnected_session_telemetry(1);
            self.crl.flush_stats(&telemetry, 1);
            let messages = telemetry.raw_log_messages(1);
            let [message] = messages.as_slice() else {
                panic!("expected one client_crl_stats event, got {messages:?}");
            };
            serde_json::from_str(message).unwrap_or_else(|err| {
                panic!("client_crl_stats event is not json: {err}; body={message}")
            })
        }
    }

    fn assert_only_url(stat: &serde_json::Value, url: &str) {
        assert_eq!(stat["type"], "client_crl_stats");
        assert_eq!(stat["crl_url"], url);
        for field in [
            "crl_bytes",
            "crl_download_time_ms",
            "crl_parse_time_ms",
            "crl_revoked_certificates",
        ] {
            assert!(stat.get(field).is_none(), "{field} is set on {stat}");
        }
    }

    fn assert_downloaded(stat: &serde_json::Value, f: &CrlFixture, revoked_certificates: i64) {
        assert_eq!(stat["type"], "client_crl_stats");
        assert_eq!(stat["crl_url"], f.url);
        assert_eq!(stat["crl_bytes"], f.crl_der().len() as i64);
        assert_eq!(stat["crl_revoked_certificates"], revoked_certificates);
        for field in ["crl_download_time_ms", "crl_parse_time_ms"] {
            assert!(
                stat[field].as_i64().is_some_and(|ms| ms >= 0),
                "{field} is not a duration on {stat}"
            );
        }
    }

    async fn crl_fixture(body: CrlBytes) -> CrlFixture {
        crl_fixture_with(body, None, test_config(), 200, None).await
    }

    async fn crl_fixture_with(
        body: CrlBytes,
        ee_serial: Option<u64>,
        config: CrlConfig,
        status: u16,
        endpoint: Option<String>,
    ) -> CrlFixture {
        use crate::crl::CrlManager;
        use rcgen::{
            BasicConstraints, CertificateParams, CertificateRevocationListParams,
            CrlDistributionPoint, IsCa, KeyPair, KeyUsagePurpose, RevokedCertParams, SerialNumber,
        };
        use rustls::pki_types::CertificateDer;
        use wiremock::matchers::method;
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
        let ca_key = Arc::new(KeyPair::generate().expect("CA key"));
        let mut ca_params = CertificateParams::new(Vec::<String>::new()).unwrap();
        ca_params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
        ca_params.key_usages = vec![KeyUsagePurpose::KeyCertSign, KeyUsagePurpose::CrlSign];
        let ca_cert = Arc::new(ca_params.self_signed(&ca_key).expect("CA certificate"));
        let ca_der = ca_cert.der().to_vec();
        let sign_crl = |ca_cert: &rcgen::Certificate,
                        ca_key: &KeyPair,
                        crl_number: u64,
                        valid_for: time::Duration,
                        revoked_serials: &[u64]| {
            let now = time::OffsetDateTime::now_utc();
            CertificateRevocationListParams {
                this_update: now,
                next_update: now + valid_for,
                crl_number: SerialNumber::from(crl_number),
                issuing_distribution_point: None,
                revoked_certs: revoked_serials
                    .iter()
                    .map(|&serial| RevokedCertParams {
                        serial_number: SerialNumber::from(serial),
                        revocation_time: now,
                        reason_code: None,
                        invalidity_date: None,
                    })
                    .collect(),
                key_identifier_method: rcgen::KeyIdMethod::Sha256,
            }
            .signed_by(ca_cert, ca_key)
            .expect("signed CRL")
            .der()
            .to_vec()
        };
        type Body = Box<dyn Fn() -> Vec<u8> + Send + Sync>;
        let (crl_der, body): (Option<Vec<u8>>, Body) = match body {
            CrlBytes::Raw(bytes) => (Some(bytes.clone()), Box::new(move || bytes.clone())),
            CrlBytes::Signed { revoked_serials } => {
                let der = sign_crl(
                    &ca_cert,
                    &ca_key,
                    1,
                    time::Duration::days(7),
                    &revoked_serials,
                );
                (Some(der.clone()), Box::new(move || der.clone()))
            }
            CrlBytes::PerRequest { valid_for } => {
                let (ca_cert, ca_key) = (Arc::clone(&ca_cert), Arc::clone(&ca_key));
                let next_number = std::sync::atomic::AtomicU64::new(1);
                (
                    None,
                    Box::new(move || {
                        let number = next_number.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        sign_crl(&ca_cert, &ca_key, number, valid_for, &[])
                    }),
                )
            }
        };

        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .respond_with(move |_: &wiremock::Request| {
                ResponseTemplate::new(status)
                    .insert_header("content-type", "application/pkix-crl")
                    .set_body_bytes(body())
            })
            .mount(&server)
            .await;
        let url = endpoint.unwrap_or_else(|| format!("{}/test-ca.crl", server.uri()));

        let ee_key = KeyPair::generate().unwrap();
        let mut ee_params = CertificateParams::new(vec!["test.snowflake.com".into()]).unwrap();
        ee_params.is_ca = IsCa::NoCa;
        ee_params.serial_number = ee_serial.map(SerialNumber::from);
        ee_params.crl_distribution_points = vec![CrlDistributionPoint {
            uris: vec![url.clone()],
        }];
        let ee_der = ee_params
            .signed_by(&ee_key, &ca_cert, &ca_key)
            .unwrap()
            .der()
            .to_vec();

        let mut root_store = rustls::RootCertStore::empty();
        let _ = root_store.add(CertificateDer::from(ca_der.clone()));
        let crl = CrlManager::new().connection_crl();
        let cache = crl
            .cache(config, &RootStoreProvider::new().snapshot())
            .expect("cache");
        CrlFixture {
            crl,
            server,
            cache,
            ee_der,
            ca_der,
            roots: Arc::new(root_store),
            url,
            crl_der,
        }
    }
}
