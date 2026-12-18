use crate::apis::database_driver_v1::validation::normalize_host_underscores;
use crate::config::ParamStore;
use crate::config::config_manager;
use crate::config::connection_url_parser::{
    DsnError, InvalidHostSnafu, ParsedDsn, is_valid_host, parse_dsn,
};
use crate::config::param_names;
use crate::config::param_registry;
use crate::config::param_registry::{ODBC_DEFAULT_AUTHENTICATION_TIMEOUT_SECS, Wrapper};
use crate::config::path_resolver::ConfigPaths;
use crate::config::settings::Setting;
use crate::config::toml_loader::FilePermissionCheck;
use crate::config::{
    ConfigError, InvalidParameterValueSnafu, MissingParameterSnafu, connection_config,
};
use crate::env_vars;
use snafu::{Location, Snafu};
use std::collections::HashMap;
use std::ffi::OsString;
use std::path::Path;
use url::{Host, Url};

/// If `account` is not explicitly set, derive the account identifier from the
/// hostname — matching the legacy `snowflake-odbc` driver behavior for `host`.
///
/// For the Node.js wrapper the hostname of `server_url` (its `accessUrl`) is
/// used first when it parses as a URL, matching the legacy Node.js driver.
/// Other wrappers derive the account from `host` only.
///
/// The algorithm is:
///   1. Take everything before the first `.` in the hostname.
///   2. If the hostname contains `.global.`, strip the external-ID suffix after
///      the last `-` in that first token.
///
/// Must be called **before** underscore normalization so that
/// `normalize_host_underscores` can see the derived account.
pub(crate) fn derive_account_from_host(store: &mut ParamStore, wrapper: Option<Wrapper>) {
    if store.get_string(param_names::ACCOUNT).is_some() {
        return;
    }

    let server_url_host = store
        .get_string(param_names::SERVER_URL)
        .filter(|_| wrapper == Some(Wrapper::NodeJs))
        .and_then(|server_url| Url::parse(&server_url).ok())
        .and_then(|server_url| server_url.host_str().map(str::to_owned));

    let Some(host) = server_url_host.or_else(|| store.get_string(param_names::HOST)) else {
        return;
    };

    let first_label = host.split('.').next().unwrap_or(&host);
    if first_label.is_empty() {
        return;
    }

    let account = if host.contains(".global.") {
        first_label
            .rfind('-')
            .map_or(first_label, |i| &first_label[..i])
    } else {
        first_label
    };

    tracing::debug!(derived_account = %account, host = %host, "Derived account from host");
    store.insert(
        param_names::ACCOUNT.into(),
        Setting::String(account.to_owned()),
    );
}

fn derive_account_from_url_endpoint(store: &mut ParamStore) -> Result<(), ConfigError> {
    let account = store.get(param_names::ACCOUNT).and_then(Setting::as_string);
    if account.is_some_and(|a| !a.is_empty()) {
        return Ok(());
    }

    let server_url = store
        .get(param_names::SERVER_URL)
        .and_then(Setting::as_string)
        .map(|url| Url::parse(url));
    let (host, is_ip) = match &server_url {
        Some(Ok(url)) => (
            url.host_str(),
            matches!(url.host(), Some(Host::Ipv4(_) | Host::Ipv6(_))),
        ),
        // The explicit endpoint is authoritative; do not infer from the DSN host.
        Some(Err(_)) => {
            return InvalidParameterValueSnafu {
                parameter: String::from(param_names::SERVER_URL),
                value: "(redacted)".to_owned(),
                explanation: "must be a valid URL".to_owned(),
            }
            .fail();
        }
        None => {
            let host = store
                .get(param_names::HOST)
                .and_then(Setting::as_string)
                .map(String::as_str);
            let is_ip =
                host.is_some_and(|h| matches!(Host::parse(h), Ok(Host::Ipv4(_) | Host::Ipv6(_))));
            (host, is_ip)
        }
    };

    if is_ip {
        return MissingParameterSnafu {
            parameter: String::from(param_names::ACCOUNT),
        }
        .fail();
    }
    if account.is_none()
        && let Some(host) = host
        && let Some(first_label) = host.split('.').next().filter(|label| !label.is_empty())
    {
        // Match ordinary hostname inference after selecting the effective URL endpoint.
        let account = if host.contains(".global.") {
            first_label
                .rsplit_once('-')
                .map_or(first_label, |(account, _)| account)
        } else {
            first_label
        };
        store.insert(
            param_names::ACCOUNT.into(),
            Setting::String(account.to_owned()),
        );
    }
    Ok(())
}

/// If neither `host` nor `server_url` is explicitly set but `account` is,
/// derive the hostname from the account identifier — matching the legacy
/// `snowflake-connector-python` driver behavior where `account="myaccount"`
/// yields host `"myaccount.snowflakecomputing.com"`.
///
/// Account identifiers that already encode a region (e.g. `"myaccount.us-east-1"`)
/// are passed through unchanged, producing `"myaccount.us-east-1.snowflakecomputing.com"`.
pub(crate) fn derive_host_from_account(store: &mut ParamStore) {
    if store.get_string(param_names::HOST).is_some()
        || store.get_string(param_names::SERVER_URL).is_some()
    {
        return;
    }

    let Some(account) = store.get_string(param_names::ACCOUNT) else {
        return;
    };

    // SNOW-3663586: `account` is interpolated into the host verbatim, so its
    // character set is restricted to an allow-list in
    // `connection_config::validate_settings`, which runs in
    // `ConnectionConfig::build` before any network I/O.
    let host = format!("{account}.snowflakecomputing.com");
    tracing::debug!(derived_host = %host, account = %account, "Derived host from account");
    store.insert(param_names::HOST.into(), Setting::String(host));
}

/// When running inside a Snowpark Container Services (SPCS) container, read
/// the SPCS-injected connection env vars and populate the store. Only fires
/// when `SNOWFLAKE_RUNNING_INSIDE_SPCS` is set. Empty values are ignored.
///
/// Priority: above registry defaults but below TOML profiles and explicit
/// programmatic settings — a connection profile or explicit param overrides
/// the container-injected values.
fn apply_spcs_env_vars(
    store: &mut ParamStore,
    with_endpoint: bool,
    env: &dyn Fn(&str) -> Option<OsString>,
) {
    if env(env_vars::SNOWFLAKE_RUNNING_INSIDE_SPCS).is_none() {
        return;
    }
    for (env_var, param) in [
        (env_vars::SNOWFLAKE_ACCOUNT, param_names::ACCOUNT),
        (env_vars::SNOWFLAKE_HOST, param_names::HOST),
        (env_vars::SNOWFLAKE_DATABASE, param_names::DATABASE),
        (env_vars::SNOWFLAKE_SCHEMA, param_names::SCHEMA),
    ] {
        if (with_endpoint || !is_endpoint_key(param.as_str()))
            && let Some(value) = env(env_var).and_then(|v| v.into_string().ok())
            && !value.is_empty()
        {
            store.insert(param.into(), Setting::String(value));
        }
    }
}

fn is_endpoint_key(key: &str) -> bool {
    [
        param_names::ACCOUNT,
        param_names::HOST,
        param_names::PORT,
        param_names::SERVER_URL,
        param_names::PROTOCOL,
        param_names::SSL,
    ]
    .iter()
    .any(|param| param.as_str() == key)
}

#[derive(Debug, Snafu, error_trace::ErrorTrace)]
pub enum ResolveConnectionUrlError {
    #[snafu(display("{source}"), context(false))]
    InvalidConnectionUrl {
        source: DsnError,
        #[snafu(implicit)]
        location: Location,
    },
    #[snafu(display("{source}"), context(false))]
    Configuration {
        #[snafu(source(from(ConfigError, Box::new)))]
        source: Box<ConfigError>,
        #[snafu(implicit)]
        location: Location,
    },
}

/// Resolve a Snowflake connection URL and return its warnings with the settings.
///
/// Explicit programmatic options override URL settings, which override named
/// profiles, SPCS environment values, and registry defaults, per canonical key.
/// Core's authentication-selection rules still apply across distinct keys:
/// a profile's nonempty `token_file_path` supplies the bearer token even if
/// the URL sets `authenticator=oauth` and an inline `token`.
///
/// The URL provides the connection endpoint as a unit: an inherited host,
/// port, or protocol must not redirect the URL's credentials. An explicit
/// connection name still loads its profile, but a URL is never a bare connect.
/// An IP endpoint needs a caller-supplied account; it cannot be inferred from
/// the IP address. URL hostnames follow the same account inference and
/// underscore normalization rules as explicit `host` options and must still
/// be valid after normalization.
///
/// Use [`crate::config::path_resolver::get_config_paths`] for the default file paths.
pub fn resolve_connection_url(
    connection_url: &str,
    explicit: &ParamStore,
    paths: &ConfigPaths,
) -> Result<(ParamStore, Vec<String>), ResolveConnectionUrlError> {
    resolve_connection_url_with_spcs_env(connection_url, explicit, paths, &|key| {
        std::env::var_os(key)
    })
}

fn resolve_connection_url_with_spcs_env(
    connection_url: &str,
    explicit: &ParamStore,
    paths: &ConfigPaths,
    spcs_env: &dyn Fn(&str) -> Option<OsString>,
) -> Result<(ParamStore, Vec<String>), ResolveConnectionUrlError> {
    let ParsedDsn {
        mut params,
        mut warnings,
    } = parse_dsn(connection_url)?;

    if matches!(params.get(param_names::PASSWORD.as_str()), Some(Setting::String(pw)) if pw.is_empty())
    {
        params.remove(param_names::PASSWORD.as_str());
        warnings.push("ignored empty password in connection-string userinfo".to_owned());
    }
    let has_explicit_server_url = matches!(
        explicit.get(param_names::SERVER_URL),
        Some(Setting::String(_))
    );
    // A full server URL or explicit SSL supplies the transport instead.
    if has_explicit_server_url || explicit.get_bool(param_names::SSL).is_some() {
        params.remove(param_names::PROTOCOL.as_str());
    }

    let mut resolved = resolve_layers(explicit, paths, false, None, Some(params), spcs_env)?;
    normalize_host_underscores(&mut resolved);
    // Replacing a leading or trailing underscore can invalidate a DNS label.
    if !has_explicit_server_url
        && !matches!(explicit.get(param_names::HOST), Some(Setting::String(_)))
        && let Some(host) = resolved.get(param_names::HOST).and_then(Setting::as_string)
        && !is_valid_host(host)
    {
        return Err(InvalidHostSnafu.build().into());
    }
    Ok((resolved, warnings))
}

