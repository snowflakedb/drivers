use super::logout::LogoutConfig;
use super::param_registry::{
    DEFAULT_ABORT_REQUEST_TIMEOUT_SECS, DEFAULT_CHUNK_DOWNLOAD_MAX_ATTEMPTS,
    DEFAULT_CLEANUP_WAIT_SECS, DEFAULT_CONNECT_TIMEOUT_SECS, DEFAULT_LOGIN_TIMEOUT_SECS,
    DEFAULT_PUT_GET_MAX_ATTEMPTS, DEFAULT_QUERY_READ_TIMEOUT_SECS, DEFAULT_QUERY_TIMEOUT_SECS,
    DEFAULT_RETRY_BACKOFF_BASE_MS, DEFAULT_RETRY_BACKOFF_CAP_MS, DEFAULT_RETRY_BACKOFF_FACTOR,
    DEFAULT_RETRY_MAX_ATTEMPTS, DEFAULT_RETRY_TIMEOUT_SECS, DEFAULT_RETRY_WINDOW_SECS, param_names,
};
use super::param_store::ParamStore;
use super::settings::Settings;
use std::collections::BTreeSet;
use std::str::FromStr;
use std::time::Duration;

/// Whether a retry deadline limits request starts or request completion.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RetryDeadlinePolicy {
    /// Each admitted attempt keeps its per-request timeout.
    StartAttemptsWithinWindow,
    /// Attempts must finish within the budget; a backoff that cannot fit fails immediately.
    #[default]
    CompleteWithinBudget,
}

/// Global retry policy used by the driver. Keep it minimal at the HTTP layer;
/// layers above (Snowflake query logic, etc.) can compose their own semantics.
/// Cloning is cheap because the structure only stores durations, numbers, and
/// booleans, allowing call sites to snapshot per-request settings easily.
#[derive(Clone, Debug)]
pub struct RetryPolicy {
    /// Verb-aware HTTP retry gates.
    pub http: HttpPolicy,
    /// Maximum number of attempts for a request.
    pub max_attempts: u32,
    /// Whether the HTTP retry loop enforces `max_attempts`.
    pub limit_attempts: bool,
    /// Configuration for exponential backoff between attempts.
    pub backoff: BackoffConfig,
    /// Cadence between successful query status polls that report work in progress.
    pub poll_backoff: BackoffConfig,
    /// Optional retry duration, interpreted according to `deadline_policy`.
    ///
    /// When `None`, the retry loop retries up to `max_attempts` with no
    /// internal deadline — the caller is expected to enforce a wall-clock
    /// budget via `tokio::time::timeout` (operation-level timeout).
    ///
    /// General HTTP, logout, and PUT/GET requests clamp each attempt to the
    /// remaining completion budget. Login and query retry windows limit starts;
    /// an accepted request keeps its per-request timeout after the window closes.
    /// An `operation_deadline` can impose an earlier hard completion budget.
    ///
    /// `Some(Duration::ZERO)` means the budget is already exhausted on the first
    /// iteration, so the loop returns `DeadlineExceeded` immediately without
    /// issuing a request. The constructors never produce this: a configured
    /// timeout of `0` is interpreted as "no timeout" (`None`) when read from the
    /// [`ParamStore`], so `Some(0)` can only arise from a hand-built policy.
    pub max_elapsed: Option<Duration>,
    /// Controls whether `max_elapsed` bounds attempt starts or completion.
    pub deadline_policy: RetryDeadlinePolicy,
    /// Absolute outer operation deadline, shared across authentication requests.
    pub operation_deadline: Option<tokio::time::Instant>,
    /// Optional timeout for each HTTP attempt. Retry-start windows do not
    /// shorten it; completion budgets and winning hard operation deadlines do.
    /// Note: `cloud_http` enforces a `REQUEST_TIMEOUT_SECS` fallback in the
    /// `(None, None)` case regardless.
    pub per_request_timeout: Option<Duration>,
    /// Inactivity timeout for query response headers and body reads.
    pub query_read_timeout: Option<Duration>,
    /// Additional HTTP status codes to treat as retryable beyond the built-in set
    /// (408, 429, 307, 308, and 5xx). Cloud-specific policies extend this set
    /// rather than replacing it.
    pub extra_retryable_statuses: BTreeSet<u16>,
}

#[derive(Clone, Debug)]
pub struct BackoffConfig {
    pub base: Duration,
    pub factor: f64,
    pub cap: Duration,
    pub jitter: Jitter,
}

#[derive(Clone, Debug)]
pub enum Jitter {
    None,
    Full,
    Decorrelated,
    Symmetric,
}

impl FromStr for Jitter {
    type Err = ();

    /// Parse a jitter strategy name case-insensitively. Unknown values return
    /// `Err(())` so callers fall back to the default rather than guessing.
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_lowercase().as_str() {
            "none" => Ok(Jitter::None),
            "full" => Ok(Jitter::Full),
            "decorrelated" => Ok(Jitter::Decorrelated),
            "symmetric" => Ok(Jitter::Symmetric),
            _ => Err(()),
        }
    }
}

#[derive(Clone, Debug)]
pub struct HttpPolicy {
    /// Enable retries for GET/HEAD/OPTIONS
    pub retry_safe_reads: bool,
    /// Enable retries for PUT/DELETE (idempotent operations)
    pub retry_idempotent_writes: bool,
    /// Enable retries for POST/PATCH (generally off).
    pub retry_post_patch: bool,
}

impl Default for RetryPolicy {
    fn default() -> Self {
        Self {
            http: HttpPolicy {
                retry_safe_reads: true,
                retry_idempotent_writes: true,
                retry_post_patch: false,
            },
            max_attempts: DEFAULT_RETRY_MAX_ATTEMPTS,
            limit_attempts: true,
            backoff: default_backoff(),
            poll_backoff: BackoffConfig {
                jitter: Jitter::None,
                ..transfer_backoff()
            },
            max_elapsed: None,
            deadline_policy: RetryDeadlinePolicy::CompleteWithinBudget,
            operation_deadline: None,
            per_request_timeout: None,
            query_read_timeout: None,
            extra_retryable_statuses: BTreeSet::new(),
        }
    }
}

/// The default exponential-backoff curve for ordinary HTTP requests.
///
/// Values come from the `DEFAULT_RETRY_BACKOFF_*` constants. Connection
/// parameters can override the curve for HTTP and transfers.
fn default_backoff() -> BackoffConfig {
    BackoffConfig {
        base: Duration::from_millis(DEFAULT_RETRY_BACKOFF_BASE_MS),
        factor: DEFAULT_RETRY_BACKOFF_FACTOR,
        cap: Duration::from_millis(DEFAULT_RETRY_BACKOFF_CAP_MS),
        jitter: Jitter::Symmetric,
    }
}

const LEGACY_BACKOFF_BASE: Duration = Duration::from_millis(250);

fn transfer_backoff() -> BackoffConfig {
    BackoffConfig {
        base: LEGACY_BACKOFF_BASE,
        factor: DEFAULT_RETRY_BACKOFF_FACTOR,
        cap: Duration::from_secs(16),
        jitter: Jitter::Decorrelated,
    }
}

/// Upper bound (5 minutes) for the configurable `base`/`cap` backoff durations.
///
/// A value above this is treated as misconfiguration and ignored in favour of
/// the default. Without it a fat-fingered parameter (e.g. seconds typed as
/// milliseconds) could silently disable retries — the first computed delay
/// would exceed the total budget and fail fast — or, on the AWS SDK PUT/GET
/// path where `base`/`cap` are handed to the SDK directly, cause an extreme
/// sleep.
const MAX_BACKOFF_MS: i64 = 300_000;