/// Resolve final settings by merging explicit settings with file-based
/// config and registry defaults.
///
/// Precedence (highest to lowest):
/// 1. Explicit programmatic settings (from `SetOptions` / `SetOption*` RPCs)
/// 2. TOML file: `connections.toml` `[connection_name]` section
/// 3. TOML file: `config.toml` `[connections.connection_name]` section
///    3.5. SPCS environment variables (`SNOWFLAKE_ACCOUNT` / `HOST` / `DATABASE` / `SCHEMA`)
/// 4. Registry defaults (`ParamDef::default`)
///
/// `explicit` contains values set via the programmatic API (already
/// alias-resolved and type-checked by `connection_set_options`).
///
/// When `no_connection_details` is `true`, the caller supplied no
/// connection-identifying options (a bare `connect()`), so the default
/// connection profile from `connections.toml` is loaded and merged
/// underneath — honoring `SNOWFLAKE_DEFAULT_CONNECTION_NAME` and
/// `config.toml`'s `default_connection_name`. This mirrors the legacy Python
/// driver's `is_kwargs_empty` contract. The signal is computed by each
/// language wrapper (which alone can see the raw caller input before
/// bookkeeping params are injected) and carried as a typed field on
/// `ConnectionSetOptionsRequest`, not inferred from the merged params here.
pub fn resolve(
    explicit: &ParamStore,
    no_connection_details: bool,
) -> Result<ParamStore, ConfigError> {
    resolve_with_connections_file(explicit, no_connection_details, None)
}

pub fn resolve_with_connections_file(
    explicit: &ParamStore,
    no_connection_details: bool,
    connections_file: Option<&Path>,
) -> Result<ParamStore, ConfigError> {
    let paths = config_paths_with_connections_file(connections_file)?;
    resolve_with_paths(explicit, &paths, no_connection_details)
}

/// Same as [`resolve`], but applies the wrapper-specific fixups that need to
/// see which layer supplied a value (see [`apply_wrapper_layer_fixups`]).
///
/// Use this on the connect path, where the wrapper is known. [`resolve`] stays
/// wrapper-neutral for callers that only validate settings.
pub fn resolve_for_wrapper(
    explicit: &ParamStore,
    no_connection_details: bool,
    wrapper: Wrapper,
) -> Result<ParamStore, ConfigError> {
    resolve_for_wrapper_with_connections_file(explicit, no_connection_details, wrapper, None)
}

pub fn resolve_for_wrapper_with_connections_file(
    explicit: &ParamStore,
    no_connection_details: bool,
    wrapper: Wrapper,
    connections_file: Option<&Path>,
) -> Result<ParamStore, ConfigError> {
    let paths = config_paths_with_connections_file(connections_file)?;
    resolve_with_paths_for_wrapper(explicit, &paths, no_connection_details, Some(wrapper))
}

fn config_paths_with_connections_file(
    connections_file: Option<&Path>,
) -> Result<ConfigPaths, ConfigError> {
    let override_path = crate::config::path_resolver::connections_file_override(connections_file);
    match crate::config::path_resolver::get_config_paths() {
        Ok(mut paths) => {
            if let Some(connections_file) = override_path {
                paths.connections_file = Some(connections_file);
            }
            Ok(paths)
        }
        Err(err) => match override_path {
            Some(connections_file) => Ok(ConfigPaths {
                connections_file: Some(connections_file),
                config_file: None,
            }),
            None => Err(err),
        },
    }
}

/// Same as [`resolve`] but accepts explicit config file paths (for testing).
pub fn resolve_with_paths(
    explicit: &ParamStore,
    paths: &ConfigPaths,
    no_connection_details: bool,
) -> Result<ParamStore, ConfigError> {
    resolve_with_paths_for_wrapper(explicit, paths, no_connection_details, None)
}

/// Same as [`resolve_with_paths`] but accepts explicit config file paths.
pub fn resolve_with_paths_for_wrapper(
    explicit: &ParamStore,
    paths: &ConfigPaths,
    no_connection_details: bool,
    wrapper: Option<Wrapper>,
) -> Result<ParamStore, ConfigError> {
    resolve_layers(
        explicit,
        paths,
        no_connection_details,
        wrapper,
        None,
        &|key| std::env::var_os(key),
    )
}

fn resolve_layers(
    explicit: &ParamStore,
    paths: &ConfigPaths,
    no_connection_details: bool,
    wrapper: Option<Wrapper>,
    connection_url: Option<HashMap<String, Setting>>,
    spcs_env: &dyn Fn(&str) -> Option<OsString>,
) -> Result<ParamStore, ConfigError> {
    let mut merged = ParamStore::new();
    let has_connection_url = connection_url.is_some();

    // Layer 4: Registry defaults (lowest priority)
    for param in param_registry::registry().all_params() {
        if let Some(default) = param.default {
            merged.insert(param.canonical_name.to_owned(), default.into());
        }
    }

    // Layer 3.5: SPCS environment variables — fills in connection details when
    // running inside a Snowpark Container Services container.  Overrides
    // registry defaults; overridden by TOML profiles and explicit params.
    apply_spcs_env_vars(&mut merged, !has_connection_url, spcs_env);

    // Layer 3+2: TOML files.
    //
    // Load file-based config if:
    //   a) caller explicitly named a connection (`connection_name` param), OR
    //   b) `no_connection_details` is `true` — a bare connect() that should
    //      fall back to the default profile, honoring
    //      `SNOWFLAKE_DEFAULT_CONNECTION_NAME` and `config.toml`'s
    //      `default_connection_name`.
    //
    // `no_connection_details` is the authoritative signal from the wrapper: it
    // is `true` only when the caller supplied no connection options at all.
    // The core does not re-derive this from the presence/absence of locator
    // params, because wrappers always inject bookkeeping params (application,
    // client_app_id, …) even on a bare call — so the merged `explicit` store
    // can never look "empty" here, and a locator heuristic would diverge from
    // the legacy `is_kwargs_empty` contract (e.g. `connect(user="alice")`).
    let permission_check = if matches!(
        explicit.get(param_names::UNSAFE_SKIP_CONFIG_FILE_PERMISSIONS_CHECK),
        Some(Setting::Bool(true))
    ) {
        FilePermissionCheck::UnsafeDisabled
    } else {
        FilePermissionCheck::Enabled
    };

    let connection_name: Option<String> =
        if let Some(Setting::String(name)) = explicit.get(param_names::CONNECTION_NAME) {
            Some(name.clone())
        } else if no_connection_details {
            Some(config_manager::get_default_connection_name_with_paths(
                paths,
                permission_check,
            )?)
        } else {
            None
        };

    // Which layer supplied each timeout. Once merged, a config-file value is
    // indistinguishable from the registry default that always populates it, but
    // the ODBC fixup below has to tell them apart. `_from_explicit` means the
    // caller passed it programmatically (for ODBC: a DSN key or
    // `SQLSetConnectAttr`), `_from_user` also counts a `connections.toml`
    // profile.
    let auth_timeout_from_explicit = explicit.get(param_names::AUTHENTICATION_TIMEOUT).is_some();
    let mut auth_timeout_from_user = auth_timeout_from_explicit;
    let mut login_timeout_from_user = explicit.get(param_names::LOGIN_TIMEOUT).is_some();

    if let Some(name) = &connection_name {
        let file_settings = config_manager::load_connection_config_for_wrapper(
            name,
            paths,
            permission_check,
            wrapper,
        )?;
        for (k, v) in file_settings {
            auth_timeout_from_user |= k == param_names::AUTHENTICATION_TIMEOUT.as_str();
            login_timeout_from_user |= k == param_names::LOGIN_TIMEOUT.as_str();
            if !has_connection_url || !is_endpoint_key(&k) {
                merged.insert(k, v);
            }
        }
    }

    if let Some(params) = connection_url {
        for (key, value) in params {
            merged.insert(key, value);
        }
    }

    // Layer 1: Explicit programmatic settings (highest priority)
    merged.extend_from(explicit);

    if has_connection_url {
        derive_account_from_url_endpoint(&mut merged)?;
    } else {
        derive_account_from_host(&mut merged, wrapper);
    }
    derive_host_from_account(&mut merged);

    apply_wrapper_layer_fixups(
        &mut merged,
        wrapper,
        TimeoutProvenance {
            auth_timeout_from_explicit,
            auth_timeout_from_user,
            login_timeout_from_user,
        },
    );

    Ok(merged)
}

/// Which layer supplied each of the two timeouts ODBC has to reconcile.
struct TimeoutProvenance {
    /// `authentication_timeout` came from the caller's own options.
    auth_timeout_from_explicit: bool,
    /// `authentication_timeout` came from the caller or a config profile.
    auth_timeout_from_user: bool,
    /// `login_timeout` came from the caller or a config profile.
    login_timeout_from_user: bool,
}

/// Wrapper-specific corrections that can only be applied once every layer has
/// been merged and `host`/`account` have been derived. The ODBC timeout fixups
/// also need to know which layer supplied a value.
///
/// ODBC cannot address the canonical `login_timeout` parameter at all: its
/// `LOGIN_TIMEOUT` connection-string key and `SQL_ATTR_LOGIN_TIMEOUT` attribute
/// are a wrapper-scoped alias of `authentication_timeout` (the Okta auth
/// budget), so every login-timeout value an ODBC caller can express lands only
/// there. `TimeoutConfig` reads the outer login-flow wrap from `login_timeout`,
/// which would otherwise sit at the registry default (120 s) and cap an ODBC
/// caller who asked for more — a ceiling they have no way to raise, unlike old
/// ODBC's 300 s `LOGIN_TIMEOUT` connect budget. So `authentication_timeout` is
/// mirrored onto `login_timeout` for that wrapper.
///
/// A `connections.toml` profile is the one path that *does* reach the canonical
/// name under ODBC, because profile keys resolve under the Python flavor. That
/// makes precedence matter: a caller's DSN value outranks a profile, but the
/// wrapper's own default must not. Hence ODBC's 300 s default for
/// `authentication_timeout` is applied here, below the config file, rather than
/// being injected into the caller's options by the ODBC crate.
///
/// Node.js has one retry budget, `retryTimeout`, which resolves to
/// `login_timeout`. Node.js cannot set `request_timeout`, so the same value
/// also limits the retries of HTTP calls made after login.
///
/// Python has no retry window unless one is set, as in the legacy Python
/// connector: `retry_window` becomes `0` when no layer supplied it.
fn apply_wrapper_layer_fixups(
    merged: &mut ParamStore,
    wrapper: Option<Wrapper>,
    provenance: TimeoutProvenance,
) {
    match wrapper {
        Some(Wrapper::Odbc) => apply_odbc_timeout_fixups(merged, provenance),
        Some(Wrapper::DotNet) => strip_account_region(merged),
        Some(Wrapper::NodeJs) => mirror_login_timeout_onto_request_timeout(merged),
        Some(Wrapper::Python) => disable_unset_retry_window(merged),
        _ => {}
    }
}

fn disable_unset_retry_window(merged: &mut ParamStore) {
    if merged.get(param_names::RETRY_WINDOW).is_none() {
        merged.insert(
            param_names::RETRY_WINDOW.as_str().to_owned(),
            Setting::Int(0),
        );
    }
}

fn mirror_login_timeout_onto_request_timeout(merged: &mut ParamStore) {
    if let Some(login_timeout) = merged.get(param_names::LOGIN_TIMEOUT).cloned() {
        merged.insert(
            param_names::REQUEST_TIMEOUT.as_str().to_owned(),
            login_timeout,
        );
    }
}

/// An account carrying characters outside the account allow-list is left
/// whole, so `validate_settings` rejects the value the host was derived from.
fn strip_account_region(merged: &mut ParamStore) {
    let Some(account) = merged.get_string(param_names::ACCOUNT) else {
        return;
    };
    if !account
        .chars()
        .all(connection_config::is_allowed_account_char)
    {
        return;
    }
    if let Some((name, _)) = account.split_once('.') {
        let name = name.to_owned();
        merged.insert(param_names::ACCOUNT.into(), Setting::String(name));
    }
}