fn read_backoff_duration(
    params: &ParamStore,
    key: super::param_registry::ParamKey,
) -> Option<Duration> {
    params
        .get_int(key)
        .filter(|v| (0..=MAX_BACKOFF_MS).contains(v))
        .map(|v| Duration::from_millis(v as u64))
}

fn backoff_curve_from_params(params: &ParamStore, defaults: BackoffConfig) -> BackoffConfig {
    BackoffConfig {
        base: read_backoff_duration(params, param_names::RETRY_BACKOFF_BASE_MS)
            .unwrap_or(defaults.base),
        factor: params
            .get_double(param_names::RETRY_BACKOFF_FACTOR)
            .filter(|v| *v > 0.0)
            .unwrap_or(defaults.factor),
        cap: read_backoff_duration(params, param_names::RETRY_BACKOFF_CAP_MS)
            .unwrap_or(defaults.cap),
        ..defaults
    }
}

/// Build the backoff curve from connection parameters, falling back to the
/// supplied defaults for any field that is absent or out of range.
///
/// The four `retry_backoff_*` parameters form a single shared set: whatever is
/// configured applies to both the HTTP and PUT/GET pipelines.
fn backoff_from_params(params: &ParamStore, defaults: BackoffConfig) -> BackoffConfig {
    let mut backoff = backoff_curve_from_params(params, defaults);
    backoff.jitter = params
        .get_string(param_names::RETRY_BACKOFF_JITTER)
        .and_then(|s| s.parse().ok())
        .unwrap_or(backoff.jitter);
    if matches!(backoff.jitter, Jitter::Decorrelated) && backoff.base >= backoff.cap {
        if read_backoff_duration(params, param_names::RETRY_BACKOFF_BASE_MS).is_some() {
            tracing::warn!(
                base_ms = backoff.base.as_millis(),
                cap_ms = backoff.cap.as_millis(),
                "decorrelated retry backoff base reaches or exceeds the cap; jittered delays use the cap"
            );
        } else if backoff.base > backoff.cap {
            // Preserve the 5.x curve for configurations that only set a small cap.
            backoff.base = LEGACY_BACKOFF_BASE;
        }
    }
    backoff
}

fn retry_window(params: &ParamStore) -> Option<Duration> {
    match params.get_int(param_names::RETRY_WINDOW) {
        None => Some(
            read_optional_duration_secs(params, param_names::REQUEST_TIMEOUT)
                .unwrap_or_default()
                .max(Duration::from_secs(DEFAULT_RETRY_WINDOW_SECS)),
        ),
        Some(_) => read_optional_duration_secs(params, param_names::RETRY_WINDOW),
    }
}

fn request_budget(params: &ParamStore) -> Option<Duration> {
    match (
        read_optional_duration_secs(params, param_names::REQUEST_TIMEOUT),
        retry_window(params),
    ) {
        (Some(request), Some(retry)) => Some(request.min(retry)),
        (request, retry) => request.or(retry),
    }
}

impl RetryPolicy {
    /// Shared builder for the operation-level HTTP policies.
    ///
    /// Reads the attempt limit, backoff curve, extra retryable statuses, and
    /// per-request timeout and applies the caller-supplied budget.
    ///
    /// Without `retry_max_attempts`, the attempt limit scales with the budget
    /// (16 attempts per 300 seconds) and is 16 when there is no budget.
    fn operation(
        params: &ParamStore,
        max_elapsed: Option<Duration>,
        backoff_defaults: BackoffConfig,
    ) -> Self {
        let default_attempts = max_elapsed.map_or(DEFAULT_RETRY_MAX_ATTEMPTS, |budget| {
            budget
                .as_secs()
                .div_ceil(DEFAULT_RETRY_WINDOW_SECS)
                .max(1)
                .saturating_mul(DEFAULT_RETRY_MAX_ATTEMPTS as u64)
                .min(u32::MAX as u64) as u32
        });
        let max_attempts =
            read_max_attempts(params, param_names::RETRY_MAX_ATTEMPTS, default_attempts);

        let retry_timeout = params.get_int(param_names::RETRY_TIMEOUT);
        let defaults = Self::default();
        Self {
            max_attempts,
            backoff: backoff_from_params(params, backoff_defaults),
            poll_backoff: backoff_curve_from_params(params, defaults.poll_backoff),
            max_elapsed,
            per_request_timeout: match retry_timeout {
                None => Some(Duration::from_secs(DEFAULT_RETRY_TIMEOUT_SECS)),
                Some(_) => read_optional_duration_secs(params, param_names::RETRY_TIMEOUT),
            },
            extra_retryable_statuses: parse_extra_statuses(params),
            ..defaults
        }
    }

    /// Retry policy for general HTTP operations such as token refresh.
    /// Result-chunk downloads use [`chunk_download`](Self::chunk_download).
    ///
    /// The retry budget defaults to 300 seconds, extended by a longer
    /// `request_timeout` unless `retry_window` is explicitly set. A
    /// positive `request_timeout` also caps the complete request, including
    /// attempts and backoff; zero disables that cap, not the retry budget.
    /// This policy fails immediately when the next backoff cannot fit.
    /// Login and query use separate windows for starting attempts and retain
    /// their normal per-attempt timeouts, subject to outer operation deadlines.
    ///
    /// Reads `retry_window`, `retry_max_attempts`, `retry_backoff_*`,
    /// `retry_extra_status_codes`, `retry_timeout`, and `request_timeout`.
    pub fn http(params: &ParamStore) -> Self {
        Self::operation(params, request_budget(params), default_backoff())
    }

    /// CRL downloads keep their independent six-attempt transfer curve and
    /// client HTTP timeout; ordinary Snowflake retry settings do not apply.
    pub(crate) fn crl_download(http_timeout: Duration) -> Self {
        Self {
            max_attempts: 6,
            backoff: transfer_backoff(),
            max_elapsed: None,
            per_request_timeout: Some(http_timeout),
            ..Self::default()
        }
    }

    /// Retry policy for result-chunk HTTP downloads.
    ///
    /// Reads `retry_max_attempts`, `retry_backoff_*`, and
    /// `retry_extra_status_codes` from the [`ParamStore`]. `max_elapsed` and
    /// `per_request_timeout` are `None` so neither `request_timeout` nor
    /// `retry_timeout` caps the transfer as a whole; socket inactivity is
    /// bounded separately by [`TimeoutConfig::chunk_read_timeout`].
    pub fn chunk_download(params: &ParamStore) -> Self {
        Self {
            max_attempts: read_max_attempts(
                params,
                param_names::RETRY_MAX_ATTEMPTS,
                DEFAULT_CHUNK_DOWNLOAD_MAX_ATTEMPTS,
            ),
            max_elapsed: None,
            backoff: backoff_from_params(params, transfer_backoff()),
            per_request_timeout: None,
            extra_retryable_statuses: parse_extra_statuses(params),
            ..Self::default()
        }
    }

    /// Retry policy for the login operation.
    ///
    /// Each request uses `retry_window`; an outer
    /// `tokio::time::timeout(login_timeout)` spans the whole login flow,
    /// which may issue several HTTP requests. A longer `request_timeout` extends
    /// the retry window when `retry_window` is unset.
    /// With `retry_window=0` and no `retry_max_attempts`, attempts are
    /// unlimited and only `login_timeout` stops the login.
    /// Same knobs as [`http`](Self::http) otherwise.
    pub fn login(params: &ParamStore) -> Self {
        Self {
            deadline_policy: RetryDeadlinePolicy::StartAttemptsWithinWindow,
            ..Self::operation(params, retry_window(params), default_backoff())
        }
        .unlimited_without_window(params)
    }

    /// Retry policy for query requests that no `query_timeout` bounds, such as
    /// metadata query submissions and session statements.
    ///
    /// A longer `request_timeout` extends the window when
    /// `retry_window` is unset. Accepted statements with a deadline or
    /// cancellation handle use [`Self::for_accepted_query_poll`]. Results
    /// fetched by query ID and metadata query polls use
    /// [`Self::query_result_fetch`].
    pub fn query(params: &ParamStore) -> Self {
        Self::query_with_window(params, retry_window(params))
    }

    fn query_with_window(params: &ParamStore, window: Option<Duration>) -> Self {
        Self {
            deadline_policy: RetryDeadlinePolicy::StartAttemptsWithinWindow,
            per_request_timeout: read_optional_duration_secs(params, param_names::RETRY_TIMEOUT),
            query_read_timeout: Self::query_read_timeout(params),
            ..Self::operation(params, window, default_backoff())
        }
    }

    pub(crate) fn query_read_timeout(params: &ParamStore) -> Option<Duration> {
        match params.get_int(param_names::QUERY_READ_TIMEOUT) {
            None => Some(Duration::from_secs(DEFAULT_QUERY_READ_TIMEOUT_SECS)),
            Some(_) => read_optional_duration_secs(params, param_names::QUERY_READ_TIMEOUT),
        }
    }

    /// Retry policy for fetching a result by query ID and for polling the
    /// result of a metadata query.
    ///
    /// Attempts may start within the [`http`](Self::http) budget:
    /// `request_timeout`, shortened by an explicit positive `retry_window`.
    /// `retry_window=0` leaves `request_timeout` in place, and the retry
    /// window applies only when `request_timeout` is `0`. An attempt that
    /// starts within the budget keeps its full per-request timeout. Without a
    /// budget, the default attempt limit of 16 still applies.
    pub fn query_result_fetch(params: &ParamStore) -> Self {
        Self::query_with_window(params, request_budget(params))
    }

    /// Retry policy for submitting a user statement and polling its result.
    ///
    /// Same as [`query`](Self::query), except that a `client_deadline`
    /// (`query_timeout` or a statement timeout) replaces the default retry
    /// window. An explicit `retry_window` is kept alongside the client
    /// deadline, so it can only shorten the retries; `retry_window=0` removes
    /// the window. Without a window and without `retry_max_attempts`, attempts
    /// are unlimited and only the client deadline, a statement timeout, or
    /// cancellation stops them.
    pub fn statement_submission(params: &ParamStore, client_deadline: bool) -> Self {
        let window = match params.get_int(param_names::RETRY_WINDOW) {
            None if client_deadline => None,
            _ => retry_window(params),
        };
        Self::query_with_window(params, window).unlimited_without_window(params)
    }

    fn unlimited_without_window(self, params: &ParamStore) -> Self {
        match self.max_elapsed {
            Some(_) => self,
            None => Self {
                max_attempts: read_max_attempts(params, param_names::RETRY_MAX_ATTEMPTS, u32::MAX),
                ..self
            },
        }
    }

    pub(crate) fn for_accepted_query_poll(&self) -> Self {
        Self {
            limit_attempts: false,
            max_elapsed: None,
            ..self.clone()
        }
    }

    /// Retry policy for the logout operation.
    ///
    /// Starts from the common knobs but overrides the budget with the validated
    /// [`LogoutConfig`] values: `logout_total_timeout` as `max_elapsed`, its own
    /// per-request timeout, and (optionally) attempt count.
    pub fn logout(params: &ParamStore, config: &LogoutConfig) -> Self {
        let mut policy = Self::operation(
            params,
            Some(config.logout_total_timeout),
            transfer_backoff(),
        );
        if let Some(max_attempts) = config.max_attempts {
            policy.max_attempts = max_attempts;
        }
        policy.per_request_timeout = config.logout_request_timeout;
        policy
    }

    /// Builds the base put/get retry policy from connection parameters.
    ///
    /// Reads `put_get_max_attempts` from the [`ParamStore`] (falling back to
    /// [`DEFAULT_PUT_GET_MAX_ATTEMPTS`] for absent or out-of-range values) and
    /// the shared `retry_backoff_*` curve via [`backoff_from_params`], and seeds
    /// user-configured `retry_extra_status_codes` into `extra_retryable_statuses`.
    /// Uses a larger total budget (600s) than general HTTP calls.
    ///
    /// Cloud-specific code clones this base and adds its own tweaks (extra
    /// retryable statuses on top of the user-configured ones, per-request
    /// timeout).
    pub fn put_get(params: &ParamStore) -> Self {
        let max_attempts = read_max_attempts(
            params,
            param_names::PUT_GET_MAX_ATTEMPTS,
            DEFAULT_PUT_GET_MAX_ATTEMPTS,
        );

        Self {
            max_attempts,
            backoff: backoff_from_params(params, transfer_backoff()),
            max_elapsed: Some(Duration::from_secs(600)),
            extra_retryable_statuses: parse_extra_statuses(params),
            ..Self::default()
        }
    }
}

pub(super) fn read_max_attempts(
    settings: &dyn Settings,
    key: super::param_registry::ParamKey,
    fallback: u32,
) -> u32 {
    settings
        .get_u64(key.as_str())
        .and_then(|value| u32::try_from(value).ok())
        .filter(|value| *value > 0)
        .unwrap_or(fallback)
}

/// Parses `retry_extra_status_codes` (comma-separated) into a set of extra
/// retryable HTTP statuses. Blank, non-numeric, and out-of-range (outside
/// 100–599) tokens are skipped with a warning rather than failing the
/// connection. Applied to both the general-HTTP and put/get policies;
/// cloud-specific policies extend the result further (e.g. GCS/Azure add 403).
fn parse_extra_statuses(params: &ParamStore) -> BTreeSet<u16> {
    params
        .get_string(param_names::RETRY_EXTRA_STATUS_CODES)
        .map(|s| {
            s.split(',')
                .map(str::trim)
                .filter(|t| !t.is_empty())
                .filter_map(|t| match t.parse::<u16>() {
                    Ok(code) if (100..=599).contains(&code) => Some(code),
                    _ => {
                        tracing::warn!(
                            token = t,
                            "ignoring invalid retry_extra_status_codes entry"
                        );
                        None
                    }
                })
                .collect()
        })
        .unwrap_or_default()
}

// ── Timeout configuration helpers ──────────────────────────────────────

/// Read an optional positive-seconds duration from the [`ParamStore`].
///
/// Returns `None` when absent, zero, or negative — zero semantically means
/// "no timeout" throughout the timeout configuration surface.
pub(crate) fn read_optional_duration_secs(
    params: &ParamStore,
    key: super::param_registry::ParamKey,
) -> Option<Duration> {
    params
        .get_int(key)
        .filter(|v| *v > 0)
        .map(|v| Duration::from_secs(v as u64))
}

/// How long a cancelled or timed-out caller waits for its registered cleanup
/// before the cancellation or timeout is reported. `Bounded(Duration::ZERO)`
/// does not wait.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CleanupWait {
    Bounded(Duration),
    Unbounded,
}

impl Default for CleanupWait {
    fn default() -> Self {
        CleanupWait::Bounded(Duration::from_secs(DEFAULT_CLEANUP_WAIT_SECS))
    }
}