fn apply_odbc_timeout_fixups(merged: &mut ParamStore, provenance: TimeoutProvenance) {
    // ODBC's own default for the Okta auth budget, replacing the registry
    // default for this wrapper. Sits below `connections.toml`.
    if !provenance.auth_timeout_from_user {
        merged.insert(
            param_names::AUTHENTICATION_TIMEOUT.as_str().to_owned(),
            Setting::Int(ODBC_DEFAULT_AUTHENTICATION_TIMEOUT_SECS),
        );
    }

    // Mirror onto the outer login wrap. A caller-supplied value always wins, so
    // a DSN `AUTHENTICATION_TIMEOUT` still beats a profile `login_timeout`;
    // otherwise the profile keeps control, and the mirror only fills in for the
    // registry default.
    let mirror_wins = provenance.auth_timeout_from_explicit || !provenance.login_timeout_from_user;
    if mirror_wins
        && let Some(auth_timeout) = merged.get(param_names::AUTHENTICATION_TIMEOUT).cloned()
    {
        merged.insert(param_names::LOGIN_TIMEOUT.as_str().to_owned(), auth_timeout);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::param_names;
    use crate::config::param_registry::{DEFAULT_LOGIN_TIMEOUT_SECS, DEFAULT_REQUEST_TIMEOUT_SECS};
    use crate::config::path_resolver::ConfigPaths;
    use crate::config::settings::Setting;
    use std::fs;
    use tempfile::TempDir;
    use test_case::test_case;

    #[test_case("myaccount.snowflakecomputing.com", "myaccount" ; "standard host")]
    #[test_case("myaccount.us-east-1.snowflakecomputing.com", "myaccount" ; "host with region")]
    #[test_case("myaccount.privatelink.snowflakecomputing.com", "myaccount" ; "privatelink host")]
    #[test_case("myaccount", "myaccount" ; "bare account no dots")]
    fn derive_account_from_host_extracts_first_label(host: &str, expected: &str) {
        let mut store = ParamStore::new();
        store.insert(param_names::HOST.into(), Setting::String(host.to_owned()));

        derive_account_from_host(&mut store, None);

        assert_eq!(
            store.get(param_names::ACCOUNT),
            Some(&Setting::String(expected.to_owned())),
        );
    }

    #[test]
    fn derive_account_from_host_strips_global_external_id() {
        let mut store = ParamStore::new();
        store.insert(
            param_names::HOST.into(),
            Setting::String("myaccount-extid.global.snowflake.com".to_owned()),
        );

        derive_account_from_host(&mut store, None);

        assert_eq!(
            store.get(param_names::ACCOUNT),
            Some(&Setting::String("myaccount".to_owned())),
        );
    }

    #[test]
    fn derive_account_from_host_skips_when_account_present() {
        let mut store = ParamStore::new();
        store.insert(
            param_names::ACCOUNT.into(),
            Setting::String("explicit".to_owned()),
        );
        store.insert(
            param_names::HOST.into(),
            Setting::String("other.snowflakecomputing.com".to_owned()),
        );

        derive_account_from_host(&mut store, None);

        assert_eq!(
            store.get(param_names::ACCOUNT),
            Some(&Setting::String("explicit".to_owned())),
        );
    }

    #[test_case("https://myaccount.snowflakecomputing.com", "myaccount" ; "server url")]
    #[test_case("http://MyAccount.us-east-1.snowflakecomputing.com:8443/path", "myaccount" ; "server url with port and path")]
    #[test_case("https://myaccount-extid.global.snowflakecomputing.com", "myaccount" ; "global server url")]
    fn derive_account_from_host_uses_server_url_hostname(server_url: &str, expected: &str) {
        let mut store = ParamStore::new();
        store.insert(
            param_names::SERVER_URL.into(),
            Setting::String(server_url.to_owned()),
        );

        derive_account_from_host(&mut store, Some(Wrapper::NodeJs));

        assert_eq!(
            store.get(param_names::ACCOUNT),
            Some(&Setting::String(expected.to_owned())),
        );
    }

    #[test]
    fn derive_account_from_host_prefers_server_url_over_host() {
        let mut store = ParamStore::new();
        store.insert(
            param_names::SERVER_URL.into(),
            Setting::String("https://url-account.snowflakecomputing.com".to_owned()),
        );
        store.insert(
            param_names::HOST.into(),
            Setting::String("host-account.snowflakecomputing.com".to_owned()),
        );

        derive_account_from_host(&mut store, Some(Wrapper::NodeJs));

        assert_eq!(
            store.get(param_names::ACCOUNT),
            Some(&Setting::String("url-account".to_owned())),
        );
    }

    #[test_case("not-a-url" ; "not a url")]
    #[test_case("" ; "empty")]
    fn derive_account_from_host_falls_back_to_host_when_server_url_does_not_parse(
        server_url: &str,
    ) {
        let mut store = ParamStore::new();
        store.insert(
            param_names::SERVER_URL.into(),
            Setting::String(server_url.to_owned()),
        );
        store.insert(
            param_names::HOST.into(),
            Setting::String("host-account.snowflakecomputing.com".to_owned()),
        );

        derive_account_from_host(&mut store, Some(Wrapper::NodeJs));

        assert_eq!(
            store.get(param_names::ACCOUNT),
            Some(&Setting::String("host-account".to_owned())),
        );
    }

    #[test]
    fn derive_account_from_host_noop_when_server_url_does_not_parse_and_no_host() {
        let mut store = ParamStore::new();
        store.insert(
            param_names::SERVER_URL.into(),
            Setting::String("not-a-url".to_owned()),
        );

        derive_account_from_host(&mut store, Some(Wrapper::NodeJs));

        assert_eq!(store.get(param_names::ACCOUNT), None);
    }

    #[test]
    fn derive_account_from_host_skips_server_url_when_account_present() {
        let mut store = ParamStore::new();
        store.insert(
            param_names::ACCOUNT.into(),
            Setting::String("explicit".to_owned()),
        );
        store.insert(
            param_names::SERVER_URL.into(),
            Setting::String("https://other.snowflakecomputing.com".to_owned()),
        );

        derive_account_from_host(&mut store, Some(Wrapper::NodeJs));

        assert_eq!(
            store.get(param_names::ACCOUNT),
            Some(&Setting::String("explicit".to_owned())),
        );
    }

    #[test_case(None ; "no wrapper")]
    #[test_case(Some(Wrapper::Python) ; "python")]
    #[test_case(Some(Wrapper::Odbc) ; "odbc")]
    #[test_case(Some(Wrapper::Jdbc) ; "jdbc")]
    #[test_case(Some(Wrapper::DotNet) ; "dotnet")]
    fn derive_account_from_host_ignores_server_url_outside_nodejs(wrapper: Option<Wrapper>) {
        let mut with_host = ParamStore::new();
        with_host.insert(
            param_names::SERVER_URL.into(),
            Setting::String("https://url-account.snowflakecomputing.com".to_owned()),
        );
        with_host.insert(
            param_names::HOST.into(),
            Setting::String("host-account.snowflakecomputing.com".to_owned()),
        );
        let mut server_url_only = ParamStore::new();
        server_url_only.insert(
            param_names::SERVER_URL.into(),
            Setting::String("https://url-account.snowflakecomputing.com".to_owned()),
        );

        derive_account_from_host(&mut with_host, wrapper);
        derive_account_from_host(&mut server_url_only, wrapper);

        assert_eq!(
            with_host.get(param_names::ACCOUNT),
            Some(&Setting::String("host-account".to_owned())),
        );
        assert_eq!(server_url_only.get(param_names::ACCOUNT), None);
    }

    #[test]
    fn derive_account_from_host_noop_when_no_host() {
        let mut store = ParamStore::new();

        derive_account_from_host(&mut store, None);

        assert_eq!(store.get(param_names::ACCOUNT), None);
    }

    // --- derive_host_from_account tests ---

    #[test_case("myaccount", "myaccount.snowflakecomputing.com" ; "simple account")]
    #[test_case("myaccount.us-east-1", "myaccount.us-east-1.snowflakecomputing.com" ; "account with region")]
    #[test_case("myorg-myaccount", "myorg-myaccount.snowflakecomputing.com" ; "org-account format")]
    fn derive_host_from_account_constructs_host(account: &str, expected_host: &str) {
        let mut store = ParamStore::new();
        store.insert(
            param_names::ACCOUNT.into(),
            Setting::String(account.to_owned()),
        );

        derive_host_from_account(&mut store);

        assert_eq!(
            store.get(param_names::HOST),
            Some(&Setting::String(expected_host.to_owned())),
        );
    }

    #[test]
    fn derive_host_from_account_skips_when_host_present() {
        let mut store = ParamStore::new();
        store.insert(
            param_names::ACCOUNT.into(),
            Setting::String("myaccount".to_owned()),
        );
        store.insert(
            param_names::HOST.into(),
            Setting::String("custom.host.com".to_owned()),
        );

        derive_host_from_account(&mut store);

        assert_eq!(
            store.get(param_names::HOST),
            Some(&Setting::String("custom.host.com".to_owned())),
        );
    }

    #[test]
    fn derive_host_from_account_skips_when_server_url_present() {
        let mut store = ParamStore::new();
        store.insert(
            param_names::ACCOUNT.into(),
            Setting::String("myaccount".to_owned()),
        );
        store.insert(
            param_names::SERVER_URL.into(),
            Setting::String("https://custom.url".to_owned()),
        );

        derive_host_from_account(&mut store);

        assert_eq!(store.get(param_names::HOST), None);
    }

    #[test]
    fn derive_host_from_account_noop_when_no_account() {
        let mut store = ParamStore::new();

        derive_host_from_account(&mut store);

        assert_eq!(store.get(param_names::HOST), None);
    }

    fn make_paths(dir: &TempDir) -> ConfigPaths {
        ConfigPaths {
            config_file: Some(dir.path().join("config.toml")),
            connections_file: Some(dir.path().join("connections.toml")),
        }
    }

    fn write_config(dir: &TempDir, filename: &str, content: &str) {
        let path = dir.path().join(filename);
        fs::write(&path, content).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        }
    }

    #[test]
    fn connection_url_values_reach_connection_config() {
        let temp_dir = TempDir::new().unwrap();
        let paths = make_paths(&temp_dir);
        write_config(
            &temp_dir,
            "connections.toml",
            r#"
[profile]
account = "profile-account"
host = "profile.snowflake.com"
server_url = "https://profile.snowflake.com"
port = 8080
protocol = "http"
ssl = false
database = "profile_db"
schema = "profile_schema"
warehouse = "profile_wh"
role = "profile_role"
login_timeout = 29
"#,
        );

        let mut explicit = ParamStore::new();
        explicit.insert(
            param_names::CONNECTION_NAME.into(),
            Setting::String("profile".into()),
        );
        explicit.insert(
            param_names::SCHEMA.into(),
            Setting::String("explicit_schema".into()),
        );
        let (resolved, warnings) = resolve_connection_url(
            concat!(
                "snowflake://url-user:url-pw@url-account/path_db/url_schema?",
                "database=query_db&warehouse=&role=&loginTimeout=-1&",
                "proxyHost=proxy.snowflake.com&proxyPort=8443&singleAuthenticationPrompt=false"
            ),
            &explicit,
            &paths,
        )
        .unwrap();

        let config = connection_config::ConnectionConfig::build(&resolved).unwrap();
        assert_eq!(config.server.account, "url-account");
        assert_eq!(
            config.server.server_url,
            "https://url-account.snowflakecomputing.com"
        );
        let connection_config::AuthConfig::Password { user, password, .. } = config.auth else {
            panic!("expected password authentication");
        };
        assert_eq!(user, "url-user");
        assert_eq!(password.reveal(), "url-pw");
        assert_eq!(config.session.database.as_deref(), Some("query_db"));
        assert_eq!(config.session.schema.as_deref(), Some("explicit_schema"));
        assert_eq!(config.session.warehouse.as_deref(), Some("profile_wh"));
        assert_eq!(config.session.role.as_deref(), Some("profile_role"));
        assert_eq!(config.proxy.host.as_deref(), Some("proxy.snowflake.com"));
        assert_eq!(config.proxy.port, Some(8443));
        assert_eq!(
            resolved.get(param_names::PROXY_PORT),
            Some(&Setting::Int(8443))
        );
        assert!(!config.disable_parallel_user_prompt);
        assert_eq!(
            crate::config::TimeoutConfig::from_params(&resolved, None).login_timeout,
            Some(std::time::Duration::from_secs(29))
        );
        assert_eq!(
            warnings,
            [
                "query parameter `database` overrides the value from the connection-string path/authority",
                "ignored empty query parameter `warehouse`",
                "ignored empty query parameter `role`",
                "dropped `loginTimeout`: value is not a valid integer in range",
            ]
        );
    }

    #[test]
    fn connection_url_empty_password_inherits_profile_password() {
        let temp_dir = TempDir::new().unwrap();
        write_config(
            &temp_dir,
            "connections.toml",
            "[profile]\npassword = \"profile-pw\"\n",
        );
        let mut explicit = ParamStore::new();
        explicit.insert(
            param_names::CONNECTION_NAME.into(),
            Setting::String("profile".into()),
        );
        let (resolved, warnings) =
            resolve_connection_url("url-user:@url-account", &explicit, &make_paths(&temp_dir))
                .unwrap();

        let config = connection_config::ConnectionConfig::build(&resolved).unwrap();
        let connection_config::AuthConfig::Password { password, .. } = config.auth else {
            panic!("expected password authentication");
        };
        assert_eq!(password.reveal(), "profile-pw");
        assert_eq!(
            warnings,
            ["ignored empty password in connection-string userinfo"]
        );
    }

    #[test]
    fn connection_url_normalizes_host_underscores_unless_preserved() {
        let temp_dir = TempDir::new().unwrap();
        let paths = make_paths(&temp_dir);
        let mut explicit = ParamStore::new();
        for (preserve, host) in [
            (false, "org-my-account.snowflakecomputing.com"),
            (true, "org-my_account.snowflakecomputing.com"),
        ] {
            explicit.insert(
                param_names::PRESERVE_UNDERSCORES_IN_HOSTNAME.into(),
                Setting::Bool(preserve),
            );
            let (resolved, _) =
                resolve_connection_url("url-user:url-pw@org-my_account", &explicit, &paths)
                    .unwrap();
            let config = connection_config::ConnectionConfig::build(&resolved).unwrap();
            assert_eq!(config.server.account, "org-my_account");
            assert_eq!(config.server.server_url, format!("https://{host}"));
        }
    }

    #[test]
    fn connection_url_rejects_invalid_normalized_host_unless_preserved() {
        let temp_dir = TempDir::new().unwrap();
        let paths = make_paths(&temp_dir);
        let mut preserve = ParamStore::new();
        preserve.insert(
            param_names::PRESERVE_UNDERSCORES_IN_HOSTNAME.into(),
            Setting::Bool(true),
        );
        for (authority, host) in [
            ("acct_.us-east-1", "acct_.us-east-1.snowflakecomputing.com"),
            (
                "_acct.snowflakecomputing.com",
                "_acct.snowflakecomputing.com",
            ),
        ] {
            let dsn = format!("url-user:url-pw@{authority}");
            let Err(err) = resolve_connection_url(&dsn, &ParamStore::new(), &paths) else {
                panic!("expected an invalid DNS label after underscore normalization");
            };
            assert!(matches!(
                err,
                ResolveConnectionUrlError::InvalidConnectionUrl {
                    source: DsnError::InvalidHost { .. },
                    ..
                }
            ));
            assert_eq!(err.to_string(), "invalid host in connection string");
            let debug = format!("{err:?}");
            for value in ["url-user", "url-pw", ".snowflakecomputing.com"] {
                assert!(!debug.contains(value));
            }

            let (resolved, _) = resolve_connection_url(&dsn, &preserve, &paths).unwrap();
            let config = connection_config::ConnectionConfig::build(&resolved).unwrap();
            assert_eq!(config.server.server_url, format!("https://{host}"));
        }

        let server_url = "https://override.snowflake.com:8443";
        let mut explicit = ParamStore::new();
        explicit.insert(
            param_names::SERVER_URL.into(),
            Setting::String(server_url.into()),
        );
        let (resolved, _) = resolve_connection_url(
            "url-user:url-pw@acct_.snowflakecomputing.com?account=acct_",
            &explicit,
            &paths,
        )
        .unwrap();
        let config = connection_config::ConnectionConfig::build(&resolved).unwrap();
        assert_eq!(config.server.server_url, server_url);
    }

    #[test]
    fn connection_url_protocol_defers_to_explicit_ssl_but_not_two_explicit_options() {
        let temp_dir = TempDir::new().unwrap();
        let paths = make_paths(&temp_dir);
        let mut explicit = ParamStore::new();
        explicit.insert(param_names::SSL.into(), Setting::Bool(true));
        let dsn = "url-user:url-pw@url-account?protocol=http";

        let (resolved, _) = resolve_connection_url(dsn, &explicit, &paths).unwrap();
        let config = connection_config::ConnectionConfig::build(&resolved).unwrap();
        assert_eq!(
            config.server.server_url,
            "https://url-account.snowflakecomputing.com"
        );

        explicit.insert(param_names::PROTOCOL.into(), Setting::String("http".into()));
        let (resolved, _) = resolve_connection_url(dsn, &explicit, &paths).unwrap();
        let Err(ConfigError::Validation { issues, .. }) =
            connection_config::ConnectionConfig::build(&resolved)
        else {
            panic!("expected a conflict between the two explicit transport options");
        };
        assert!(issues.iter().any(|issue| {
            issue.parameter == param_names::SSL.as_str()
                && issue.code == connection_config::ValidationCode::ConflictingParameters
        }));
    }

    #[test]
    fn connection_url_protocol_defers_to_explicit_server_url_but_invalid_protocol_is_validated() {
        let temp_dir = TempDir::new().unwrap();
        let paths = make_paths(&temp_dir);
        let dsn = "url-user:url-pw@url-account?protocol=ftp";
        let server_url = "https://actual.snowflake.com:8443";
        let mut explicit = ParamStore::new();
        explicit.insert(
            param_names::SERVER_URL.into(),
            Setting::String(server_url.into()),
        );

        let (resolved, _) = resolve_connection_url(dsn, &explicit, &paths).unwrap();
        let config = connection_config::ConnectionConfig::build(&resolved).unwrap();
        assert_eq!(config.server.server_url, server_url);

        explicit.insert(param_names::PROTOCOL.into(), Setting::String("ftp".into()));
        for (dsn, options) in [
            (dsn, &ParamStore::new()),
            ("url-user:url-pw@url-account?protocol=https", &explicit),
        ] {
            let (resolved, _) = resolve_connection_url(dsn, options, &paths).unwrap();
            let Err(ConfigError::Validation { issues, .. }) =
                connection_config::ConnectionConfig::build(&resolved)
            else {
                panic!("expected the effective protocol to be validated");
            };
            assert!(issues.iter().any(|issue| {
                issue.parameter == param_names::PROTOCOL.as_str()
                    && issue.code == connection_config::ValidationCode::InvalidValue
            }));
        }
    }

    #[test]
    fn connection_url_ip_endpoints_require_an_account_but_accept_query_or_explicit_accounts() {
        let temp_dir = TempDir::new().unwrap();
        let paths = make_paths(&temp_dir);
        for host in ["[::1]", "127.0.0.1:443", "127.1:443"] {
            let dsn = format!("url-user:url-pw@{host}/db");
            let mut explicit = ParamStore::new();
            let err = resolve_connection_url(&dsn, &explicit, &paths).unwrap_err();
            assert!(matches!(
                err,
                ResolveConnectionUrlError::Configuration { source, .. }
                    if matches!(source.as_ref(), ConfigError::MissingParameter { parameter, .. }
                        if parameter.as_str() == param_names::ACCOUNT.as_str())
            ));

            let (query_resolved, _) =
                resolve_connection_url(&format!("{dsn}?account=query-account"), &explicit, &paths)
                    .unwrap();
            explicit.insert(
                param_names::ACCOUNT.into(),
                Setting::String("explicit-account".into()),
            );
            let (explicit_resolved, _) = resolve_connection_url(&dsn, &explicit, &paths).unwrap();
            for (settings, account) in [
                (query_resolved, "query-account"),
                (explicit_resolved, "explicit-account"),
            ] {
                let config = connection_config::ConnectionConfig::build(&settings).unwrap();
                assert_eq!(config.server.account, account);
                assert_eq!(config.server.server_url, format!("https://{host}"));
            }
        }
    }

    #[test]
    fn connection_url_server_url_ip_takes_precedence_for_required_account() {
        let temp_dir = TempDir::new().unwrap();
        let paths = make_paths(&temp_dir);
        let mut explicit = ParamStore::new();
        let server_url = "https://127.0.0.1:8443";
        explicit.insert(
            param_names::SERVER_URL.into(),
            Setting::String(server_url.into()),
        );

        let dsn = "url-user:url-pw@dsn-acct.snowflakecomputing.com";
        assert!(matches!(
            resolve_connection_url(dsn, &explicit, &paths),
            Err(ResolveConnectionUrlError::Configuration { source, .. })
                if matches!(source.as_ref(), ConfigError::MissingParameter { parameter, .. }
                    if parameter.as_str() == param_names::ACCOUNT.as_str())
        ));

        let (resolved, _) =
            resolve_connection_url(&format!("{dsn}?account=query-account"), &explicit, &paths)
                .unwrap();
        let config = connection_config::ConnectionConfig::build(&resolved).unwrap();
        assert_eq!(config.server.account, "query-account");
        assert_eq!(config.server.server_url, server_url);
    }

    #[test]
    fn connection_url_reports_invalid_server_url_only_when_account_inference_needs_it() {
        let temp_dir = TempDir::new().unwrap();
        let paths = make_paths(&temp_dir);
        let dsn = "url-user:PrivatePassword@dsn-acct.snowflakecomputing.com";
        let server_url = "https://private-host.snowflake.com:99999/?token=PrivateToken";
        let mut explicit = ParamStore::new();
        explicit.insert(
            param_names::SERVER_URL.into(),
            Setting::String(server_url.into()),
        );

        let Err(err) = resolve_connection_url(dsn, &explicit, &paths) else {
            panic!("expected a configuration error for the effective server_url");
        };
        assert!(matches!(
            &err,
            ResolveConnectionUrlError::Configuration { source, .. }
                if matches!(source.as_ref(), ConfigError::InvalidParameterValue { parameter, .. }
                    if parameter.as_str() == param_names::SERVER_URL.as_str())
        ));
        let display = err.to_string();
        assert!(display.contains("server_url"));
        let debug = format!("{err:?}");
        for value in ["private-host", "99999", "PrivateToken", "PrivatePassword"] {
            assert!(!display.contains(value));
            assert!(!debug.contains(value));
        }

        explicit.insert(
            param_names::ACCOUNT.into(),
            Setting::String("explicit-acct".into()),
        );
        let (resolved, _) = resolve_connection_url(dsn, &explicit, &paths).unwrap();
        let config = connection_config::ConnectionConfig::build(&resolved).unwrap();
        assert_eq!(config.server.account, "explicit-acct");
        assert_eq!(config.server.server_url, server_url);
    }

    #[test]
    fn connection_url_derives_account_from_explicit_dns_endpoint_instead_of_url_ip() {
        let temp_dir = TempDir::new().unwrap();
        let paths = make_paths(&temp_dir);
        let mut explicit = ParamStore::new();
        explicit.insert(
            param_names::SERVER_URL.into(),
            Setting::String("https://org_myaccount.snowflakecomputing.com:8443".into()),
        );
        let (resolved, _) =
            resolve_connection_url("url-user:url-pw@[::1]/db", &explicit, &paths).unwrap();
        let config = connection_config::ConnectionConfig::build(&resolved).unwrap();
        assert_eq!(config.server.account, "org_myaccount");
        assert_eq!(
            config.server.server_url,
            "https://org-myaccount.snowflakecomputing.com:8443"
        );
    }

    #[test]
    fn connection_url_never_requires_or_inherits_a_default_profile() {
        let temp_dir = TempDir::new().unwrap();
        let paths = make_paths(&temp_dir);
        let explicit = ParamStore::new();
        let dsn = "url-user:url-pw@url-account";

        let (resolved, _) = resolve_connection_url(dsn, &explicit, &paths).unwrap();
        assert_eq!(
            resolved.get_string(param_names::ACCOUNT).as_deref(),
            Some("url-account")
        );

        write_config(
            &temp_dir,
            "connections.toml",
            "[default]\nwarehouse = \"default-only-warehouse\"\nrole = \"default-only-role\"\n",
        );
        let (resolved, _) = resolve_connection_url(dsn, &explicit, &paths).unwrap();
        let config = connection_config::ConnectionConfig::build(&resolved).unwrap();
        assert_eq!(config.session.warehouse, None);
        assert_eq!(config.session.role, None);
    }

    #[test]
    fn named_profile_loads_from_overridden_connections_file_not_default_location() {
        let snowflake_home = TempDir::new().unwrap();
        write_config(
            &snowflake_home,
            "connections.toml",
            r#"
[custom]
account = "home-account"
user = "home-user"
"#,
        );
        write_config(&snowflake_home, "config.toml", "");

        let custom_dir = TempDir::new().unwrap();
        write_config(
            &custom_dir,
            "custom.toml",
            r#"
[custom]
account = "custom-account"
user = "custom-user"
"#,
        );

        let mut explicit = ParamStore::new();
        explicit.insert(
            "connection_name".to_owned(),
            Setting::String("custom".into()),
        );
        let paths = ConfigPaths {
            connections_file: Some(custom_dir.path().join("custom.toml")),
            config_file: Some(snowflake_home.path().join("config.toml")),
        };

        let resolved = resolve_with_paths(&explicit, &paths, false).unwrap();

        assert_eq!(
            get_str(&resolved, param_names::ACCOUNT),
            Some("custom-account".to_owned())
        );
        assert_eq!(
            get_str(&resolved, param_names::USER),
            Some("custom-user".to_owned())
        );
    }

    #[test]
    fn named_profile_keeps_token_file_path_without_setting_token() {
        let temp_dir = TempDir::new().unwrap();
        let paths = make_paths(&temp_dir);
        write_config(
            &temp_dir,
            "connections.toml",
            r#"
[aws-oauth-file]
account = "file-account"
user = "file-user"
authenticator = "oauth"
token_file_path = "/Users/test/.snowflake/token"
"#,
        );

        let mut explicit = ParamStore::new();
        explicit.insert(
            "connection_name".to_owned(),
            Setting::String("aws-oauth-file".into()),
        );

        let resolved = resolve_with_paths(&explicit, &paths, false).unwrap();

        assert_eq!(
            get_str(&resolved, param_names::TOKEN_FILE_PATH),
            Some("/Users/test/.snowflake/token".to_owned())
        );
        assert_eq!(get_str(&resolved, param_names::TOKEN), None);
    }

    #[test]
    fn bare_connect_loads_default_profile_from_overridden_connections_file() {
        let snowflake_home = TempDir::new().unwrap();
        write_config(
            &snowflake_home,
            "connections.toml",
            r#"
[default]
account = "home-account"
user = "home-user"
"#,
        );
        write_config(&snowflake_home, "config.toml", "");

        let custom_dir = TempDir::new().unwrap();
        write_config(
            &custom_dir,
            "custom.toml",
            r#"
[default]
account = "custom-account"
user = "custom-user"
"#,
        );

        let paths = ConfigPaths {
            connections_file: Some(custom_dir.path().join("custom.toml")),
            config_file: Some(snowflake_home.path().join("config.toml")),
        };

        let resolved = resolve_with_paths(&ParamStore::new(), &paths, true).unwrap();

        assert_eq!(
            get_str(&resolved, param_names::ACCOUNT),
            Some("custom-account".to_owned())
        );
        assert_eq!(
            get_str(&resolved, param_names::USER),
            Some("custom-user".to_owned())
        );
    }

    #[test]
    fn explicit_settings_override_file_settings() {
        let temp_dir = TempDir::new().unwrap();
        let paths = make_paths(&temp_dir);
        write_config(
            &temp_dir,
            "connections.toml",
            r#"
[testconn]
account = "file_account"
user = "file_user"
"#,
        );

        let mut explicit = ParamStore::new();
        explicit.insert(
            "connection_name".to_owned(),
            Setting::String("testconn".to_owned()),
        );
        explicit.insert(
            "account".to_owned(),
            Setting::String("explicit_account".to_owned()),
        );

        let resolved = resolve_with_paths(&explicit, &paths, false).unwrap();

        if let Some(Setting::String(account)) = resolved.get(param_names::ACCOUNT) {
            assert_eq!(account, "explicit_account");
        } else {
            panic!("Expected account setting");
        }

        if let Some(Setting::String(user)) = resolved.get(param_names::USER) {
            assert_eq!(user, "file_user");
        } else {
            panic!("Expected user setting from file");
        }
    }

    #[test]
    fn file_settings_override_registry_defaults() {
        let temp_dir = TempDir::new().unwrap();
        let paths = make_paths(&temp_dir);
        write_config(
            &temp_dir,
            "connections.toml",
            r#"
[testconn]
account = "file_account"
protocol = "http"
"#,
        );

        let mut explicit = ParamStore::new();
        explicit.insert(
            "connection_name".to_owned(),
            Setting::String("testconn".to_owned()),
        );

        let resolved = resolve_with_paths(&explicit, &paths, false).unwrap();

        if let Some(Setting::String(protocol)) = resolved.get(param_names::PROTOCOL) {
            assert_eq!(protocol, "http");
        } else {
            panic!("Expected protocol setting");
        }
    }

    #[test]
    fn connections_toml_overrides_config_toml() {
        let temp_dir = TempDir::new().unwrap();
        let paths = make_paths(&temp_dir);
        write_config(
            &temp_dir,
            "config.toml",
            r#"
[connections.testconn]
account = "config_account"
user = "config_user"
"#,
        );
        write_config(
            &temp_dir,
            "connections.toml",
            r#"
[testconn]
account = "connections_account"
"#,
        );

        let mut explicit = ParamStore::new();
        explicit.insert(
            "connection_name".to_owned(),
            Setting::String("testconn".to_owned()),
        );

        let resolved = resolve_with_paths(&explicit, &paths, false).unwrap();

        if let Some(Setting::String(account)) = resolved.get(param_names::ACCOUNT) {
            assert_eq!(account, "connections_account");
        } else {
            panic!("Expected account setting");
        }

        if let Some(Setting::String(user)) = resolved.get(param_names::USER) {
            assert_eq!(user, "config_user");
        } else {
            panic!("Expected user setting");
        }
    }

    #[test]
    fn no_connection_name_uses_only_explicit_and_defaults() {
        let temp_dir = TempDir::new().unwrap();
        let paths = make_paths(&temp_dir);
        write_config(
            &temp_dir,
            "connections.toml",
            r#"
[testconn]
account = "file_account"
"#,
        );

        let mut explicit = ParamStore::new();
        explicit.insert(
            "account".to_owned(),
            Setting::String("explicit_account".to_owned()),
        );

        let resolved = resolve_with_paths(&explicit, &paths, false).unwrap();

        if let Some(Setting::String(account)) = resolved.get(param_names::ACCOUNT) {
            assert_eq!(account, "explicit_account");
        } else {
            panic!("Expected account setting");
        }

        // protocol has no registry default (handled by consumption code)
        assert_eq!(resolved.get(param_names::PROTOCOL), None);
    }

    fn get_str(map: &ParamStore, key: crate::config::param_registry::ParamKey) -> Option<String> {
        match map.get(key) {
            Some(Setting::String(v)) => Some(v.clone()),
            _ => None,
        }
    }

    #[test]
    fn integration_full_round_trip() {
        let temp_dir = TempDir::new().unwrap();
        let paths = make_paths(&temp_dir);
        write_config(
            &temp_dir,
            "config.toml",
            r#"
[connections.myconn]
account = "config_acct"
user = "config_user"
warehouse = "config_wh"
"#,
        );
        write_config(
            &temp_dir,
            "connections.toml",
            r#"
[myconn]
account = "conn_acct"
database = "conn_db"
"#,
        );

        let mut explicit = ParamStore::new();
        explicit.insert(
            "connection_name".to_owned(),
            Setting::String("myconn".to_owned()),
        );
        explicit.insert(
            "account".to_owned(),
            Setting::String("explicit_acct".to_owned()),
        );

        let resolved = resolve_with_paths(&explicit, &paths, false).unwrap();

        assert_eq!(
            get_str(&resolved, param_names::ACCOUNT),
            Some("explicit_acct".to_owned())
        );
        assert_eq!(
            get_str(&resolved, param_names::DATABASE),
            Some("conn_db".to_owned())
        );
        assert_eq!(
            get_str(&resolved, param_names::USER),
            Some("config_user".to_owned())
        );
        assert_eq!(
            get_str(&resolved, param_names::WAREHOUSE),
            Some("config_wh".to_owned())
        );
        // protocol has no registry default
        assert_eq!(get_str(&resolved, param_names::PROTOCOL), None);
    }

    // --- Default-profile fallback tests (SNOW-3647714) ---

    #[test]
    fn bare_connect_loads_default_profile() {
        let temp_dir = TempDir::new().unwrap();
        let paths = make_paths(&temp_dir);
        write_config(
            &temp_dir,
            "connections.toml",
            r#"
[default]
account = "default_acct"
user = "default_user"
"#,
        );

        let explicit = ParamStore::new();
        let resolved = resolve_with_paths(&explicit, &paths, true).unwrap();

        assert_eq!(
            get_str(&resolved, param_names::ACCOUNT),
            Some("default_acct".to_owned())
        );
        assert_eq!(
            get_str(&resolved, param_names::USER),
            Some("default_user".to_owned())
        );
    }

    #[test]
    fn bare_connect_merges_programmatic_base_over_default_profile() {
        let temp_dir = TempDir::new().unwrap();
        let paths = make_paths(&temp_dir);
        write_config(
            &temp_dir,
            "connections.toml",
            r#"
[default]
account = "profile_account"
user = "profile_user"
"#,
        );

        let mut programmatic_base = ParamStore::new();
        programmatic_base.insert(
            "account".to_owned(),
            Setting::String("database_account".to_owned()),
        );
        let resolved = resolve_with_paths(&programmatic_base, &paths, true).unwrap();

        assert_eq!(
            get_str(&resolved, param_names::ACCOUNT),
            Some("database_account".to_owned())
        );
        assert_eq!(
            get_str(&resolved, param_names::USER),
            Some("profile_user".to_owned())
        );
    }

    #[test]
    fn bare_connect_honors_default_connection_name_from_env_via_config_manager() {
        // The env-var branch is tested directly in config_manager unit tests.
        // Here we verify resolver wires it end-to-end via config.toml so the
        // test stays free of process-global env mutation (which races in
        // parallel test execution).
        let temp_dir = TempDir::new().unwrap();
        let paths = make_paths(&temp_dir);
        write_config(
            &temp_dir,
            "config.toml",
            r#"default_connection_name = "alt""#,
        );
        write_config(
            &temp_dir,
            "connections.toml",
            r#"
[default]
account = "should_not_be_used"
user = "wrong_user"

[alt]
account = "alt_acct"
user = "alt_user"
"#,
        );

        let explicit = ParamStore::new();
        let resolved = resolve_with_paths(&explicit, &paths, true).unwrap();
        assert_eq!(
            get_str(&resolved, param_names::ACCOUNT),
            Some("alt_acct".to_owned())
        );
        assert_eq!(
            get_str(&resolved, param_names::USER),
            Some("alt_user".to_owned())
        );
    }

    #[test]
    fn bare_connect_honors_default_connection_name_in_config_toml() {
        let temp_dir = TempDir::new().unwrap();
        let paths = make_paths(&temp_dir);
        write_config(
            &temp_dir,
            "config.toml",
            r#"
default_connection_name = "alt"
"#,
        );
        write_config(
            &temp_dir,
            "connections.toml",
            r#"
[default]
account = "should_not_be_used"

[alt]
account = "alt_acct"
user = "alt_user"
"#,
        );

        let explicit = ParamStore::new();
        let resolved = resolve_with_paths(&explicit, &paths, true).unwrap();

        assert_eq!(
            get_str(&resolved, param_names::ACCOUNT),
            Some("alt_acct".to_owned())
        );
    }

    #[test]
    fn explicit_params_do_not_trigger_default_profile_load() {
        let temp_dir = TempDir::new().unwrap();
        let paths = make_paths(&temp_dir);
        write_config(
            &temp_dir,
            "connections.toml",
            r#"
[default]
account = "default_acct"
user = "profile_user"
password = "profile_pwd"
"#,
        );

        // Caller passes explicit account without bare_connect — must NOT merge [default]
        let mut explicit = ParamStore::new();
        explicit.insert(
            "account".to_owned(),
            Setting::String("explicit_acct".to_owned()),
        );

        let resolved = resolve_with_paths(&explicit, &paths, false).unwrap();

        assert_eq!(
            get_str(&resolved, param_names::ACCOUNT),
            Some("explicit_acct".to_owned())
        );
        // user must NOT have leaked in from [default]
        assert_eq!(get_str(&resolved, param_names::USER), None);
    }

    // --- apply_spcs_env_vars tests ---

    fn spcs_env<'a>(vars: &'a [(&'a str, &'a str)]) -> impl Fn(&str) -> Option<OsString> + 'a {
        move |key| {
            vars.iter()
                .find_map(|&(name, value)| (key == name).then(|| value.into()))
        }
    }

    #[test]
    fn spcs_env_vars_noop_when_gate_not_set() {
        let env = spcs_env(&[
            (env_vars::SNOWFLAKE_ACCOUNT, "myaccount"),
            (env_vars::SNOWFLAKE_HOST, "myaccount.snowflakecomputing.com"),
        ]);
        let mut store = ParamStore::new();
        apply_spcs_env_vars(&mut store, true, &env);
        assert_eq!(store.get(param_names::ACCOUNT), None);
        assert_eq!(store.get(param_names::HOST), None);
    }

    #[test]
    fn spcs_env_vars_populate_account_and_host_when_gate_set() {
        let env = spcs_env(&[
            (env_vars::SNOWFLAKE_RUNNING_INSIDE_SPCS, "true"),
            (env_vars::SNOWFLAKE_ACCOUNT, "myaccount"),
            (env_vars::SNOWFLAKE_HOST, "myaccount.snowflakecomputing.com"),
        ]);
        let mut store = ParamStore::new();
        apply_spcs_env_vars(&mut store, true, &env);
        assert_eq!(
            store.get(param_names::ACCOUNT),
            Some(&Setting::String("myaccount".into()))
        );
        assert_eq!(
            store.get(param_names::HOST),
            Some(&Setting::String("myaccount.snowflakecomputing.com".into()))
        );
        assert_eq!(store.get(param_names::DATABASE), None);
        assert_eq!(store.get(param_names::SCHEMA), None);
    }

    #[test]
    fn spcs_env_vars_database_and_schema_are_optional() {
        let env = spcs_env(&[
            (env_vars::SNOWFLAKE_RUNNING_INSIDE_SPCS, "true"),
            (env_vars::SNOWFLAKE_ACCOUNT, "acct"),
            (env_vars::SNOWFLAKE_HOST, "acct.snowflakecomputing.com"),
            (env_vars::SNOWFLAKE_DATABASE, "mydb"),
            (env_vars::SNOWFLAKE_SCHEMA, "myschema"),
        ]);
        let mut store = ParamStore::new();
        apply_spcs_env_vars(&mut store, true, &env);
        assert_eq!(
            store.get(param_names::DATABASE),
            Some(&Setting::String("mydb".into()))
        );
        assert_eq!(
            store.get(param_names::SCHEMA),
            Some(&Setting::String("myschema".into()))
        );
    }

    #[test]
    fn connection_url_takes_its_endpoint_but_inherits_session_settings_from_spcs() {
        let temp_dir = TempDir::new().unwrap();
        let paths = make_paths(&temp_dir);
        let env = spcs_env(&[
            (env_vars::SNOWFLAKE_RUNNING_INSIDE_SPCS, "true"),
            (env_vars::SNOWFLAKE_ACCOUNT, "spcs-account"),
            (env_vars::SNOWFLAKE_HOST, "spcs.snowflake.com"),
            (env_vars::SNOWFLAKE_DATABASE, "spcs-db"),
            (env_vars::SNOWFLAKE_SCHEMA, "spcs-schema"),
        ]);
        let (resolved, _) = resolve_connection_url_with_spcs_env(
            "url-user:url-pw@url.snowflakecomputing.com",
            &ParamStore::new(),
            &paths,
            &env,
        )
        .unwrap();

        let config = connection_config::ConnectionConfig::build(&resolved).unwrap();
        assert_eq!(config.server.account, "url");
        assert_eq!(
            config.server.server_url,
            "https://url.snowflakecomputing.com"
        );
        assert_eq!(config.session.database.as_deref(), Some("spcs-db"));
        assert_eq!(config.session.schema.as_deref(), Some("spcs-schema"));
    }

    #[test]
    fn spcs_env_vars_overridden_by_explicit_in_full_resolve() {
        let temp_dir = TempDir::new().unwrap();
        let paths = make_paths(&temp_dir);

        let env = spcs_env(&[
            (env_vars::SNOWFLAKE_RUNNING_INSIDE_SPCS, "true"),
            (env_vars::SNOWFLAKE_ACCOUNT, "spcs-account"),
            (
                env_vars::SNOWFLAKE_HOST,
                "spcs-account.snowflakecomputing.com",
            ),
            (env_vars::SNOWFLAKE_DATABASE, "spcs-db"),
        ]);
        let mut explicit = ParamStore::new();
        explicit.insert(
            "account".to_owned(),
            Setting::String("explicit-account".to_owned()),
        );
        let resolved = resolve_layers(&explicit, &paths, false, None, None, &env).unwrap();
        // Explicit wins over SPCS env var.
        assert_eq!(
            get_str(&resolved, param_names::ACCOUNT),
            Some("explicit-account".to_owned())
        );
        // SPCS HOST env var still populates when not explicitly overridden.
        assert_eq!(
            get_str(&resolved, param_names::HOST),
            Some("spcs-account.snowflakecomputing.com".to_owned())
        );
        // SPCS DATABASE env var populates.
        assert_eq!(
            get_str(&resolved, param_names::DATABASE),
            Some("spcs-db".to_owned())
        );
    }

    #[test]
    fn spcs_env_vars_overridden_by_toml_profile() {
        let temp_dir = TempDir::new().unwrap();
        let paths = make_paths(&temp_dir);
        write_config(
            &temp_dir,
            "connections.toml",
            r#"
[myconn]
account = "toml-account"
host = "toml-account.snowflakecomputing.com"
database = "toml-db"
"#,
        );

        let env = spcs_env(&[
            (env_vars::SNOWFLAKE_RUNNING_INSIDE_SPCS, "true"),
            (env_vars::SNOWFLAKE_ACCOUNT, "spcs-account"),
            (
                env_vars::SNOWFLAKE_HOST,
                "spcs-account.snowflakecomputing.com",
            ),
            (env_vars::SNOWFLAKE_DATABASE, "spcs-db"),
        ]);
        let mut explicit = ParamStore::new();
        explicit.insert(
            "connection_name".to_owned(),
            Setting::String("myconn".to_owned()),
        );
        let resolved = resolve_layers(&explicit, &paths, false, None, None, &env).unwrap();
        // TOML wins over SPCS env vars.
        assert_eq!(
            get_str(&resolved, param_names::ACCOUNT),
            Some("toml-account".to_owned())
        );
        assert_eq!(
            get_str(&resolved, param_names::DATABASE),
            Some("toml-db".to_owned())
        );
    }

    #[test]
    fn non_locator_user_params_do_not_trigger_default_profile_load() {
        // connect(user="alice") supplied an option, so the wrapper sets
        // no_connection_details=false. Even though no locator (account/host) is
        // present, the resolver must NOT load the default profile — legacy
        // `is_kwargs_empty` parity. The connect then fails on missing account.
        let temp_dir = TempDir::new().unwrap();
        let paths = make_paths(&temp_dir);
        write_config(
            &temp_dir,
            "connections.toml",
            r#"
[default]
account = "default_acct"
user = "profile_user"
password = "profile_pwd"
"#,
        );

        let mut explicit = ParamStore::new();
        explicit.insert("user".to_owned(), Setting::String("alice".to_owned()));

        let resolved = resolve_with_paths(&explicit, &paths, false).unwrap();

        // account must NOT have been loaded from [default]
        assert_eq!(get_str(&resolved, param_names::ACCOUNT), None);
        // user comes from explicit, not from [default]
        assert_eq!(
            get_str(&resolved, param_names::USER),
            Some("alice".to_owned())
        );
    }

    #[test]
    fn bare_connect_with_no_default_profile_errors() {
        let temp_dir = TempDir::new().unwrap();
        let paths = make_paths(&temp_dir);
        write_config(
            &temp_dir,
            "connections.toml",
            r#"
[other]
account = "other_acct"
"#,
        );

        let explicit = ParamStore::new();
        let result = resolve_with_paths(&explicit, &paths, true);

        let err = result.unwrap_err();
        assert!(
            matches!(&err, ConfigError::ConnectionNotFound { name, .. } if name == "default"),
            "Expected ConnectionNotFound for 'default', got: {err}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn skip_flag_allows_loading_connection_from_world_writable_file() {
        use std::os::unix::fs::PermissionsExt;

        let temp_dir = TempDir::new().unwrap();
        let paths = make_paths(&temp_dir);

        let connections_path = temp_dir.path().join("connections.toml");
        fs::write(
            &connections_path,
            "[myconn]\naccount = \"myaccount\"\nuser = \"myuser\"\n",
        )
        .unwrap();
        // World-writable: normally rejected by check_file_permissions
        fs::set_permissions(&connections_path, fs::Permissions::from_mode(0o666)).unwrap();

        // Without the flag: should fail with InsecurePermissions
        let mut explicit = ParamStore::new();
        explicit.insert(
            param_names::CONNECTION_NAME.into(),
            Setting::String("myconn".to_owned()),
        );
        assert!(
            matches!(
                resolve_with_paths(&explicit, &paths, false),
                Err(crate::config::ConfigError::InsecurePermissions { .. })
            ),
            "expected InsecurePermissions without skip flag"
        );

        // With the flag: should succeed
        explicit.insert(
            param_names::UNSAFE_SKIP_CONFIG_FILE_PERMISSIONS_CHECK.into(),
            Setting::Bool(true),
        );
        let resolved = resolve_with_paths(&explicit, &paths, false).unwrap();
        assert_eq!(
            get_str(&resolved, param_names::ACCOUNT),
            Some("myaccount".to_owned())
        );
    }

    // --- Connection diagnostic params via connections.toml (SNOW-3864169) ---

    #[test]
    fn connections_toml_profile_enables_diagnostic() {
        use crate::config::connection_config::{ConnectionConfig, DiagnosticConfig};

        let temp_dir = TempDir::new().unwrap();
        let paths = make_paths(&temp_dir);
        write_config(
            &temp_dir,
            "connections.toml",
            r#"
[production]
account = "myaccount"
user = "myuser"
password = "mypassword"
enable_connection_diag = true
connection_diag_log_path = "/var/log/sfdiag"
connection_diag_allowlist_path = "/var/snowflake/allowlist.json"
"#,
        );

        let mut explicit = ParamStore::new();
        explicit.insert(
            param_names::CONNECTION_NAME.into(),
            Setting::String("production".to_owned()),
        );

        let resolved = resolve_with_paths(&explicit, &paths, false).unwrap();
        let config = ConnectionConfig::build(&resolved).unwrap();

        match config.diagnostic {
            DiagnosticConfig::Enabled {
                log_path,
                allowlist_path,
                ..
            } => {
                assert_eq!(log_path, Some("/var/log/sfdiag".into()));
                assert_eq!(allowlist_path, Some("/var/snowflake/allowlist.json".into()));
            }
            DiagnosticConfig::Disabled => {
                panic!(
                    "enable_connection_diag = true in a connections.toml profile \
                     must produce DiagnosticConfig::Enabled"
                );
            }
        }
    }

    #[test]
    fn connections_toml_profile_leaves_diagnostic_disabled_by_default() {
        use crate::config::connection_config::{ConnectionConfig, DiagnosticConfig};

        let temp_dir = TempDir::new().unwrap();
        let paths = make_paths(&temp_dir);
        write_config(
            &temp_dir,
            "connections.toml",
            r#"
[production]
account = "myaccount"
user = "myuser"
password = "mypassword"
"#,
        );

        let mut explicit = ParamStore::new();
        explicit.insert(
            param_names::CONNECTION_NAME.into(),
            Setting::String("production".to_owned()),
        );

        let resolved = resolve_with_paths(&explicit, &paths, false).unwrap();
        let config = ConnectionConfig::build(&resolved).unwrap();

        assert!(matches!(config.diagnostic, DiagnosticConfig::Disabled));
    }

    #[test_case(None, false ; "absent")]
    #[test_case(Some(Setting::Bool(true)), true ; "bool true")]
    #[test_case(Some(Setting::Bool(false)), false ; "bool false")]
    #[test_case(Some(Setting::String("true".to_owned())), true ; "string true")]
    #[test_case(Some(Setting::String("false".to_owned())), false ; "string false")]
    fn diagnostic_config_reads_preserve_underscores_in_hostname(
        value: Option<Setting>,
        expected: bool,
    ) {
        use crate::config::connection_config::{ConnectionConfig, DiagnosticConfig};

        let temp_dir = TempDir::new().unwrap();
        let paths = make_paths(&temp_dir);

        let mut explicit = ParamStore::new();
        for (key, setting) in [
            (param_names::ACCOUNT, "myaccount"),
            (param_names::USER, "myuser"),
            (param_names::PASSWORD, "mypassword"),
        ] {
            explicit.insert(key.into(), Setting::String(setting.to_owned()));
        }
        explicit.insert(
            param_names::ENABLE_CONNECTION_DIAG.into(),
            Setting::Bool(true),
        );
        if let Some(value) = value {
            explicit.insert(param_names::PRESERVE_UNDERSCORES_IN_HOSTNAME.into(), value);
        }

        let resolved = resolve_with_paths(&explicit, &paths, false).unwrap();
        let config = ConnectionConfig::build(&resolved).unwrap();

        let DiagnosticConfig::Enabled {
            preserve_underscores_in_hostname,
            ..
        } = config.diagnostic
        else {
            panic!("enable_connection_diag = true must produce DiagnosticConfig::Enabled");
        };
        assert_eq!(preserve_underscores_in_hostname, expected);
    }

    /// `connections.toml` with a `[testconn]` profile carrying `extra`.
    fn write_profile(temp_dir: &TempDir, extra: &str) {
        write_config(
            temp_dir,
            "connections.toml",
            &format!("[testconn]\naccount = \"file_account\"\n{extra}\n"),
        );
    }

    fn odbc_profile_explicit() -> ParamStore {
        let mut explicit = ParamStore::new();
        explicit.insert(
            param_names::CONNECTION_NAME.into(),
            Setting::String("testconn".to_owned()),
        );
        explicit
    }

    #[test]
    fn odbc_mirrors_a_caller_authentication_timeout_onto_login_timeout() {
        // ODBC has no way to address `login_timeout`, so without the mirror the
        // outer login wrap would stay at the registry default (120 s) and cap a
        // caller who asked for 300 s via `AUTHENTICATION_TIMEOUT` or
        // `SQL_ATTR_LOGIN_TIMEOUT`.
        let temp_dir = TempDir::new().unwrap();
        let paths = make_paths(&temp_dir);

        let mut explicit = ParamStore::new();
        explicit.insert(
            param_names::AUTHENTICATION_TIMEOUT.into(),
            Setting::Int(300),
        );

        let resolved =
            resolve_with_paths_for_wrapper(&explicit, &paths, false, Some(Wrapper::Odbc)).unwrap();

        assert_eq!(resolved.get_int(param_names::LOGIN_TIMEOUT), Some(300));
    }

    #[test]
    fn odbc_defaults_both_timeouts_to_the_legacy_driver_budget() {
        // With no timeout anywhere, ODBC gets its own 300 s default rather than
        // the registry's 120 s — matching old ODBC's `LOGIN_TIMEOUT` connect
        // budget — and the outer wrap tracks it instead of capping at 120.
        let temp_dir = TempDir::new().unwrap();
        let paths = make_paths(&temp_dir);

        let resolved =
            resolve_with_paths_for_wrapper(&ParamStore::new(), &paths, false, Some(Wrapper::Odbc))
                .unwrap();

        assert_eq!(
            resolved.get_int(param_names::AUTHENTICATION_TIMEOUT),
            Some(ODBC_DEFAULT_AUTHENTICATION_TIMEOUT_SECS)
        );
        assert_eq!(
            resolved.get_int(param_names::LOGIN_TIMEOUT),
            Some(ODBC_DEFAULT_AUTHENTICATION_TIMEOUT_SECS)
        );
    }

    #[test]
    fn non_odbc_wrappers_keep_login_timeout_independent() {
        // Every other wrapper can set `login_timeout` directly, so an
        // `authentication_timeout` (the Okta budget) must not leak into the
        // outer login wrap, and the ODBC-only default must not apply.
        let temp_dir = TempDir::new().unwrap();
        let paths = make_paths(&temp_dir);

        let mut explicit = ParamStore::new();
        explicit.insert(
            param_names::AUTHENTICATION_TIMEOUT.into(),
            Setting::Int(300),
        );

        for wrapper in [None, Some(Wrapper::Python), Some(Wrapper::Jdbc)] {
            let resolved =
                resolve_with_paths_for_wrapper(&explicit, &paths, false, wrapper).unwrap();

            assert_eq!(
                resolved.get_int(param_names::LOGIN_TIMEOUT),
                Some(DEFAULT_LOGIN_TIMEOUT_SECS as i64),
                "{wrapper:?} should keep the registry default"
            );
        }
    }

    #[test]
    fn odbc_config_profile_outranks_the_wrapper_default_timeout() {
        // A `connections.toml` profile is the one path that reaches the
        // canonical `login_timeout` under ODBC (profile keys resolve under the
        // Python flavor). With no caller timeout, ODBC's own 300 s default must
        // not outrank the profile — it is a driver default, not user intent.
        let temp_dir = TempDir::new().unwrap();
        let paths = make_paths(&temp_dir);
        write_profile(&temp_dir, "login_timeout = 30\nauthentication_timeout = 45");

        let resolved = resolve_with_paths_for_wrapper(
            &odbc_profile_explicit(),
            &paths,
            false,
            Some(Wrapper::Odbc),
        )
        .unwrap();

        assert_eq!(resolved.get_int(param_names::LOGIN_TIMEOUT), Some(30));
        assert_eq!(
            resolved.get_int(param_names::AUTHENTICATION_TIMEOUT),
            Some(45)
        );
    }

    #[test]
    fn odbc_caller_timeout_outranks_a_config_profile_login_timeout() {
        // A DSN `AUTHENTICATION_TIMEOUT` / `SQL_ATTR_LOGIN_TIMEOUT` is the
        // caller's own value, so normal explicit-over-profile precedence applies
        // and it drives the outer wrap too. Otherwise the profile's 30 s would
        // kill a login the caller explicitly budgeted 300 s for.
        let temp_dir = TempDir::new().unwrap();
        let paths = make_paths(&temp_dir);
        write_profile(&temp_dir, "login_timeout = 30");

        let mut explicit = odbc_profile_explicit();
        explicit.insert(
            param_names::AUTHENTICATION_TIMEOUT.into(),
            Setting::Int(300),
        );

        let resolved =
            resolve_with_paths_for_wrapper(&explicit, &paths, false, Some(Wrapper::Odbc)).unwrap();

        assert_eq!(resolved.get_int(param_names::LOGIN_TIMEOUT), Some(300));
        assert_eq!(
            resolved.get_int(param_names::AUTHENTICATION_TIMEOUT),
            Some(300)
        );
    }

    #[test]
    fn odbc_explicit_login_timeout_is_left_alone() {
        // Nothing in ODBC can set this today, but the guard keeps the mirror
        // from clobbering a programmatic `login_timeout` if that changes.
        let temp_dir = TempDir::new().unwrap();
        let paths = make_paths(&temp_dir);

        let mut explicit = ParamStore::new();
        explicit.insert(param_names::LOGIN_TIMEOUT.into(), Setting::Int(30));

        let resolved =
            resolve_with_paths_for_wrapper(&explicit, &paths, false, Some(Wrapper::Odbc)).unwrap();

        assert_eq!(resolved.get_int(param_names::LOGIN_TIMEOUT), Some(30));
    }

    #[test_case(2 ; "positive")]
    #[test_case(0 ; "no limit")]
    #[test_case(-1 ; "negative")]
    fn nodejs_login_timeout_also_sets_request_timeout(login_timeout: i64) {
        let temp_dir = TempDir::new().unwrap();
        let paths = make_paths(&temp_dir);
        let mut explicit = ParamStore::new();
        explicit.insert(
            param_names::LOGIN_TIMEOUT.into(),
            Setting::Int(login_timeout),
        );

        let resolved =
            resolve_with_paths_for_wrapper(&explicit, &paths, false, Some(Wrapper::NodeJs))
                .unwrap();

        assert_eq!(
            resolved.get_int(param_names::REQUEST_TIMEOUT),
            Some(login_timeout)
        );
    }

    #[test]
    fn nodejs_profile_retry_timeout_also_sets_request_timeout() {
        let temp_dir = TempDir::new().unwrap();
        let paths = make_paths(&temp_dir);
        write_profile(&temp_dir, "retry_timeout = 7");
        let mut explicit = ParamStore::new();
        explicit.insert(
            param_names::CONNECTION_NAME.into(),
            Setting::String("testconn".to_owned()),
        );

        let resolved =
            resolve_with_paths_for_wrapper(&explicit, &paths, false, Some(Wrapper::NodeJs))
                .unwrap();

        assert_eq!(resolved.get_int(param_names::LOGIN_TIMEOUT), Some(7));
        assert_eq!(resolved.get_int(param_names::REQUEST_TIMEOUT), Some(7));
    }

    #[test]
    fn nodejs_default_request_timeout_matches_the_default_login_timeout() {
        let temp_dir = TempDir::new().unwrap();
        let paths = make_paths(&temp_dir);

        let resolved = resolve_with_paths_for_wrapper(
            &ParamStore::new(),
            &paths,
            false,
            Some(Wrapper::NodeJs),
        )
        .unwrap();

        assert_eq!(
            resolved.get_int(param_names::REQUEST_TIMEOUT),
            Some(DEFAULT_LOGIN_TIMEOUT_SECS as i64)
        );
    }

    #[test]
    fn non_nodejs_wrappers_keep_request_timeout_independent() {
        let temp_dir = TempDir::new().unwrap();
        let paths = make_paths(&temp_dir);
        let mut explicit = ParamStore::new();
        explicit.insert(param_names::LOGIN_TIMEOUT.into(), Setting::Int(2));

        for wrapper in [None, Some(Wrapper::Python), Some(Wrapper::Jdbc)] {
            let resolved =
                resolve_with_paths_for_wrapper(&explicit, &paths, false, wrapper).unwrap();

            assert_eq!(
                resolved.get_int(param_names::REQUEST_TIMEOUT),
                Some(DEFAULT_REQUEST_TIMEOUT_SECS as i64),
                "{wrapper:?} should keep the registry default"
            );
        }
    }

    #[test]
    fn python_disables_an_unset_retry_window() {
        let temp_dir = TempDir::new().unwrap();
        let paths = make_paths(&temp_dir);

        let resolved = resolve_with_paths_for_wrapper(
            &ParamStore::new(),
            &paths,
            false,
            Some(Wrapper::Python),
        )
        .unwrap();

        assert_eq!(resolved.get_int(param_names::RETRY_WINDOW), Some(0));
    }

    #[test]
    fn python_keeps_an_explicit_retry_window() {
        let temp_dir = TempDir::new().unwrap();
        let paths = make_paths(&temp_dir);
        let mut explicit = ParamStore::new();
        explicit.insert(param_names::RETRY_WINDOW.into(), Setting::Int(60));

        let resolved =
            resolve_with_paths_for_wrapper(&explicit, &paths, false, Some(Wrapper::Python))
                .unwrap();

        assert_eq!(resolved.get_int(param_names::RETRY_WINDOW), Some(60));
    }

    #[test]
    fn python_keeps_a_profile_retry_window() {
        let temp_dir = TempDir::new().unwrap();
        let paths = make_paths(&temp_dir);
        write_profile(&temp_dir, "retry_window = 45");
        let mut explicit = ParamStore::new();
        explicit.insert(
            param_names::CONNECTION_NAME.into(),
            Setting::String("testconn".to_owned()),
        );

        let resolved =
            resolve_with_paths_for_wrapper(&explicit, &paths, false, Some(Wrapper::Python))
                .unwrap();

        assert_eq!(resolved.get_int(param_names::RETRY_WINDOW), Some(45));
    }

    #[test_case(None ; "no wrapper")]
    #[test_case(Some(Wrapper::Jdbc) ; "jdbc")]
    #[test_case(Some(Wrapper::Odbc) ; "odbc")]
    #[test_case(Some(Wrapper::DotNet) ; "dotnet")]
    #[test_case(Some(Wrapper::NodeJs) ; "nodejs")]
    fn non_python_wrappers_leave_the_retry_window_unset(wrapper: Option<Wrapper>) {
        let temp_dir = TempDir::new().unwrap();
        let paths = make_paths(&temp_dir);

        let resolved =
            resolve_with_paths_for_wrapper(&ParamStore::new(), &paths, false, wrapper).unwrap();

        assert_eq!(resolved.get(param_names::RETRY_WINDOW), None);
    }

    #[test_case("myaccount.us-east-1", None, "myaccount", "myaccount.us-east-1.snowflakecomputing.com"; "region")]
    #[test_case("myaccount.us-east-1.aws", None, "myaccount", "myaccount.us-east-1.aws.snowflakecomputing.com"; "region and cloud")]
    #[test_case("myaccount", None, "myaccount", "myaccount.snowflakecomputing.com"; "no region")]
    #[test_case("myaccount.us-east-1", Some("custom.snowflakecomputing.com"), "myaccount", "custom.snowflakecomputing.com"; "explicit host")]
    fn dotnet_drops_region_from_account_not_host(
        account: &str,
        host: Option<&str>,
        expected_account: &str,
        expected_host: &str,
    ) {
        let temp_dir = TempDir::new().unwrap();
        let paths = make_paths(&temp_dir);

        let mut explicit = ParamStore::new();
        explicit.insert(param_names::ACCOUNT.into(), Setting::String(account.into()));
        if let Some(host) = host {
            explicit.insert(param_names::HOST.into(), Setting::String(host.into()));
        }

        let resolved =
            resolve_with_paths_for_wrapper(&explicit, &paths, false, Some(Wrapper::DotNet))
                .unwrap();

        assert_eq!(
            resolved.get_string(param_names::ACCOUNT).as_deref(),
            Some(expected_account)
        );
        assert_eq!(
            resolved.get_string(param_names::HOST).as_deref(),
            Some(expected_host)
        );
    }

    #[test]
    fn dotnet_derives_region_free_account_when_only_host_is_set() {
        let temp_dir = TempDir::new().unwrap();
        let paths = make_paths(&temp_dir);

        let mut explicit = ParamStore::new();
        explicit.insert(
            param_names::HOST.into(),
            Setting::String("myaccount.us-east-1.snowflakecomputing.com".into()),
        );

        let resolved =
            resolve_with_paths_for_wrapper(&explicit, &paths, false, Some(Wrapper::DotNet))
                .unwrap();

        assert_eq!(
            resolved.get_string(param_names::ACCOUNT).as_deref(),
            Some("myaccount")
        );
        assert_eq!(
            resolved.get_string(param_names::HOST).as_deref(),
            Some("myaccount.us-east-1.snowflakecomputing.com")
        );
    }

    #[test_case("acct.attacker.com#"; "fragment")]
    #[test_case("acct.attacker.com/x"; "path")]
    #[test_case("acct.attacker.com?x"; "query")]
    #[test_case("acct.attacker.com@x"; "userinfo")]
    fn dotnet_keeps_account_with_url_metacharacters_whole_for_validation(account: &str) {
        use crate::config::connection_config::{ValidationCode, validate_settings};

        let temp_dir = TempDir::new().unwrap();
        let paths = make_paths(&temp_dir);

        let mut explicit = ParamStore::new();
        explicit.insert(param_names::ACCOUNT.into(), Setting::String(account.into()));

        let resolved =
            resolve_with_paths_for_wrapper(&explicit, &paths, false, Some(Wrapper::DotNet))
                .unwrap();

        assert_eq!(
            resolved.get_string(param_names::ACCOUNT).as_deref(),
            Some(account)
        );
        let account_issues: Vec<_> = validate_settings(&resolved)
            .into_iter()
            .filter(|issue| issue.parameter == param_names::ACCOUNT.as_str())
            .collect();
        assert_eq!(account_issues.len(), 1, "{account_issues:?}");
        assert_eq!(account_issues[0].code, ValidationCode::InvalidValue);
    }

    #[test]
    fn non_dotnet_wrappers_keep_region_in_account() {
        let temp_dir = TempDir::new().unwrap();
        let paths = make_paths(&temp_dir);

        let mut explicit = ParamStore::new();
        explicit.insert(
            param_names::ACCOUNT.into(),
            Setting::String("myaccount.us-east-1".into()),
        );

        let resolved =
            resolve_with_paths_for_wrapper(&explicit, &paths, false, Some(Wrapper::Python))
                .unwrap();

        assert_eq!(
            resolved.get_string(param_names::ACCOUNT).as_deref(),
            Some("myaccount.us-east-1")
        );
    }

    #[test]
    fn client_store_temporary_credential_defaults_true() {
        let temp_dir = TempDir::new().unwrap();
        let paths = make_paths(&temp_dir);

        let resolved = resolve_with_paths(&ParamStore::new(), &paths, false).unwrap();
        assert_eq!(
            resolved.get_bool(param_names::CLIENT_STORE_TEMPORARY_CREDENTIAL),
            Some(true)
        );

        let mut explicit = ParamStore::new();
        explicit.insert(
            param_names::CLIENT_STORE_TEMPORARY_CREDENTIAL.into(),
            Setting::Bool(false),
        );
        let resolved = resolve_with_paths(&explicit, &paths, false).unwrap();
        assert_eq!(
            resolved.get_bool(param_names::CLIENT_STORE_TEMPORARY_CREDENTIAL),
            Some(false)
        );
    }
}