/// Integer value of `key`. A value that is set but not an integer is logged and
/// treated as unset, so the caller's default applies.
fn int_param(params: &ParamStore, key: super::param_registry::ParamKey) -> Option<i64> {
    let value = params.get_int(key);
    if value.is_none() && params.get(key).is_some() {
        tracing::warn!(
            param = key.as_str(),
            "ignoring non-integer timeout parameter; using its default"
        );
    }
    value
}

/// `cleanup_wait` follows the timeout convention that `0` means no limit; a
/// negative number means the caller does not wait at all.
fn read_cleanup_wait(params: &ParamStore) -> CleanupWait {
    match int_param(params, param_names::CLEANUP_WAIT) {
        None => CleanupWait::default(),
        Some(0) => CleanupWait::Unbounded,
        Some(secs) if secs < 0 => CleanupWait::Bounded(Duration::ZERO),
        Some(secs) => CleanupWait::Bounded(Duration::from_secs(secs as u64)),
    }
}

/// Bound on the request that aborts a query: `None` when it is configured as
/// `0` or a negative number, [`DEFAULT_ABORT_REQUEST_TIMEOUT_SECS`] when unset.
fn read_abort_request_timeout(params: &ParamStore) -> Option<Duration> {
    match int_param(params, param_names::ABORT_REQUEST_TIMEOUT) {
        None => Some(Duration::from_secs(DEFAULT_ABORT_REQUEST_TIMEOUT_SECS)),
        Some(secs) if secs > 0 => Some(Duration::from_secs(secs as u64)),
        Some(_) => None,
    }
}

/// Resolved operation-level timeout configuration.
///
/// Built from the `ParamStore` once and carried through the connection
/// lifetime so each operation site can apply the right wall-clock budget
/// via `tokio::time::timeout`.
#[derive(Clone, Debug)]
pub struct TimeoutConfig {
    /// Wall-clock budget for the whole login operation, including every auth
    /// request and retry. The timer starts when login begins and ends when login
    /// succeeds or the budget elapses (enforced by an outer `tokio::time::timeout`
    /// wrapping the login future). `None` means no timeout; a configured value of
    /// `0` is read as `None`.
    pub login_timeout: Option<Duration>,
    /// Wall-clock budget for the whole query execution, spanning the initial
    /// submit plus the status-poll / token-refresh loop. The timer starts when
    /// execution begins and ends when the query returns or the budget elapses
    /// (enforced by `tokio::time::timeout` around the poll loop). `None` means
    /// no timeout; a configured value of `0` is read as `None`. Defaults to no
    /// timeout, matching the legacy drivers — queries can legitimately run for
    /// hours, so any finite default risks breaking existing clients.
    pub query_timeout: Option<Duration>,
    /// Connect timeout (name lookup, TCP, and TLS) for the HTTP client. `None`
    /// means no driver timer.
    pub connect_timeout: Option<Duration>,
    /// How long a result chunk download may receive no data before it is
    /// retried. `None` means no inactivity timer.
    pub chunk_read_timeout: Option<Duration>,
    /// How long a cancelled or timed-out caller waits for registered cleanup.
    pub cleanup_wait: CleanupWait,
    /// Bound on the abort-request POST. `None` leaves it unbounded.
    pub abort_request_timeout: Option<Duration>,
}

impl TimeoutConfig {
    /// Resolve the timeout configuration from connection parameters.
    ///
    /// Each field interprets a configured `0` as "no timeout" (`None`) via
    /// [`read_optional_duration_secs`]. An absent `connect_timeout` defaults to
    /// 60 seconds. `request_timeout` is read separately by HTTP policies and
    /// callers that enforce an outer request budget for query submissions.
    ///
    /// `chunk_read_timeout` comes from `chunk_download_read_timeout`. When that
    /// is unset and the wrapper has a default, an explicit `retry_timeout` wins
    /// over the default. Without a wrapper default it stays `None`.
    pub fn from_params(params: &ParamStore, chunk_read_timeout_default: Option<Duration>) -> Self {
        Self {
            login_timeout: read_optional_duration_secs(params, param_names::LOGIN_TIMEOUT),
            query_timeout: read_optional_duration_secs(params, param_names::QUERY_TIMEOUT),
            connect_timeout: match params.get_int(param_names::CONNECT_TIMEOUT) {
                None => Some(Duration::from_secs(DEFAULT_CONNECT_TIMEOUT_SECS)),
                Some(_) => read_optional_duration_secs(params, param_names::CONNECT_TIMEOUT),
            },
            chunk_read_timeout: resolve_chunk_read_timeout(params, chunk_read_timeout_default),
            cleanup_wait: read_cleanup_wait(params),
            abort_request_timeout: read_abort_request_timeout(params),
        }
    }
}

fn resolve_chunk_read_timeout(
    params: &ParamStore,
    wrapper_default: Option<Duration>,
) -> Option<Duration> {
    if params
        .get_int(param_names::CHUNK_DOWNLOAD_READ_TIMEOUT)
        .is_some()
    {
        return read_optional_duration_secs(params, param_names::CHUNK_DOWNLOAD_READ_TIMEOUT);
    }
    let wrapper_default = wrapper_default?;
    if params.get_int(param_names::RETRY_TIMEOUT).is_some() {
        return read_optional_duration_secs(params, param_names::RETRY_TIMEOUT);
    }
    Some(wrapper_default)
}

impl Default for TimeoutConfig {
    /// Defaults used when no `ParamStore` is available — chiefly tests, and the
    /// pre-connect state of the `Connection` before [`from_params`](Self::from_params)
    /// resolves the configured values.
    fn default() -> Self {
        Self {
            login_timeout: Some(Duration::from_secs(DEFAULT_LOGIN_TIMEOUT_SECS)),
            query_timeout: if DEFAULT_QUERY_TIMEOUT_SECS == 0 {
                None
            } else {
                Some(Duration::from_secs(DEFAULT_QUERY_TIMEOUT_SECS))
            },
            connect_timeout: Some(Duration::from_secs(DEFAULT_CONNECT_TIMEOUT_SECS)),
            chunk_read_timeout: None,
            cleanup_wait: CleanupWait::default(),
            abort_request_timeout: Some(Duration::from_secs(DEFAULT_ABORT_REQUEST_TIMEOUT_SECS)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::settings::Setting;

    fn params(pairs: &[(&str, Setting)]) -> ParamStore {
        let mut p = ParamStore::new();
        for (k, v) in pairs {
            p.insert((*k).to_string(), v.clone());
        }
        p
    }

    #[test]
    fn operation_defaults_allow_the_retry_budget_to_expire_before_the_attempt_limit() {
        let store = ParamStore::with_registry_defaults();
        let policy = RetryPolicy::query(&store);
        assert_eq!(policy.max_attempts, 16);
        assert_eq!(policy.max_elapsed, Some(Duration::from_secs(300)));
        assert_eq!(policy.query_read_timeout, Some(Duration::from_secs(60)));
        assert_eq!(policy.per_request_timeout, None);
        assert_eq!(policy.backoff.base, Duration::from_secs(1));
        assert!(matches!(policy.backoff.jitter, Jitter::Symmetric));
        assert_eq!(RetryPolicy::chunk_download(&store).max_attempts, 6);
        assert_eq!(RetryPolicy::chunk_download(&store).max_elapsed, None);
        assert_eq!(RetryPolicy::put_get(&store).max_attempts, 6);
        assert_eq!(
            RetryPolicy::put_get(&store).max_elapsed,
            Some(Duration::from_secs(600))
        );
    }

    #[test]
    fn accepted_query_poll_keeps_configured_retry_backoff_and_polling_cadence() {
        let store = params(&[
            (
                param_names::RETRY_BACKOFF_BASE_MS.as_str(),
                Setting::Int(50),
            ),
            (
                param_names::RETRY_BACKOFF_CAP_MS.as_str(),
                Setting::Int(100),
            ),
            (
                param_names::RETRY_BACKOFF_FACTOR.as_str(),
                Setting::Double(3.0),
            ),
            (
                param_names::RETRY_BACKOFF_JITTER.as_str(),
                Setting::String("decorrelated".to_owned()),
            ),
        ]);
        let policy = RetryPolicy::query(&store).for_accepted_query_poll();
        assert!(!policy.limit_attempts);
        assert_eq!(policy.max_elapsed, None);
        assert_eq!(policy.backoff.base, Duration::from_millis(50));
        assert_eq!(policy.backoff.factor, 3.0);
        assert_eq!(policy.backoff.cap, Duration::from_millis(100));
        assert!(matches!(policy.backoff.jitter, Jitter::Decorrelated));
        assert_eq!(policy.poll_backoff.base, Duration::from_millis(50));
        assert_eq!(policy.poll_backoff.factor, 3.0);
        assert_eq!(policy.poll_backoff.cap, Duration::from_millis(100));
    }

    #[test]
    fn retry_budget_and_attempt_limit_honor_explicit_overrides() {
        let store = params(&[
            (param_names::RETRY_WINDOW.as_str(), Setting::Int(600)),
            (param_names::RETRY_MAX_ATTEMPTS.as_str(), Setting::Int(1)),
            (param_names::REQUEST_TIMEOUT.as_str(), Setting::Int(90)),
        ]);
        let policy = RetryPolicy::query(&store);
        assert_eq!(policy.max_elapsed, Some(Duration::from_secs(600)));
        assert_eq!(policy.max_attempts, 1);
        assert_eq!(
            RetryPolicy::login(&store).max_elapsed,
            Some(Duration::from_secs(600))
        );
        assert_eq!(
            RetryPolicy::http(&store).max_elapsed,
            Some(Duration::from_secs(90))
        );
        assert_eq!(RetryPolicy::chunk_download(&store).max_attempts, 1);

        let unlimited = params(&[(param_names::RETRY_WINDOW.as_str(), Setting::Int(0))]);
        assert_eq!(RetryPolicy::query(&unlimited).max_elapsed, None);
    }

    fn registry_params(pairs: &[(&str, Setting)]) -> ParamStore {
        let mut store = ParamStore::with_registry_defaults();
        for (key, value) in pairs {
            store.insert((*key).to_owned(), value.clone());
        }
        store
    }

    #[test]
    fn disabled_retry_window_removes_the_statement_submission_and_login_attempt_limit() {
        let store = registry_params(&[(param_names::RETRY_WINDOW.as_str(), Setting::Int(0))]);
        for policy in [
            RetryPolicy::statement_submission(&store, false),
            RetryPolicy::login(&store),
        ] {
            assert_eq!(policy.max_elapsed, None);
            assert_eq!(policy.max_attempts, u32::MAX);
            assert!(policy.limit_attempts);
            assert_eq!(
                policy.deadline_policy,
                RetryDeadlinePolicy::StartAttemptsWithinWindow
            );
        }
    }

    #[test]
    fn disabled_retry_window_keeps_the_default_attempt_limit_for_other_query_requests() {
        let store = registry_params(&[(param_names::RETRY_WINDOW.as_str(), Setting::Int(0))]);
        let policy = RetryPolicy::query(&store);
        assert_eq!(policy.max_elapsed, None);
        assert_eq!(policy.max_attempts, DEFAULT_RETRY_MAX_ATTEMPTS);
        assert!(policy.limit_attempts);
        assert_eq!(
            policy.deadline_policy,
            RetryDeadlinePolicy::StartAttemptsWithinWindow
        );
    }

    #[test]
    fn client_deadline_replaces_the_statement_submission_window() {
        let store = registry_params(&[]);
        let policy = RetryPolicy::statement_submission(&store, true);
        assert_eq!(policy.max_elapsed, None);
        assert_eq!(policy.max_attempts, u32::MAX);
        assert_eq!(
            RetryPolicy::statement_submission(&store, false).max_elapsed,
            Some(Duration::from_secs(300))
        );
        assert_eq!(
            RetryPolicy::query(&store).max_elapsed,
            Some(Duration::from_secs(300))
        );
    }

    #[test]
    fn explicit_retry_window_still_limits_a_submission_with_a_client_deadline() {
        let store = registry_params(&[(param_names::RETRY_WINDOW.as_str(), Setting::Int(60))]);
        let policy = RetryPolicy::statement_submission(&store, true);
        assert_eq!(policy.max_elapsed, Some(Duration::from_secs(60)));
        assert_eq!(policy.max_attempts, DEFAULT_RETRY_MAX_ATTEMPTS);
        assert_eq!(
            policy.deadline_policy,
            RetryDeadlinePolicy::StartAttemptsWithinWindow
        );

        let disabled = registry_params(&[(param_names::RETRY_WINDOW.as_str(), Setting::Int(0))]);
        let policy = RetryPolicy::statement_submission(&disabled, true);
        assert_eq!(policy.max_elapsed, None);
        assert_eq!(policy.max_attempts, u32::MAX);
    }

    #[test]
    fn longer_request_timeout_does_not_restore_the_window_under_a_client_deadline() {
        let store = registry_params(&[(param_names::REQUEST_TIMEOUT.as_str(), Setting::Int(900))]);
        let policy = RetryPolicy::statement_submission(&store, true);
        assert_eq!(policy.max_elapsed, None);
        assert_eq!(policy.max_attempts, u32::MAX);
    }

    #[test]
    fn explicit_attempt_limit_caps_a_submission_with_a_client_deadline() {
        let store = registry_params(&[(param_names::RETRY_MAX_ATTEMPTS.as_str(), Setting::Int(7))]);
        let policy = RetryPolicy::statement_submission(&store, true);
        assert_eq!(policy.max_elapsed, None);
        assert_eq!(policy.max_attempts, 7);
    }

    #[test_case::test_case(&[], Some(120), 16; "default_request_timeout")]
    #[test_case::test_case(&[("request_timeout", 60)], Some(60), 16; "shorter_request_timeout")]
    #[test_case::test_case(&[("request_timeout", 600)], Some(600), 32; "longer_request_timeout")]
    #[test_case::test_case(&[("retry_window", 0)], Some(120), 16; "disabled_retry_window")]
    #[test_case::test_case(
        &[("retry_window", 0), ("request_timeout", 60)], Some(60), 16;
        "disabled_retry_window_and_a_shorter_request_timeout"
    )]
    #[test_case::test_case(&[("retry_window", 30)], Some(30), 16; "shorter_explicit_retry_window")]
    #[test_case::test_case(&[("retry_window", 600)], Some(120), 16; "longer_explicit_retry_window")]
    #[test_case::test_case(&[("request_timeout", 0)], Some(300), 16; "disabled_request_timeout")]
    #[test_case::test_case(
        &[("request_timeout", 0), ("retry_window", 0)], None, 16;
        "disabled_request_timeout_and_retry_window"
    )]
    fn query_result_fetch_starts_attempts_within_the_request_timeout(
        settings: &[(&str, i64)],
        window_secs: Option<u64>,
        attempts: u32,
    ) {
        let settings: Vec<_> = settings
            .iter()
            .map(|&(key, value)| (key, Setting::Int(value)))
            .collect();
        let policy = RetryPolicy::query_result_fetch(&registry_params(&settings));
        assert_eq!(policy.max_elapsed, window_secs.map(Duration::from_secs));
        assert_eq!(
            policy.deadline_policy,
            RetryDeadlinePolicy::StartAttemptsWithinWindow
        );
        assert_eq!(policy.max_attempts, attempts);
        assert!(policy.limit_attempts);
    }

    #[test]
    fn disabled_retry_window_keeps_the_http_attempt_limit_of_its_request_budget() {
        let store = registry_params(&[(param_names::RETRY_WINDOW.as_str(), Setting::Int(0))]);
        let policy = RetryPolicy::http(&store);
        assert_eq!(policy.max_elapsed, Some(Duration::from_secs(120)));
        assert_eq!(policy.max_attempts, DEFAULT_RETRY_MAX_ATTEMPTS);
    }

    #[test]
    fn disabled_retry_window_and_request_timeout_keep_the_http_attempt_limit() {
        let store = registry_params(&[
            (param_names::RETRY_WINDOW.as_str(), Setting::Int(0)),
            (param_names::REQUEST_TIMEOUT.as_str(), Setting::Int(0)),
        ]);
        let policy = RetryPolicy::http(&store);
        assert_eq!(policy.max_elapsed, None);
        assert_eq!(policy.max_attempts, DEFAULT_RETRY_MAX_ATTEMPTS);
    }

    #[test]
    fn explicit_attempt_limit_caps_a_disabled_retry_window() {
        let store = registry_params(&[
            (param_names::RETRY_WINDOW.as_str(), Setting::Int(0)),
            (param_names::REQUEST_TIMEOUT.as_str(), Setting::Int(0)),
            (param_names::RETRY_MAX_ATTEMPTS.as_str(), Setting::Int(40)),
        ]);
        for policy in [
            RetryPolicy::statement_submission(&store, false),
            RetryPolicy::query(&store),
            RetryPolicy::query_result_fetch(&store),
            RetryPolicy::login(&store),
            RetryPolicy::http(&store),
        ] {
            assert_eq!(policy.max_elapsed, None);
            assert_eq!(policy.max_attempts, 40);
        }
    }

    #[test_case::test_case(1, 16; "shorter_than_the_default_window")]
    #[test_case::test_case(300, 16; "default_window")]
    #[test_case::test_case(301, 32; "just_above_the_default_window")]
    #[test_case::test_case(900, 48; "three_default_windows")]
    fn default_attempt_limit_scales_with_the_retry_window(window_secs: i64, expected: u32) {
        let store = registry_params(&[(
            param_names::RETRY_WINDOW.as_str(),
            Setting::Int(window_secs),
        )]);
        for policy in [
            RetryPolicy::statement_submission(&store, false),
            RetryPolicy::query(&store),
            RetryPolicy::login(&store),
        ] {
            assert_eq!(
                policy.max_elapsed,
                Some(Duration::from_secs(window_secs as u64))
            );
            assert_eq!(policy.max_attempts, expected);
        }
    }

    #[test]
    fn zero_retry_max_attempts_keeps_the_default_attempt_limits() {
        let store = registry_params(&[
            (param_names::RETRY_WINDOW.as_str(), Setting::Int(0)),
            (param_names::RETRY_MAX_ATTEMPTS.as_str(), Setting::Int(0)),
        ]);
        assert_eq!(
            RetryPolicy::statement_submission(&store, false).max_attempts,
            u32::MAX
        );
        assert_eq!(
            RetryPolicy::query(&store).max_attempts,
            DEFAULT_RETRY_MAX_ATTEMPTS
        );
        assert_eq!(
            RetryPolicy::http(&store).max_attempts,
            DEFAULT_RETRY_MAX_ATTEMPTS
        );
        assert_eq!(
            RetryPolicy::chunk_download(&store).max_attempts,
            DEFAULT_CHUNK_DOWNLOAD_MAX_ATTEMPTS
        );

        let windowed =
            registry_params(&[(param_names::RETRY_MAX_ATTEMPTS.as_str(), Setting::Int(0))]);
        assert_eq!(
            RetryPolicy::query(&windowed).max_attempts,
            DEFAULT_RETRY_MAX_ATTEMPTS
        );
    }

    #[test]
    fn cleanup_wait_is_five_seconds_unless_set() {
        let five_seconds = CleanupWait::Bounded(Duration::from_secs(5));
        assert_eq!(read_cleanup_wait(&ParamStore::new()), five_seconds);
        assert_eq!(
            read_cleanup_wait(&ParamStore::with_registry_defaults()),
            five_seconds
        );
        let set = |secs| params(&[(param_names::CLEANUP_WAIT.as_str(), Setting::Int(secs))]);
        assert_eq!(
            read_cleanup_wait(&set(2)),
            CleanupWait::Bounded(Duration::from_secs(2))
        );
        assert_eq!(read_cleanup_wait(&set(0)), CleanupWait::Unbounded);
        assert_eq!(
            read_cleanup_wait(&set(-1)),
            CleanupWait::Bounded(Duration::ZERO)
        );
        assert_eq!(
            read_cleanup_wait(&set(-30)),
            CleanupWait::Bounded(Duration::ZERO)
        );
    }

    #[test]
    fn abort_request_timeout_is_thirty_seconds_unless_set() {
        let thirty_seconds = Some(Duration::from_secs(30));
        assert_eq!(
            read_abort_request_timeout(&ParamStore::new()),
            thirty_seconds
        );
        assert_eq!(
            read_abort_request_timeout(&ParamStore::with_registry_defaults()),
            thirty_seconds
        );
        let set = |secs| {
            params(&[(
                param_names::ABORT_REQUEST_TIMEOUT.as_str(),
                Setting::Int(secs),
            )])
        };
        assert_eq!(
            read_abort_request_timeout(&set(120)),
            Some(Duration::from_secs(120))
        );
        assert_eq!(read_abort_request_timeout(&set(0)), None);
        assert_eq!(read_abort_request_timeout(&set(-1)), None);
    }

    #[test]
    fn backoff_from_params_applies_valid_values_and_ignores_invalid() {
        // Valid values are applied; an uppercase jitter name exercises the
        // case-insensitive parse.
        let good = backoff_from_params(
            &params(&[
                (
                    param_names::RETRY_BACKOFF_BASE_MS.as_str(),
                    Setting::Int(100),
                ),
                (
                    param_names::RETRY_BACKOFF_CAP_MS.as_str(),
                    Setting::Int(5000),
                ),
                (
                    param_names::RETRY_BACKOFF_FACTOR.as_str(),
                    Setting::Double(1.5),
                ),
                (
                    param_names::RETRY_BACKOFF_JITTER.as_str(),
                    Setting::String("FULL".to_string()),
                ),
            ]),
            default_backoff(),
        );
        assert_eq!(good.base, Duration::from_millis(100));
        assert_eq!(good.cap, Duration::from_millis(5000));
        assert_eq!(good.factor, 1.5);
        assert!(matches!(good.jitter, Jitter::Full));

        // Negative duration, non-positive factor, unknown jitter, and a value
        // past MAX_BACKOFF_MS each fall back to the common default; the bound
        // itself is accepted.
        let bad = backoff_from_params(
            &params(&[
                (
                    param_names::RETRY_BACKOFF_BASE_MS.as_str(),
                    Setting::Int(-1),
                ),
                (
                    param_names::RETRY_BACKOFF_CAP_MS.as_str(),
                    Setting::Int(MAX_BACKOFF_MS + 1),
                ),
                (
                    param_names::RETRY_BACKOFF_FACTOR.as_str(),
                    Setting::Double(0.0),
                ),
                (
                    param_names::RETRY_BACKOFF_JITTER.as_str(),
                    Setting::String("nonsense".to_string()),
                ),
            ]),
            default_backoff(),
        );
        assert_eq!(bad.base, Duration::from_secs(1));
        assert_eq!(bad.cap, Duration::from_secs(60));
        assert_eq!(bad.factor, 2.0);
        assert!(matches!(bad.jitter, Jitter::Symmetric));

        let at_bound = backoff_from_params(
            &params(&[(
                param_names::RETRY_BACKOFF_CAP_MS.as_str(),
                Setting::Int(MAX_BACKOFF_MS),
            )]),
            default_backoff(),
        );
        assert_eq!(at_bound.cap, Duration::from_millis(MAX_BACKOFF_MS as u64));
    }

    #[test]
    fn http_and_transfers_keep_separate_default_backoff_curves() {
        let defaults = ParamStore::with_registry_defaults();
        let http = RetryPolicy::http(&defaults);
        let put_get = RetryPolicy::put_get(&defaults);
        let chunk = RetryPolicy::chunk_download(&defaults);
        assert_eq!(http.backoff.base, Duration::from_secs(1));
        assert_eq!(http.backoff.cap, Duration::from_secs(60));
        assert!(matches!(http.backoff.jitter, Jitter::Symmetric));
        for b in [&put_get.backoff, &chunk.backoff] {
            assert_eq!(b.base, Duration::from_millis(250));
            assert_eq!(b.cap, Duration::from_secs(16));
            assert!(matches!(b.jitter, Jitter::Decorrelated));
        }
        // put_get() keeps a self-contained 600s budget for cloud transfer modules.
        assert_eq!(put_get.max_elapsed, Some(Duration::from_secs(600)));

        // A configured override (single shared param set) reaches both.
        let store = params(&[(
            param_names::RETRY_BACKOFF_BASE_MS.as_str(),
            Setting::Int(42),
        )]);
        assert_eq!(
            RetryPolicy::http(&store).backoff.base,
            Duration::from_millis(42)
        );
        assert_eq!(
            RetryPolicy::put_get(&store).backoff.base,
            Duration::from_millis(42)
        );
    }

    fn store_with_status_codes(value: &str) -> ParamStore {
        let mut params = ParamStore::new();
        params.insert(
            param_names::RETRY_EXTRA_STATUS_CODES.as_str().to_string(),
            Setting::String(value.to_string()),
        );
        params
    }

    #[test]
    fn longer_existing_request_timeout_extends_the_retry_window() {
        let mut settings = ParamStore::with_registry_defaults();
        settings.insert(
            param_names::REQUEST_TIMEOUT.as_str().to_owned(),
            Setting::Int(600),
        );
        for policy in [RetryPolicy::http(&settings), RetryPolicy::query(&settings)] {
            assert_eq!(policy.max_elapsed, Some(Duration::from_secs(600)));
            assert_eq!(
                policy.max_attempts, 32,
                "the default attempt guard must allow the longer window"
            );
        }
        settings.insert(
            param_names::RETRY_WINDOW.as_str().to_owned(),
            Setting::Int(900),
        );
        assert_eq!(
            RetryPolicy::query(&settings).max_elapsed,
            Some(Duration::from_secs(900))
        );
        assert_eq!(
            RetryPolicy::http(&settings).max_elapsed,
            Some(Duration::from_secs(600))
        );
        assert_eq!(
            RetryPolicy::http(&settings).deadline_policy,
            RetryDeadlinePolicy::CompleteWithinBudget
        );
    }

    #[test]
    fn general_http_uses_a_hard_completion_budget() {
        for (operation_seconds, expected) in [(302, 300), (300, 300), (30, 30)] {
            let settings = params(&[
                (
                    param_names::REQUEST_TIMEOUT.as_str(),
                    Setting::Int(operation_seconds),
                ),
                (param_names::RETRY_WINDOW.as_str(), Setting::Int(300)),
            ]);
            let policy = RetryPolicy::http(&settings);
            assert_eq!(
                policy.deadline_policy,
                RetryDeadlinePolicy::CompleteWithinBudget
            );
            assert_eq!(policy.max_elapsed, Some(Duration::from_secs(expected)));
        }
    }

    fn status_set(codes: &[u16]) -> BTreeSet<u16> {
        codes.iter().copied().collect()
    }

    #[test]
    fn http_reads_extra_status_codes() {
        let policy = RetryPolicy::http(&store_with_status_codes("404, 425"));
        assert_eq!(policy.extra_retryable_statuses, status_set(&[404, 425]));
    }

    #[test]
    fn http_absent_extra_statuses_is_empty() {
        let policy = RetryPolicy::http(&ParamStore::new());
        assert!(policy.extra_retryable_statuses.is_empty());
    }

    #[test]
    fn put_get_reads_extra_status_codes() {
        let policy = RetryPolicy::put_get(&store_with_status_codes("404,425"));
        assert_eq!(policy.extra_retryable_statuses, status_set(&[404, 425]));
        assert_eq!(policy.max_elapsed, Some(Duration::from_secs(600)));
    }

    #[test]
    fn put_get_absent_extra_statuses_is_empty() {
        let policy = RetryPolicy::put_get(&ParamStore::new());
        assert!(policy.extra_retryable_statuses.is_empty());
    }

    /// put_get_max_attempts only rejects values <= 0 (falling back to
    /// DEFAULT_PUT_GET_MAX_ATTEMPTS = 6). There is no upper-bound clamp, so
    /// 101 is accepted verbatim.
    #[test]
    fn put_get_max_attempts_has_no_upper_bound_unlike_old_drivers_clamp() {
        let store = params(&[(
            param_names::PUT_GET_MAX_ATTEMPTS.as_str(),
            Setting::Int(101),
        )]);
        assert_eq!(RetryPolicy::put_get(&store).max_attempts, 101);
    }

    #[test]
    fn skips_blank_non_numeric_and_out_of_range_tokens() {
        // Empty tokens, garbage, out-of-range (<100 and >599), and overflow are dropped.
        let policy = RetryPolicy::http(&store_with_status_codes("404,abc,,600,99,700000"));
        assert_eq!(policy.extra_retryable_statuses, status_set(&[404]));
    }

    #[test]
    fn timeout_config_zero_means_no_timeout() {
        let store = params(&[
            (param_names::LOGIN_TIMEOUT.as_str(), Setting::Int(0)),
            (param_names::QUERY_TIMEOUT.as_str(), Setting::Int(0)),
        ]);
        let tc = TimeoutConfig::from_params(&store, None);
        assert_eq!(tc.login_timeout, None);
        assert_eq!(tc.query_timeout, None);
    }

    #[test]
    fn timeout_config_absent_connect_timeout_uses_default() {
        let tc = TimeoutConfig::from_params(&ParamStore::new(), None);
        assert_eq!(tc.connect_timeout, Some(Duration::from_secs(60)));
    }

    #[test]
    fn timeout_config_zero_connect_timeout_disables_timer() {
        let store = params(&[(param_names::CONNECT_TIMEOUT.as_str(), Setting::Int(0))]);
        let tc = TimeoutConfig::from_params(&store, None);
        assert_eq!(tc.connect_timeout, None);
    }

    #[test]
    fn http_reads_retry_timeout_as_per_request_timeout() {
        let store = params(&[(param_names::RETRY_TIMEOUT.as_str(), Setting::Int(30))]);
        let policy = RetryPolicy::http(&store);
        assert_eq!(policy.per_request_timeout, Some(Duration::from_secs(30)));

        // Zero means no per-request timeout.
        let store = params(&[(param_names::RETRY_TIMEOUT.as_str(), Setting::Int(0))]);
        let policy = RetryPolicy::http(&store);
        assert_eq!(policy.per_request_timeout, None);

        let policy = RetryPolicy::http(&ParamStore::new());
        assert_eq!(
            policy.per_request_timeout,
            Some(Duration::from_secs(DEFAULT_RETRY_TIMEOUT_SECS))
        );
    }

    #[test]
    fn timeout_config_from_params_reads_all_timeouts() {
        let store = params(&[
            (param_names::LOGIN_TIMEOUT.as_str(), Setting::Int(60)),
            (param_names::QUERY_TIMEOUT.as_str(), Setting::Int(300)),
            (param_names::CONNECT_TIMEOUT.as_str(), Setting::Int(10)),
        ]);
        let tc = TimeoutConfig::from_params(&store, None);
        assert_eq!(tc.login_timeout, Some(Duration::from_secs(60)));
        assert_eq!(tc.query_timeout, Some(Duration::from_secs(300)));
        assert_eq!(tc.connect_timeout, Some(Duration::from_secs(10)));
    }

    const WRAPPER_CHUNK_DEFAULT: Option<Duration> = Some(Duration::from_secs(30));

    #[test]
    fn chunk_read_timeout_uses_wrapper_default_when_nothing_is_set() {
        let tc = TimeoutConfig::from_params(&ParamStore::new(), WRAPPER_CHUNK_DEFAULT);
        assert_eq!(tc.chunk_read_timeout, WRAPPER_CHUNK_DEFAULT);
    }

    #[test]
    fn chunk_read_timeout_param_wins_over_retry_timeout_and_wrapper_default() {
        let store = params(&[
            (
                param_names::CHUNK_DOWNLOAD_READ_TIMEOUT.as_str(),
                Setting::Int(90),
            ),
            (param_names::RETRY_TIMEOUT.as_str(), Setting::Int(600)),
        ]);
        let tc = TimeoutConfig::from_params(&store, WRAPPER_CHUNK_DEFAULT);
        assert_eq!(tc.chunk_read_timeout, Some(Duration::from_secs(90)));
    }

    #[test]
    fn chunk_read_timeout_zero_param_disables_timer() {
        let store = params(&[(
            param_names::CHUNK_DOWNLOAD_READ_TIMEOUT.as_str(),
            Setting::Int(0),
        )]);
        let tc = TimeoutConfig::from_params(&store, WRAPPER_CHUNK_DEFAULT);
        assert_eq!(tc.chunk_read_timeout, None);
    }

    #[test]
    fn chunk_read_timeout_falls_back_to_explicit_retry_timeout() {
        let store = params(&[(param_names::RETRY_TIMEOUT.as_str(), Setting::Int(600))]);
        let tc = TimeoutConfig::from_params(&store, WRAPPER_CHUNK_DEFAULT);
        assert_eq!(tc.chunk_read_timeout, Some(Duration::from_secs(600)));

        let store = params(&[(param_names::RETRY_TIMEOUT.as_str(), Setting::Int(0))]);
        let tc = TimeoutConfig::from_params(&store, WRAPPER_CHUNK_DEFAULT);
        assert_eq!(tc.chunk_read_timeout, None);
    }

    #[test]
    fn chunk_read_timeout_ignores_retry_timeout_without_wrapper_default() {
        let store = params(&[(param_names::RETRY_TIMEOUT.as_str(), Setting::Int(600))]);
        let tc = TimeoutConfig::from_params(&store, None);
        assert_eq!(tc.chunk_read_timeout, None);
    }

    #[test]
    fn http_reads_request_timeout_as_max_elapsed() {
        let store = params(&[(param_names::REQUEST_TIMEOUT.as_str(), Setting::Int(90))]);
        assert_eq!(
            RetryPolicy::http(&store).max_elapsed,
            Some(Duration::from_secs(90))
        );

        let zero = params(&[(param_names::REQUEST_TIMEOUT.as_str(), Setting::Int(0))]);
        assert_eq!(
            RetryPolicy::http(&zero).max_elapsed,
            Some(Duration::from_secs(300))
        );
        assert_eq!(
            RetryPolicy::http(&ParamStore::new()).max_elapsed,
            Some(Duration::from_secs(300))
        );
    }

    #[test]
    fn login_and_query_opt_out_of_request_timeout() {
        let store = params(&[
            (param_names::REQUEST_TIMEOUT.as_str(), Setting::Int(90)),
            (param_names::RETRY_TIMEOUT.as_str(), Setting::Int(15)),
        ]);
        for policy in [RetryPolicy::login(&store), RetryPolicy::query(&store)] {
            assert_eq!(policy.max_elapsed, Some(Duration::from_secs(300)));
            // Still read the shared knobs (retry_timeout -> per_request_timeout).
            assert_eq!(policy.per_request_timeout, Some(Duration::from_secs(15)));
        }
    }

    #[test]
    fn chunk_download_reads_retry_knobs_without_request_or_attempt_deadlines() {
        let default_policy = RetryPolicy::chunk_download(&ParamStore::new());
        assert_eq!(
            default_policy.max_attempts,
            DEFAULT_CHUNK_DOWNLOAD_MAX_ATTEMPTS
        );
        assert_eq!(default_policy.max_elapsed, None);
        assert_eq!(default_policy.per_request_timeout, None);

        let store = params(&[
            (param_names::RETRY_MAX_ATTEMPTS.as_str(), Setting::Int(4)),
            (
                param_names::RETRY_BACKOFF_BASE_MS.as_str(),
                Setting::Int(500),
            ),
            (param_names::REQUEST_TIMEOUT.as_str(), Setting::Int(90)),
            (param_names::RETRY_TIMEOUT.as_str(), Setting::Int(15)),
        ]);
        let policy = RetryPolicy::chunk_download(&store);
        assert_eq!(policy.max_attempts, 4);
        assert_eq!(policy.backoff.base, Duration::from_millis(500));
        assert_eq!(policy.max_elapsed, None);
        assert_eq!(policy.per_request_timeout, None);
    }

    #[test]
    fn logout_uses_config_budget() {
        let config = LogoutConfig {
            logout_total_timeout: Duration::from_secs(45),
            logout_request_timeout: Some(Duration::from_secs(9)),
            max_attempts: Some(3),
            ..LogoutConfig::default()
        };
        let store = params(&[(param_names::RETRY_WINDOW.as_str(), Setting::Int(5))]);
        let policy = RetryPolicy::logout(&store, &config);
        assert_eq!(policy.max_elapsed, Some(Duration::from_secs(45)));
        assert_eq!(policy.per_request_timeout, Some(Duration::from_secs(9)));
        assert_eq!(policy.max_attempts, 3);
        assert_eq!(policy.backoff.base, Duration::from_millis(250));
        assert_eq!(policy.backoff.cap, Duration::from_secs(16));
        assert!(matches!(policy.backoff.jitter, Jitter::Decorrelated));
    }

    #[test]
    fn logout_without_max_attempts_keeps_retry_default() {
        let config = LogoutConfig {
            logout_total_timeout: Duration::from_secs(15),
            logout_request_timeout: None,
            max_attempts: None,
            ..LogoutConfig::default()
        };
        let policy = RetryPolicy::logout(&ParamStore::new(), &config);
        assert_eq!(policy.max_attempts, DEFAULT_RETRY_MAX_ATTEMPTS);
        assert_eq!(policy.per_request_timeout, None);
    }
}
