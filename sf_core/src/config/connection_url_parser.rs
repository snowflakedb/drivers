//! Parse [Snowflake connection URLs][dsn] into sf_core connection parameters.
//!
//! Supports `user[:password]@<account>/db/schema`, `.../db`, and
//! `user[:password]@host:port/db/schema?account=<account>` forms, with an
//! optional case-insensitive `snowflake://` prefix. A port-less authority is
//! an account unless it is bracketed IPv6 or contains `.snowflakecomputing.`.
//!
//! As in the Go driver's DSN, use percent escapes in usernames, passwords,
//! database and schema names, and query values. In particular, `+` decodes to a
//! space even inside quoted identifiers; encode a literal plus as `%2B`. Encode
//! `@`, `/`, `?`, and `#` in credentials and `:` in usernames. The first colon
//! in userinfo separates the password; subsequent colons are part of it.
//! Hostnames are literal and cannot contain percent escapes.
//!
//! For registered query keys, nonempty values are decoded and parsed as the
//! registry's value type. The last accepted value wins; semantic validation
//! belongs to the core config builders. Use
//! [`crate::config::resolver::resolve_connection_url`] to layer these settings
//! with the other config sources.
//!
//! The `requestTimeout` query key sets `query_timeout`, the query execution
//! budget in seconds. Zero disables this budget. It leaves the separate
//! `request_timeout` for other operations unchanged.
//!
//! `logQueryText` and `logQueryParameters` both default to `false`.
//! `logQueryText` can write SQL text to INFO query logs. Bound parameter
//! values can appear there only when both options are enabled. Protect these
//! logs as confidential data.
//!
//! [dsn]: https://pkg.go.dev/github.com/snowflakedb/gosnowflake/v2#hdr-Connection_String

use std::borrow::Cow;
use std::collections::HashMap;
use std::fmt;
use std::net::Ipv6Addr;

use chrono::Duration;
use snafu::{Location, Snafu};
use url::Host;

use crate::config::connection_config::is_allowed_account_char;
use crate::config::param_registry::{ParamDef, ParamKey, ValueType, param_names, registry};
use crate::config::settings::Setting;

/// Outcome of [`parse_dsn`]: recognized params plus notes for anything dropped.
#[derive(Clone, PartialEq)]
pub struct ParsedDsn {
    /// Settings keyed by their canonical registry names.
    pub params: HashMap<String, Setting>,
    /// Diagnostics for dropped or overridden settings. Never includes values
    /// or unrecognized input keys.
    pub warnings: Vec<String>,
}

impl fmt::Debug for ParsedDsn {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        struct ParamNames<'a>(&'a HashMap<String, Setting>);

        impl fmt::Debug for ParamNames<'_> {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.debug_map()
                    .entries(self.0.keys().filter_map(|key| {
                        let def = registry().resolve(key)?;
                        let value = if def.sensitive { "****" } else { "<set>" };
                        Some((def.canonical_name, value))
                    }))
                    .finish()
            }
        }

        f.debug_struct("ParsedDsn")
            .field("params", &ParamNames(&self.params))
            .field("warnings", &self.warnings)
            .finish()
    }
}

#[derive(Debug, Snafu, error_trace::ErrorTrace)]
#[snafu(visibility(pub(crate)))]
pub enum DsnError {
    /// The connection string is empty after trimming and prefix removal.
    #[snafu(display("connection string is empty"))]
    Empty {
        #[snafu(implicit)]
        location: Location,
    },
    /// A URL scheme other than `snowflake://` was supplied.
    #[snafu(display("unsupported connection-string scheme; only 'snowflake://' is accepted"))]
    UnsupportedScheme {
        #[snafu(implicit)]
        location: Location,
    },
    /// Neither an account nor a host could be determined.
    #[snafu(display("connection string specifies neither an account nor a host"))]
    MissingAccountAndHost {
        #[snafu(implicit)]
        location: Location,
    },
    /// The `host:port` authority carried an empty, non-digit, or
    /// out-of-range port. The offending value is deliberately excluded so a
    /// mistyped credential (e.g. `user:secret` with no host) can never leak
    /// through the error.
    #[snafu(display(
        "invalid port in connection string; percent-encode any ':', '@', '/', '?' or '#' in the user name or password"
    ))]
    InvalidPort {
        #[snafu(implicit)]
        location: Location,
    },
    /// The account-form authority contains characters outside the literal account syntax.
    #[snafu(display("invalid account authority in connection string"))]
    InvalidAccountAuthority {
        #[snafu(implicit)]
        location: Location,
    },
    /// The connection URL does not yield a valid hostname or bracketed IPv6 literal.
    #[snafu(display("invalid host in connection string"))]
    InvalidHost {
        #[snafu(implicit)]
        location: Location,
    },
    /// The path has a nonempty segment after the database and schema.
    #[snafu(display("invalid connection-string path; expected only a database and schema"))]
    InvalidPath {
        #[snafu(implicit)]
        location: Location,
    },
    /// A reserved delimiter appears to have split the userinfo.
    #[snafu(display(
        "invalid userinfo in connection string; percent-encode '@', '?' and '#' in the user name or password"
    ))]
    UnencodedUserinfoDelimiter {
        #[snafu(implicit)]
        location: Location,
    },
    /// A component failed percent-decoding; `component` names it, so no
    /// credential value is ever included in the error.
    #[snafu(display("failed to decode connection-string {component}"))]
    PercentDecode {
        component: &'static str,
        #[snafu(implicit)]
        location: Location,
    },
}

/// Parse a Snowflake DSN connection string into canonical sf_core params. An
/// optional, case-insensitive `snowflake://` prefix yields identical output.
pub fn parse_dsn(dsn: &str) -> Result<ParsedDsn, DsnError> {
    let stripped = strip_optional_scheme(dsn.trim())?;
    if stripped.is_empty() {
        return EmptySnafu.fail();
    }

    let delimiter = stripped.find(['?', '#']).unwrap_or(stripped.len());
    let (hierarchy, tail) = stripped.split_at(delimiter);
    let (before_fragment, fragment) = tail
        .split_once('#')
        .map_or((tail, None), |(before, fragment)| (before, Some(fragment)));
    let query = before_fragment.strip_prefix('?');

    let (authority, path) = hierarchy
        .split_once('/')
        .map_or((hierarchy, None), |(authority, path)| {
            (authority, Some(path))
        });
    let (userinfo, authority) = authority
        .split_once('@')
        .map_or((None, authority), |(ui, authority)| (Some(ui), authority));
    if authority.contains('@') {
        return UnencodedUserinfoDelimiterSnafu.fail();
    }

    let (host, raw_port) = split_authority(authority)?;
    let port = raw_port
        .filter(|port| !port.is_empty() && port.bytes().all(|b| b.is_ascii_digit()))
        .and_then(|port| port.parse::<u16>().ok());
    let invalid_port = raw_port.is_some() && port.is_none();
    if !tail.is_empty() && path.is_none() && !host.starts_with('[') {
        // A terminator in a would-be query key or fragment can also split a
        // passwordless username. An '@' inside a query value is data.
        let terminator_in_key_or_fragment = fragment.is_some_and(|f| f.contains('@'))
            || query.is_some_and(|q| {
                q.split('&').any(|pair| {
                    pair.split_once('=')
                        .map_or(pair, |(key, _)| key)
                        .contains('@')
                })
            });
        if terminator_in_key_or_fragment
            || (userinfo.is_none() && invalid_port && tail.contains('@'))
        {
            return UnencodedUserinfoDelimiterSnafu.fail();
        }
    }
    if invalid_port {
        return InvalidPortSnafu.fail();
    }

    let mut params = HashMap::new();
    if let Some(ui) = userinfo {
        let (user, password) = ui
            .split_once(':')
            .map_or((ui, None), |(u, pw)| (u, Some(pw)));
        if !user.is_empty() {
            let user = query_unescape("user", user)?.into_owned();
            params.insert(param_names::USER.into(), Setting::String(user));
        }
        if let Some(pw) = password {
            let password = query_unescape("password", pw)?.into_owned();
            params.insert(param_names::PASSWORD.into(), Setting::String(password));
        }
    }

    if let Some(port) = port {
        params.insert(param_names::PORT.into(), Setting::Int(i64::from(port)));
    }
    if !host.is_empty() {
        let key = if port.is_some() || host.starts_with('[') || is_snowflake_host(host) {
            if !host.starts_with('[') && !is_valid_host(host) {
                return InvalidHostSnafu.fail();
            }
            param_names::HOST
        } else {
            if !is_valid_account_authority(host) {
                return InvalidAccountAuthoritySnafu.fail();
            }
            param_names::ACCOUNT
        };
        params.insert(key.into(), Setting::String(host.to_owned()));
    }

    if let Some(path) = path {
        let mut segments = path.split('/');
        for (key, component) in [
            (param_names::DATABASE, "database"),
            (param_names::SCHEMA, "schema"),
        ] {
            if let Some(segment) = segments.next().filter(|s| !s.is_empty()) {
                let value = query_unescape(component, segment)?.into_owned();
                params.insert(key.into(), Setting::String(value));
            }
        }
        if segments.any(|segment| !segment.is_empty()) {
            return InvalidPathSnafu.fail();
        }
    }

    let mut warnings = Vec::new();
    if let Some(query) = query {
        parse_query(query, &mut params, &mut warnings)?;
    }

    if !params.contains_key(param_names::ACCOUNT.as_str())
        && !params.contains_key(param_names::HOST.as_str())
    {
        return MissingAccountAndHostSnafu.fail();
    }

    Ok(ParsedDsn { params, warnings })
}

/// Returns the remainder after a `snowflake://` prefix (case-insensitive), the
/// input unchanged when there is no `scheme://`, or an error for any other
/// scheme. A bare `snowflake:` (no `//`) is left intact as userinfo.
fn strip_optional_scheme(s: &str) -> Result<&str, DsnError> {
    let Some(idx) = s.find("://") else {
        return Ok(s);
    };
    let scheme = &s[..idx];
    let is_scheme = scheme
        .chars()
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic())
        && scheme
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '.' | '-'));
    if !is_scheme {
        // A `://` that follows non-scheme characters (e.g. inside a query
        // value) is not a scheme separator; parse as a schemeless DSN.
        return Ok(s);
    }
    if scheme.eq_ignore_ascii_case("snowflake") {
        Ok(&s[idx + 3..])
    } else {
        UnsupportedSchemeSnafu.fail()
    }
}

/// Splits an authority into host and optional port. A bracketed IPv6 literal
/// keeps its brackets so it can be dropped straight into a URL.
fn split_authority(authority: &str) -> Result<(&str, Option<&str>), DsnError> {
    if !authority.starts_with('[') {
        let (host, port) = authority
            .split_once(':')
            .map_or((authority, None), |(host, port)| (host, Some(port)));
        if host.contains(['[', ']']) {
            return InvalidHostSnafu.fail();
        }
        return Ok((host, port));
    }
    let end = authority
        .find(']')
        .ok_or_else(|| InvalidHostSnafu.build())?;
    if authority[1..end].parse::<Ipv6Addr>().is_err() {
        return InvalidHostSnafu.fail();
    }
    let (host, rest) = authority.split_at(end + 1);
    match rest {
        "" => Ok((host, None)),
        _ => match rest.strip_prefix(':') {
            Some(port) => Ok((host, Some(port))),
            None => InvalidHostSnafu.fail(),
        },
    }
}

const MAX_DNS_NAME_LEN: usize = 253;

fn is_valid_account_authority(account: &str) -> bool {
    // Leave room for the suffix the resolver adds when deriving the hostname.
    account.len() <= MAX_DNS_NAME_LEN - ".snowflakecomputing.com".len()
        && has_valid_dns_labels(account)
}

pub(super) fn is_valid_host(host: &str) -> bool {
    // Host::parse decodes escapes, but account inference uses the literal host.
    if host.contains('%') {
        return false;
    }
    match Host::parse(host) {
        Ok(Host::Ipv4(_) | Host::Ipv6(_)) => true,
        Ok(Host::Domain(domain)) => {
            let domain = domain.strip_suffix('.').unwrap_or(&domain);
            domain.len() <= MAX_DNS_NAME_LEN && has_valid_dns_labels(domain)
        }
        Err(_) => false,
    }
}

fn has_valid_dns_labels(name: &str) -> bool {
    name.split('.').all(|label| {
        (1..=63).contains(&label.len())
            && !label.starts_with('-')
            && !label.ends_with('-')
            && label.chars().all(is_allowed_account_char)
    })
}

/// Matches the reference driver's rule: a port-less authority containing
/// `.snowflakecomputing.` is a host, not an account.
fn is_snowflake_host(host: &str) -> bool {
    const MARKER: &[u8] = b".snowflakecomputing.";
    host.as_bytes()
        .windows(MARKER.len())
        .any(|w| w.eq_ignore_ascii_case(MARKER))
}

/// URL-unescape one component with `QueryUnescape` semantics: `+` → space, then
/// percent-decode.
fn query_unescape<'a>(component: &'static str, s: &'a str) -> Result<Cow<'a, str>, DsnError> {
    // Unlike Go's QueryUnescape, urlencoding leaves broken escapes unchanged.
    if s.as_bytes().split(|&b| b == b'%').skip(1).any(|escape| {
        !matches!(escape, [hi, lo, ..] if hi.is_ascii_hexdigit() && lo.is_ascii_hexdigit())
    }) {
        return PercentDecodeSnafu { component }.fail();
    }

    // FromUtf8Error retains the input bytes, so it must not enter the error chain.
    let redacted = |_| PercentDecodeSnafu { component }.build();
    if s.contains('+') {
        let spaced = s.replace('+', " ");
        return match urlencoding::decode(&spaced).map_err(redacted)? {
            Cow::Borrowed(_) => Ok(Cow::Owned(spaced)),
            Cow::Owned(decoded) => Ok(Cow::Owned(decoded)),
        };
    }

    urlencoding::decode(s).map_err(redacted)
}

/// The boolean token set accepted by the reference DSN parser (`ParseBool`).
fn parse_bool(s: &str) -> Option<bool> {
    match s {
        "1" | "t" | "T" | "TRUE" | "true" | "True" => Some(true),
        "0" | "f" | "F" | "FALSE" | "false" | "False" => Some(false),
        _ => None,
    }
}

fn parse_query(
    query: &str,
    params: &mut HashMap<String, Setting>,
    warnings: &mut Vec<String>,
) -> Result<(), DsnError> {
    let mut from_location = [
        param_names::ACCOUNT,
        param_names::DATABASE,
        param_names::SCHEMA,
    ]
    .map(|key| params.contains_key(key.as_str()).then_some(key.as_str()));

    for pair in query.split('&').filter(|pair| !pair.is_empty()) {
        let Some((key, raw_value)) = pair.split_once('=').filter(|(key, _)| !key.is_empty()) else {
            warnings.push(
                "dropped a malformed connection-string parameter (missing key or '=')".to_owned(),
            );
            continue;
        };
        let Some(def) = registry().resolve_connection_url_option(key) else {
            // An unrecognized raw key can be a misplaced credential.
            let warning = if key == "region" {
                "dropped `region`: for account-form URLs, use `account.region`; for host-form URLs, specify the regional hostname"
            } else {
                "dropped an unsupported connection-string parameter (name omitted)"
            };
            warnings.push(warning.to_owned());
            continue;
        };
        if raw_value.is_empty() {
            warnings.push(format!("ignored empty query parameter `{key}`"));
            continue;
        }
        let decoded = query_unescape("parameter value", raw_value)?;
        let value = match query_setting(def, decoded) {
            Ok(value) => value,
            Err(reason) => {
                warnings.push(format!("dropped `{key}`: {reason}"));
                continue;
            }
        };

        if let Some(previous) = params.get_mut(def.canonical_name) {
            let warning = if let Some(origin) = from_location
                .iter_mut()
                .find(|origin| **origin == Some(def.canonical_name))
            {
                *origin = None;
                format!(
                    "query parameter `{key}` overrides the value from the connection-string path/authority"
                )
            } else {
                format!("query parameter `{key}` is repeated; the last accepted value wins")
            };
            warnings.push(warning);
            *previous = value;
        } else {
            params.insert(def.canonical_name.to_owned(), value);
        }
    }

    Ok(())
}

fn query_setting(def: &ParamDef, value: Cow<'_, str>) -> Result<Setting, &'static str> {
    use param_names as p;
    const INVALID_INT: &str = "value is not a valid integer in range";

    let key = ParamKey::new(def.canonical_name);
    match def.value_type {
        ValueType::String => {
            let mut value = value.into_owned();
            if key == p::CRL_CHECK_MODE {
                // URL mode spellings are case-insensitive; core uses uppercase tokens.
                value.make_ascii_uppercase();
            }
            Ok(Setting::String(value))
        }
        ValueType::Int => {
            let n = value.parse::<i64>().map_err(|_| INVALID_INT)?;
            // CrlConfig uses Duration::seconds, which panics on unrepresentable seconds.
            if n < 0 || (key == p::CRL_HTTP_TIMEOUT && Duration::try_seconds(n).is_none()) {
                return Err(INVALID_INT);
            }
            Ok(Setting::Int(n))
        }
        ValueType::Bool => {
            let invert = matches!(
                key,
                p::CRL_ENABLE_MEMORY_CACHING | p::CRL_ENABLE_DISK_CACHING
            );
            parse_bool(&value)
                .map(|b| Setting::Bool(b ^ invert))
                .ok_or("value is not a valid boolean")
        }
        ValueType::Bytes | ValueType::Double => {
            unreachable!("connection URL query key has no decoder for its registry type")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const STRING_KEYS: &[(&str, ParamKey)] = &[
        ("warehouse", param_names::WAREHOUSE),
        ("role", param_names::ROLE),
        ("protocol", param_names::PROTOCOL),
        ("passcode", param_names::PASSCODE),
        ("token", param_names::TOKEN),
        ("application", param_names::APPLICATION),
        ("privateKey", param_names::PRIVATE_KEY),
        ("oauthClientId", param_names::OAUTH_CLIENT_ID),
        ("oauthClientSecret", param_names::OAUTH_CLIENT_SECRET),
        (
            "oauthAuthorizationUrl",
            param_names::OAUTH_AUTHORIZATION_URL,
        ),
        ("oauthTokenRequestUrl", param_names::OAUTH_TOKEN_REQUEST_URL),
        ("oauthRedirectUri", param_names::OAUTH_REDIRECT_URI),
        ("oauthScope", param_names::OAUTH_SCOPE),
        (
            "workloadIdentityProvider",
            param_names::WORKLOAD_IDENTITY_PROVIDER,
        ),
        (
            "workloadIdentityEntraResource",
            param_names::WORKLOAD_IDENTITY_ENTRA_RESOURCE,
        ),
        (
            "workloadIdentityImpersonationPath",
            param_names::WORKLOAD_IDENTITY_IMPERSONATION_PATH,
        ),
        ("proxyHost", param_names::PROXY_HOST),
        ("proxyUser", param_names::PROXY_USER),
        ("proxyPassword", param_names::PROXY_PASSWORD),
        ("noProxy", param_names::NO_PROXY),
        (
            "connectionDiagnosticsAllowlistFile",
            param_names::CONNECTION_DIAG_ALLOWLIST_PATH,
        ),
        ("authenticator", param_names::AUTHENTICATOR),
    ];

    const INT_KEYS: &[(&str, ParamKey)] = &[
        ("proxyPort", param_names::PROXY_PORT),
        ("loginTimeout", param_names::LOGIN_TIMEOUT),
        ("requestTimeout", param_names::QUERY_TIMEOUT),
        ("crlHttpClientTimeout", param_names::CRL_HTTP_TIMEOUT),
        ("crlDownloadMaxSize", param_names::CRL_MAX_DOWNLOAD_SIZE),
    ];

    /// `(dsn key, canonical key, inverted)`.
    const BOOL_KEYS: &[(&str, ParamKey, bool)] = &[
        (
            "passcodeInPassword",
            param_names::PASSCODE_IN_PASSWORD,
            false,
        ),
        (
            "enableSingleUseRefreshTokens",
            param_names::OAUTH_ENABLE_SINGLE_USE_REFRESH_TOKENS,
            false,
        ),
        (
            "validateDefaultParameters",
            param_names::VALIDATE_DEFAULT_PARAMETERS,
            false,
        ),
        (
            "clientStoreTemporaryCredential",
            param_names::CLIENT_STORE_TEMPORARY_CREDENTIAL,
            false,
        ),
        ("logQueryText", param_names::LOG_QUERY_TEXT, false),
        (
            "logQueryParameters",
            param_names::LOG_QUERY_PARAMETERS,
            false,
        ),
        (
            "disableSamlURLCheck",
            param_names::DISABLE_SAML_URL_CHECK,
            false,
        ),
        (
            "serverSessionKeepAlive",
            param_names::SERVER_SESSION_KEEP_ALIVE,
            false,
        ),
        (
            "crlAllowCertificatesWithoutCrlURL",
            param_names::CRL_ALLOW_CERTIFICATES_WITHOUT_CRL_URL,
            false,
        ),
        (
            "connectionDiagnosticsEnabled",
            param_names::ENABLE_CONNECTION_DIAG,
            false,
        ),
        (
            "singleAuthenticationPrompt",
            param_names::DISABLE_PARALLEL_USER_PROMPT,
            false,
        ),
        (
            "crlInMemoryCacheDisabled",
            param_names::CRL_ENABLE_MEMORY_CACHING,
            true,
        ),
        (
            "crlOnDiskCacheDisabled",
            param_names::CRL_ENABLE_DISK_CACHING,
            true,
        ),
    ];

    fn parse(dsn: &str) -> ParsedDsn {
        parse_dsn(dsn).unwrap()
    }

    fn get_str(p: &ParsedDsn, key: ParamKey) -> Option<&str> {
        match p.params.get(key.as_str()) {
            Some(Setting::String(s)) => Some(s.as_str()),
            _ => None,
        }
    }

    fn get_bool(p: &ParsedDsn, key: ParamKey) -> Option<bool> {
        match p.params.get(key.as_str()) {
            Some(Setting::Bool(b)) => Some(*b),
            _ => None,
        }
    }

    fn get_int(p: &ParsedDsn, key: ParamKey) -> Option<i64> {
        match p.params.get(key.as_str()) {
            Some(Setting::Int(i)) => Some(*i),
            _ => None,
        }
    }

    /// `acct` plus exactly one `key = value` entry.
    fn account_and(key: ParamKey, value: Setting) -> HashMap<String, Setting> {
        HashMap::from([
            (param_names::ACCOUNT.into(), Setting::String("acct".into())),
            (key.into(), value),
        ])
    }

    fn assert_no_leak(haystack: &str, secrets: &[&str]) {
        for secret in secrets {
            assert!(
                !haystack.contains(secret),
                "{secret:?} leaked into {haystack:?}"
            );
        }
    }

    #[test]
    fn form1_full_account_db_schema_query() {
        let p =
            parse("jsmith:mypassword@my_organization-my_account/mydb/testschema?warehouse=mywh");
        assert_eq!(get_str(&p, param_names::USER), Some("jsmith"));
        assert_eq!(get_str(&p, param_names::PASSWORD), Some("mypassword"));
        assert_eq!(
            get_str(&p, param_names::ACCOUNT),
            Some("my_organization-my_account")
        );
        assert_eq!(get_str(&p, param_names::DATABASE), Some("mydb"));
        assert_eq!(get_str(&p, param_names::SCHEMA), Some("testschema"));
        assert_eq!(get_str(&p, param_names::WAREHOUSE), Some("mywh"));
        assert!(p.warnings.is_empty(), "warnings: {:?}", p.warnings);
    }

    #[test]
    fn form2_account_db_only() {
        let p = parse("user:pw@acct/db");
        assert_eq!(get_str(&p, param_names::ACCOUNT), Some("acct"));
        assert_eq!(get_str(&p, param_names::DATABASE), Some("db"));
        assert_eq!(p.params.get(param_names::SCHEMA.as_str()), None);
    }

    #[test]
    fn form3_host_port_with_account_query() {
        let p = parse("user:pass@myaccount.snowflakecomputing.com:443/db/schema?account=acme");
        assert_eq!(
            get_str(&p, param_names::HOST),
            Some("myaccount.snowflakecomputing.com")
        );
        assert_eq!(get_int(&p, param_names::PORT), Some(443));
        assert_eq!(get_str(&p, param_names::ACCOUNT), Some("acme"));
        assert_eq!(get_str(&p, param_names::DATABASE), Some("db"));
        assert_eq!(get_str(&p, param_names::SCHEMA), Some("schema"));
    }

    #[test]
    fn optional_prefix_parity_and_case_insensitivity() {
        let bare = parse("user:pw@acct/db/sc?warehouse=wh");
        for prefixed in [
            "snowflake://user:pw@acct/db/sc?warehouse=wh",
            "SNOWFLAKE://user:pw@acct/db/sc?warehouse=wh",
            "Snowflake://user:pw@acct/db/sc?warehouse=wh",
        ] {
            let p = parse(prefixed);
            assert_eq!(p.params, bare.params, "params differ for {prefixed:?}");
            assert_eq!(
                p.warnings, bare.warnings,
                "warnings differ for {prefixed:?}"
            );
        }
    }

    #[test]
    fn bare_snowflake_colon_is_userinfo_not_scheme() {
        let p = parse("snowflake:pw@acct");
        assert_eq!(get_str(&p, param_names::USER), Some("snowflake"));
        assert_eq!(get_str(&p, param_names::PASSWORD), Some("pw"));
        assert_eq!(get_str(&p, param_names::ACCOUNT), Some("acct"));
    }

    #[test]
    fn other_scheme_is_rejected_without_echoing_it() {
        let err = parse_dsn("PrivateIdentifier://user@acct/db").unwrap_err();
        assert!(matches!(err, DsnError::UnsupportedScheme { .. }));
        assert_no_leak(&format!("{err} {err:?}"), &["PrivateIdentifier"]);
    }

    #[test]
    fn plus_decodes_to_space_unless_percent_encoded() {
        let p = parse("%22a%2Bb+c%22:p%2B+w@acct/%22d%2Be+f%22?role=%22g%2Bh+i%22");
        assert_eq!(get_str(&p, param_names::USER), Some("\"a+b c\""));
        assert_eq!(get_str(&p, param_names::PASSWORD), Some("p+ w"));
        assert_eq!(get_str(&p, param_names::DATABASE), Some("\"d+e f\""));
        assert_eq!(get_str(&p, param_names::ROLE), Some("\"g+h i\""));
    }

    #[test]
    fn userinfo_shapes() {
        let p = parse("user:@acct");
        assert_eq!(get_str(&p, param_names::USER), Some("user"));
        assert_eq!(get_str(&p, param_names::PASSWORD), Some(""));

        // Only the first ':' separates user from password.
        let p = parse("user:pa:ss@acct");
        assert_eq!(get_str(&p, param_names::USER), Some("user"));
        assert_eq!(get_str(&p, param_names::PASSWORD), Some("pa:ss"));

        let p = parse("user:p%40s%2Fs%3F%23@acct/db");
        assert_eq!(get_str(&p, param_names::PASSWORD), Some("p@s/s?#"));
        assert_eq!(get_str(&p, param_names::ACCOUNT), Some("acct"));
        assert_eq!(get_str(&p, param_names::DATABASE), Some("db"));

        let p = parse("user@acct");
        assert_eq!(get_str(&p, param_names::USER), Some("user"));
        assert_eq!(p.params.get(param_names::PASSWORD.as_str()), None);

        let p = parse(":pw@acct");
        assert_eq!(p.params.get(param_names::USER.as_str()), None);
        assert_eq!(get_str(&p, param_names::PASSWORD), Some("pw"));

        let p = parse("@acct");
        assert_eq!(p.params.len(), 1);
        assert_eq!(get_str(&p, param_names::ACCOUNT), Some("acct"));
    }

    #[test]
    fn reserved_userinfo_delimiters_error_without_leaking() {
        for dsn in [
            "u:S3C#R3T@acct",
            "u:S3C?R3T@acct",
            "u:S3C?R3T@acct/db?warehouse=wh",
            "u:S3C#R3T@acct/db?warehouse=wh",
            "u:S3C?k=R3T@acct",
            "u:S3C#k=R3T@acct",
            "u:443?R3T@acct",
            "u:p@S3C?R3T@acct",
            "u:p@S3C#R3T@acct",
            "S3C?R3T:pw@acct/db",
            "S3C#R3T:pw@acct/db",
            "S3C?R3T@acct/db",
            "S3C?part&R3T@acct/db",
            "S3C?part#R3T@acct/db",
            "u:443?warehouse=wh&R3T@acct/db",
            "u:443?warehouse=wh#R3T@acct/db",
            "S3C#R3T@acct/db",
            "u:S3C@R3T@acct",
        ] {
            let err = parse_dsn(dsn).unwrap_err();
            assert!(
                matches!(err, DsnError::UnencodedUserinfoDelimiter { .. }),
                "{dsn:?}: {err:?}"
            );
            assert_no_leak(&format!("{err} {err:?}"), &["S3C", "R3T", "443"]);
        }
    }

    #[test]
    fn at_sign_in_path_is_not_userinfo() {
        let p = parse("user:pw@acct/my@db/schema@name");
        assert_eq!(get_str(&p, param_names::USER), Some("user"));
        assert_eq!(get_str(&p, param_names::PASSWORD), Some("pw"));
        assert_eq!(get_str(&p, param_names::ACCOUNT), Some("acct"));
        assert_eq!(get_str(&p, param_names::DATABASE), Some("my@db"));
        assert_eq!(get_str(&p, param_names::SCHEMA), Some("schema@name"));

        let p = parse("acct/my@db/schema");
        assert_eq!(get_str(&p, param_names::USER), None);
        assert_eq!(get_str(&p, param_names::ACCOUNT), Some("acct"));
        assert_eq!(get_str(&p, param_names::DATABASE), Some("my@db"));
    }

    #[test]
    fn path_rejects_an_extra_nonempty_segment_without_echoing_it() {
        for dsn in [
            "u:pw@acct/db/schema/PrivateSegment",
            "u:pw@acct/db/schema//PrivateSegment",
        ] {
            let err = parse_dsn(dsn).unwrap_err();
            assert!(matches!(err, DsnError::InvalidPath { .. }));
            assert_no_leak(&format!("{err} {err:?}"), &["PrivateSegment"]);
        }

        let p = parse("u:pw@acct/db%2Fname/schema%2Fname/");
        assert_eq!(get_str(&p, param_names::DATABASE), Some("db/name"));
        assert_eq!(get_str(&p, param_names::SCHEMA), Some("schema/name"));
    }

    #[test]
    fn at_sign_in_query_value_is_not_userinfo() {
        let p = parse("u:pw@acct?proxyUser=a@b&oauthRedirectUri=https://a@id.snowflake.com/cb");
        assert_eq!(get_str(&p, param_names::USER), Some("u"));
        assert_eq!(get_str(&p, param_names::ACCOUNT), Some("acct"));
        assert_eq!(get_str(&p, param_names::PROXY_USER), Some("a@b"));
        assert_eq!(
            get_str(&p, param_names::OAUTH_REDIRECT_URI),
            Some("https://a@id.snowflake.com/cb")
        );
        assert!(p.warnings.is_empty(), "warnings: {:?}", p.warnings);

        let p = parse("host.snowflake.com:443?proxyUser=a@b");
        assert_eq!(get_str(&p, param_names::HOST), Some("host.snowflake.com"));
        assert_eq!(get_str(&p, param_names::PROXY_USER), Some("a@b"));
    }

    #[test]
    fn dotted_account_authority_is_verbatim_not_truncated() {
        let p = parse("u:pw@my_acct.us-east-1/db");
        assert_eq!(get_str(&p, param_names::ACCOUNT), Some("my_acct.us-east-1"));
        assert_eq!(p.params.get(param_names::HOST.as_str()), None);
    }

    #[test]
    fn rejects_malformed_literal_account_authorities() {
        let oversized_label = "a".repeat(64);
        let oversized_hostname = [
            "a".repeat(63),
            "b".repeat(63),
            "c".repeat(63),
            "d".repeat(39),
        ]
        .join(".");
        for (authority, query) in [
            ("private account", ""),
            ("private account", "?account=valid"),
            ("private%2Daccount", "?account=valid"),
            ("private..us-east-1", ""),
            ("private..us-east-1", "?account=valid"),
            ("private.", ""),
            ("private.", "?account=valid"),
            ("-private", ""),
            ("private-.us-east-1", "?account=valid"),
            (oversized_label.as_str(), "?account=valid"),
            (oversized_hostname.as_str(), "?account=valid"),
        ] {
            let err = parse_dsn(&format!("u:pw@{authority}/db{query}")).unwrap_err();
            assert_eq!(
                err.to_string(),
                "invalid account authority in connection string"
            );
            assert_no_leak(&format!("{err} {err:?}"), &[authority]);
        }
    }

    #[test]
    fn host_only_authority() {
        for host in [
            "myacct.snowflakecomputing.com",
            "MyAcct.us-east-1.SNOWFLAKECOMPUTING.COM",
            "My_Account.snowflakecomputing.com",
            "myacct.snowflakecomputing.cn",
        ] {
            let bare = parse(host);
            assert_eq!(get_str(&bare, param_names::HOST), Some(host));
            assert_eq!(get_str(&bare, param_names::ACCOUNT), None);

            let p = parse(&format!("u:pw@{host}/db"));
            assert_eq!(get_str(&p, param_names::HOST), Some(host));
            assert_eq!(p.params.get(param_names::ACCOUNT.as_str()), None);
            assert_eq!(p.params.get(param_names::PORT.as_str()), None);
            assert_eq!(get_str(&p, param_names::DATABASE), Some("db"));
        }
    }

    #[test]
    fn ipv6_authority() {
        let p = parse("u:pw@[::1]:443/db?account=acct");
        assert_eq!(get_str(&p, param_names::HOST), Some("[::1]"));
        assert_eq!(get_int(&p, param_names::PORT), Some(443));
        assert_eq!(get_str(&p, param_names::ACCOUNT), Some("acct"));

        let p = parse("u:pw@[::1]/db");
        assert_eq!(get_str(&p, param_names::HOST), Some("[::1]"));
        assert_eq!(p.params.get(param_names::PORT.as_str()), None);
        assert_eq!(p.params.get(param_names::ACCOUNT.as_str()), None);

        for dsn in ["u:pw@[::1/db", "u:pw@[::1]x/db", "u:pw@[not-ip]:443/db"] {
            assert!(
                matches!(parse_dsn(dsn), Err(DsnError::InvalidHost { .. })),
                "{dsn:?}"
            );
        }
        assert!(matches!(
            parse_dsn("u:pw@[::1]:/db"),
            Err(DsnError::InvalidPort { .. })
        ));
    }

    #[test]
    fn empty_host_or_port() {
        // Empty host with a port: only the port is taken; the account must come
        // from the query.
        let p = parse("u:pw@:443/db?account=acct");
        assert_eq!(p.params.get(param_names::HOST.as_str()), None);
        assert_eq!(get_int(&p, param_names::PORT), Some(443));
        assert_eq!(get_str(&p, param_names::ACCOUNT), Some("acct"));
        assert!(matches!(
            parse_dsn("u:pw@:443/db"),
            Err(DsnError::MissingAccountAndHost { .. })
        ));

        assert!(matches!(
            parse_dsn("u:pw@host:/db"),
            Err(DsnError::InvalidPort { .. })
        ));
    }

    #[test]
    fn no_userinfo_account_from_query() {
        let p = parse("host:8080/db/sc?account=acme");
        assert_eq!(get_str(&p, param_names::HOST), Some("host"));
        assert_eq!(get_int(&p, param_names::PORT), Some(8080));
        assert_eq!(get_str(&p, param_names::ACCOUNT), Some("acme"));
    }

    #[test]
    fn invalid_ports_error() {
        for dsn in [
            "u:pw@host:notaport/db",
            "u:pw@host:70000/db",
            "u:pw@host:-1/db",
            "u:pw@host.snowflake.com:+443/db?account=acct",
            "u:pw@[::1]:+443/db?account=acct",
        ] {
            assert!(
                matches!(parse_dsn(dsn), Err(DsnError::InvalidPort { .. })),
                "{dsn:?}"
            );
        }
    }

    #[test]
    fn rejects_invalid_unbracketed_hosts_even_with_a_query_account() {
        for host in [
            "PrivateHost]",
            "Private Host.snowflake.com",
            "PrivateHost\\other",
            "PrivateHost..snowflake.com",
        ] {
            let err = parse_dsn(&format!("u:pw@{host}:443/db?account=acct")).unwrap_err();
            assert!(matches!(err, DsnError::InvalidHost { .. }));
            assert_no_leak(&format!("{err} {err:?}"), &[host]);
        }
    }

    #[test]
    fn rejects_percent_encoded_host_authorities_without_leaking() {
        for authority in [
            "PrivateHost%2Daccount.snowflakecomputing.com",
            "PrivateHost%5faccount.snowflake.com:443",
        ] {
            let dsn = format!("u:PrivatePassword@{authority}/db?account=acct");
            let err = parse_dsn(&dsn).unwrap_err();
            assert!(matches!(err, DsnError::InvalidHost { .. }));
            assert_no_leak(
                &format!("{err} {err:?}"),
                &["PrivateHost", "PrivatePassword"],
            );
        }
    }

    #[test]
    fn malformed_credential_like_port_is_redacted() {
        let err = parse_dsn("user:secret").unwrap_err();
        assert!(matches!(err, DsnError::InvalidPort { .. }));
        assert_no_leak(&err.to_string(), &["secret"]);
    }

    #[test]
    fn percent_decode_errors_never_retain_credential_bytes() {
        for dsn in [
            "u:FirstSecret%FFSecondSecret@acct",
            "acct?token=FirstSecret+%FFSecondSecret",
        ] {
            let err = parse_dsn(dsn).unwrap_err();
            assert!(matches!(err, DsnError::PercentDecode { .. }));
            assert!(std::error::Error::source(&err).is_none());
            assert_no_leak(&format!("{err} {err:?}"), &["FirstSecret", "SecondSecret"]);
        }
    }

    #[test]
    fn malformed_percent_escapes_are_rejected_without_echoing_input() {
        for (dsn, expected_component) in [
            ("u:FirstSecret%@acct", "password"),
            ("u:FirstSecret%2@acct", "password"),
            ("u:FirstSecret%ZZ@acct", "password"),
            ("acct/FirstSecret+%ZZ/schema", "database"),
            ("acct?role=first&role=FirstSecret%Z2", "parameter value"),
        ] {
            let err = parse_dsn(dsn).unwrap_err();
            assert!(
                matches!(err, DsnError::PercentDecode { component, .. } if component == expected_component)
            );
            assert!(std::error::Error::source(&err).is_none());
            assert_no_leak(&format!("{err} {err:?}"), &["FirstSecret"]);
        }
    }

    #[test]
    fn parsed_debug_omits_credentials_and_other_user_values() {
        let p = parse(concat!(
            "privateUser:pwSecret@privateAccount/privateDb?token=tokenSecret&",
            "privateKey=keySecret&oauthClientSecret=oauthSecret&",
            "proxyPassword=proxySecret&passcode=passcodeSecret"
        ));
        let debug = format!("{p:?}");
        for key in [
            param_names::PASSWORD,
            param_names::TOKEN,
            param_names::PRIVATE_KEY,
            param_names::OAUTH_CLIENT_SECRET,
            param_names::PROXY_PASSWORD,
            param_names::PASSCODE,
        ] {
            assert!(debug.contains(&format!("\"{key}\": \"****\"")), "{debug}");
        }
        assert_no_leak(
            &debug,
            &[
                "privateUser",
                "privateAccount",
                "privateDb",
                "pwSecret",
                "tokenSecret",
                "keySecret",
                "oauthSecret",
                "proxySecret",
                "passcodeSecret",
            ],
        );
    }

    #[test]
    fn every_string_mapping() {
        for (i, (dsn_key, key)) in STRING_KEYS.iter().enumerate() {
            let value = format!("value-{i}");
            let p = parse(&format!("acct?{dsn_key}={value}"));
            assert_eq!(
                p.params,
                account_and(*key, Setting::String(value)),
                "{dsn_key}"
            );
            assert!(p.warnings.is_empty(), "{dsn_key}: {:?}", p.warnings);
        }
    }

    #[test]
    fn last_type_correct_value_wins_before_core_validation() {
        use crate::config::connection_config::{ConnectionConfig, ValidationCode};
        use crate::config::path_resolver::ConfigPaths;
        use crate::config::resolver::resolve_connection_url;
        use crate::config::{ConfigError, ParamStore};
        use crate::crl::config::DEFAULT_CRL_DOWNLOAD_MAX_SIZE_BYTES;
        use crate::tls::client_spec::ProxySpec;
        use crate::tls::error::TlsError;
        use param_names as p;

        let paths = ConfigPaths {
            connections_file: None,
            config_file: None,
        };
        let explicit = ParamStore::new();
        for (alias, key, first, last, context) in [
            ("account", p::ACCOUNT, "org-acct", "bad/name", ""),
            ("protocol", p::PROTOCOL, "https", "ftp", ""),
            (
                "workloadIdentityProvider",
                p::WORKLOAD_IDENTITY_PROVIDER,
                "gcp",
                "not-a-provider",
                "&authenticator=workload_identity",
            ),
            (
                "authenticator",
                p::AUTHENTICATOR,
                "externalbrowser",
                "https://id.snowflake.com:99999",
                "",
            ),
            (
                "authenticator",
                p::AUTHENTICATOR,
                "externalbrowser",
                "tokenaccessor",
                "",
            ),
            (
                "oauthAuthorizationUrl",
                p::OAUTH_AUTHORIZATION_URL,
                "https://id.snowflake.com/authorize",
                "relative",
                "&authenticator=oauth_authorization_code",
            ),
            (
                "oauthTokenRequestUrl",
                p::OAUTH_TOKEN_REQUEST_URL,
                "https://id.snowflake.com/token",
                "relative",
                "&authenticator=oauth_authorization_code",
            ),
            (
                "oauthRedirectUri",
                p::OAUTH_REDIRECT_URI,
                "https://id.snowflake.com/callback",
                "relative",
                "&authenticator=oauth_authorization_code",
            ),
            (
                "certRevocationCheckMode",
                p::CRL_CHECK_MODE,
                "disabled",
                "STRICT",
                "",
            ),
            (
                "crlDownloadMaxSize",
                p::CRL_MAX_DOWNLOAD_SIZE,
                "1048576",
                "0",
                "",
            ),
            (
                "proxyPort",
                p::PROXY_PORT,
                "8080",
                "70000",
                "&proxyHost=proxy.snowflake.com",
            ),
        ] {
            let dsn = format!(
                "u:p@host.snowflake.com:443?{alias}={first}&{alias}={}{context}",
                urlencoding::encode(last)
            );
            let (resolved, warnings) = resolve_connection_url(&dsn, &explicit, &paths).unwrap();
            let expected = match key {
                p::CRL_MAX_DOWNLOAD_SIZE => Setting::Int(0),
                p::PROXY_PORT => Setting::Int(70_000),
                _ => Setting::String(last.to_owned()),
            };
            assert_eq!(resolved.get(key), Some(&expected), "{alias}");
            assert_eq!(
                warnings,
                [format!(
                    "query parameter `{alias}` is repeated; the last accepted value wins"
                )]
            );

            match key {
                p::CRL_MAX_DOWNLOAD_SIZE => {
                    let config = ConnectionConfig::build(&resolved).unwrap();
                    assert_eq!(
                        config.tls.crl_config.max_download_size,
                        DEFAULT_CRL_DOWNLOAD_MAX_SIZE_BYTES
                    );
                }
                p::PROXY_PORT => {
                    let config = ConnectionConfig::build(&resolved).unwrap();
                    let proxy = ProxySpec::resolve(Some(&config.proxy), &|_| None);
                    assert!(matches!(
                        proxy.apply(reqwest::Client::builder()),
                        Err(TlsError::ProxyBuild { .. })
                    ));
                }
                _ => {
                    let Err(ConfigError::Validation { issues, .. }) =
                        ConnectionConfig::build(&resolved)
                    else {
                        panic!("expected core validation to reject {alias}");
                    };
                    assert!(
                        issues.iter().any(|issue| {
                            issue.parameter == key.as_str()
                                && issue.code == ValidationCode::InvalidValue
                        }),
                        "expected an invalid value issue for {alias}"
                    );
                }
            }
        }
    }

    #[test]
    fn every_integer_mapping() {
        for (i, (dsn_key, key)) in INT_KEYS.iter().enumerate() {
            let value = 1000 + i as i64;
            let p = parse(&format!("acct?{dsn_key}={value}"));
            assert_eq!(
                p.params,
                account_and(*key, Setting::Int(value)),
                "{dsn_key}"
            );
            assert!(p.warnings.is_empty(), "{dsn_key}: {:?}", p.warnings);
        }
    }

    #[test]
    fn invalid_integers_are_dropped_without_leaking() {
        for (dsn_key, value) in [
            ("proxyPort", "S3CRET"),
            ("proxyPort", "9223372036854775808"),
            ("proxyPort", "-1"),
            ("loginTimeout", "S3CRET"),
            ("loginTimeout", "1.5"),
            ("loginTimeout", "-1"),
            ("requestTimeout", "-1"),
            ("crlHttpClientTimeout", "-1"),
            ("crlDownloadMaxSize", "-1"),
        ] {
            let p = parse(&format!("acct?{dsn_key}={value}"));
            assert_eq!(p.params.len(), 1, "{dsn_key}={value}: {:?}", p.params);
            assert_eq!(
                p.warnings,
                [format!(
                    "dropped `{dsn_key}`: value is not a valid integer in range"
                )]
            );
        }
    }

    #[test]
    fn out_of_range_crl_http_timeout_does_not_replace_valid_timeout() {
        let max_seconds = Duration::MAX.num_seconds();
        let p = parse(&format!(
            "acct?crlHttpClientTimeout={max_seconds}&crlHttpClientTimeout={}",
            max_seconds + 1
        ));
        assert_eq!(
            get_int(&p, param_names::CRL_HTTP_TIMEOUT),
            Some(max_seconds)
        );
        assert_eq!(
            p.warnings,
            ["dropped `crlHttpClientTimeout`: value is not a valid integer in range"]
        );
        let crl = crate::crl::config::CrlConfig::from_settings(&p.params).unwrap();
        assert_eq!(crl.http_timeout, Duration::seconds(max_seconds));
    }

    #[test]
    fn zero_query_timeout_is_preserved() {
        let p = parse("acct?requestTimeout=0");
        assert_eq!(get_int(&p, param_names::QUERY_TIMEOUT), Some(0));
        assert!(p.warnings.is_empty(), "{:?}", p.warnings);
    }

    #[test]
    fn every_boolean_mapping_both_polarities() {
        for (dsn_key, key, inverted) in BOOL_KEYS {
            for input in [true, false] {
                let p = parse(&format!("acct?{dsn_key}={input}"));
                assert_eq!(
                    p.params,
                    account_and(*key, Setting::Bool(input ^ inverted)),
                    "{dsn_key}={input}"
                );
                assert!(p.warnings.is_empty(), "{dsn_key}: {:?}", p.warnings);
            }
        }
    }

    #[test]
    fn boolean_tokens() {
        for (token, expected) in [
            ("1", true),
            ("t", true),
            ("T", true),
            ("TRUE", true),
            ("true", true),
            ("True", true),
            ("0", false),
            ("f", false),
            ("F", false),
            ("FALSE", false),
            ("false", false),
            ("False", false),
        ] {
            let p = parse(&format!("acct?logQueryText={token}"));
            assert_eq!(
                get_bool(&p, param_names::LOG_QUERY_TEXT),
                Some(expected),
                "{token:?}"
            );
        }
    }

    #[test]
    fn invalid_boolean_is_dropped_without_leaking() {
        for token in ["S3CRET", "yes", "TrUe"] {
            let p = parse(&format!("acct?crlInMemoryCacheDisabled={token}"));
            assert_eq!(p.params.len(), 1, "{token:?}: {:?}", p.params);
            assert_eq!(
                p.warnings,
                ["dropped `crlInMemoryCacheDisabled`: value is not a valid boolean"]
            );
        }
    }

    #[test]
    fn query_account_database_schema_mappings() {
        let p = parse("host:443?account=a&database=d&schema=s");
        assert_eq!(get_str(&p, param_names::ACCOUNT), Some("a"));
        assert_eq!(get_str(&p, param_names::DATABASE), Some("d"));
        assert_eq!(get_str(&p, param_names::SCHEMA), Some("s"));
        assert!(p.warnings.is_empty(), "warnings: {:?}", p.warnings);
    }

    #[test]
    fn cert_revocation_check_mode() {
        for (input, expected) in [
            ("disabled", "DISABLED"),
            ("Advisory", "ADVISORY"),
            ("ENABLED", "ENABLED"),
        ] {
            let p = parse(&format!("acct?certRevocationCheckMode={input}"));
            assert_eq!(get_str(&p, param_names::CRL_CHECK_MODE), Some(expected));
        }
    }

    #[test]
    fn removed_console_login_option_is_dropped() {
        for value in ["true", "false"] {
            let p = parse(&format!("acct?disableConsoleLogin={value}"));
            assert_eq!(p.params.len(), 1);
            assert_eq!(get_str(&p, param_names::ACCOUNT), Some("acct"));
            assert_eq!(
                p.warnings,
                ["dropped an unsupported connection-string parameter (name omitted)"]
            );
        }
    }

    #[test]
    fn unsupported_keys_dropped_with_warnings() {
        let p = parse(
            "u:pw@acct?disableOCSPChecks=true&ocspFailOpen=false&region=eu-central-1&tracing=x&FooBar=baz",
        );
        for key in [
            "disableOCSPChecks",
            "ocspFailOpen",
            "region",
            "tracing",
            "FooBar",
        ] {
            assert_eq!(p.params.get(key), None, "{key} must not be emitted");
        }
        assert_eq!(p.warnings.len(), 5, "warnings: {:?}", p.warnings);
        assert_eq!(get_str(&p, param_names::ACCOUNT), Some("acct"));
        let region_warning = "dropped `region`: for account-form URLs, use `account.region`; for host-form URLs, specify the regional hostname";
        assert!(p.warnings.iter().any(|warning| warning == region_warning));

        let host = parse("u:pw@host.snowflake.com:443?account=acct&region=eu-central-1");
        assert_eq!(host.warnings, [region_warning]);
    }

    #[test]
    fn query_override_of_path_warns_once() {
        let p = parse("acct/db1/sch1?database=db2");
        assert_eq!(get_str(&p, param_names::DATABASE), Some("db2"));
        assert_eq!(
            p.warnings,
            [
                "query parameter `database` overrides the value from the connection-string path/authority"
            ]
        );

        let p = parse("acct?account=other");
        assert_eq!(get_str(&p, param_names::ACCOUNT), Some("other"));
        assert_eq!(
            p.warnings,
            [
                "query parameter `account` overrides the value from the connection-string path/authority"
            ]
        );
    }

    #[test]
    fn repeated_query_key_is_not_reported_as_path_override() {
        let p = parse("acct?database=a&database=b&schema=x&schema=y");
        assert_eq!(get_str(&p, param_names::DATABASE), Some("b"));
        assert_eq!(get_str(&p, param_names::SCHEMA), Some("y"));
        assert_eq!(
            p.warnings,
            [
                "query parameter `database` is repeated; the last accepted value wins",
                "query parameter `schema` is repeated; the last accepted value wins",
            ]
        );

        let p = parse("acct/db0?database=a&database=b");
        assert_eq!(get_str(&p, param_names::DATABASE), Some("b"));
        assert_eq!(
            p.warnings,
            [
                "query parameter `database` overrides the value from the connection-string path/authority",
                "query parameter `database` is repeated; the last accepted value wins",
            ]
        );

        let p = parse("host:443?account=a&account=b");
        assert_eq!(get_str(&p, param_names::ACCOUNT), Some("b"));
        assert_eq!(
            p.warnings,
            ["query parameter `account` is repeated; the last accepted value wins"]
        );
    }

    #[test]
    fn repeated_values_work_the_same_for_strings_booleans_and_integers() {
        let p = parse(concat!(
            "acct?warehouse=first&warehouse=second&warehouse=&",
            "logQueryText=false&logQueryText=true&loginTimeout=5&loginTimeout=7&loginTimeout=-1"
        ));
        assert_eq!(get_str(&p, param_names::WAREHOUSE), Some("second"));
        assert_eq!(get_bool(&p, param_names::LOG_QUERY_TEXT), Some(true));
        assert_eq!(get_int(&p, param_names::LOGIN_TIMEOUT), Some(7));
        assert_eq!(
            p.warnings,
            [
                "query parameter `warehouse` is repeated; the last accepted value wins",
                "ignored empty query parameter `warehouse`",
                "query parameter `logQueryText` is repeated; the last accepted value wins",
                "query parameter `loginTimeout` is repeated; the last accepted value wins",
                "dropped `loginTimeout`: value is not a valid integer in range",
            ]
        );
    }

    #[test]
    fn empty_values_do_not_set_any_option_type() {
        let p = parse("acct?warehouse=&role=&logQueryText=&crlDownloadMaxSize=");
        for key in [
            param_names::WAREHOUSE,
            param_names::ROLE,
            param_names::LOG_QUERY_TEXT,
            param_names::CRL_MAX_DOWNLOAD_SIZE,
        ] {
            assert_eq!(p.params.get(key.as_str()), None);
        }
        assert_eq!(
            p.warnings,
            [
                "ignored empty query parameter `warehouse`",
                "ignored empty query parameter `role`",
                "ignored empty query parameter `logQueryText`",
                "ignored empty query parameter `crlDownloadMaxSize`",
            ]
        );
    }

    #[test]
    fn empty_account_query_does_not_satisfy_requirement() {
        assert!(matches!(
            parse_dsn("u:pw@?account="),
            Err(DsnError::MissingAccountAndHost { .. })
        ));
    }

    #[test]
    fn empty_account_override_does_not_clobber() {
        let p = parse("acct/db?account=");
        assert_eq!(get_str(&p, param_names::ACCOUNT), Some("acct"));
        assert_eq!(p.warnings, ["ignored empty query parameter `account`"]);
    }

    #[test]
    fn empty_query_and_empty_pairs_are_silent() {
        for dsn in ["acct?", "acct?&&", "acct?&warehouse=wh&"] {
            let p = parse(dsn);
            assert!(p.warnings.is_empty(), "{dsn:?}: {:?}", p.warnings);
        }
        assert_eq!(parse("acct?").params.len(), 1);
        assert_eq!(
            get_str(&parse("acct?&warehouse=wh&"), param_names::WAREHOUSE),
            Some("wh")
        );
    }

    #[test]
    fn value_keeps_everything_after_first_equals() {
        let p = parse("acct?warehouse=a=b=c&role=a%3Db%3Dc");
        assert_eq!(get_str(&p, param_names::WAREHOUSE), Some("a=b=c"));
        assert_eq!(get_str(&p, param_names::ROLE), Some("a=b=c"));
    }

    #[test]
    fn malformed_pairs_are_dropped_without_leaking() {
        for dsn in ["u:pw@acct?SuperSecretToken", "u:pw@acct?=SuperSecretToken"] {
            let p = parse(dsn);
            assert_eq!(p.params.len(), 3, "{dsn:?}: {:?}", p.params);
            assert_eq!(p.warnings.len(), 1, "{dsn:?}: {:?}", p.warnings);
            assert!(p.warnings[0].contains("malformed"), "{:?}", p.warnings);
            assert_no_leak(&p.warnings[0], &["SuperSecretToken"]);
        }
    }

    #[test]
    fn query_keys_are_exact_and_unknown_names_are_redacted() {
        let p = parse("acct?ware%68ouse=wh&Warehouse=wh&oauth_client_secret=secret&PrivateInput=x");
        assert_eq!(get_str(&p, param_names::WAREHOUSE), None);
        assert_eq!(get_str(&p, param_names::OAUTH_CLIENT_SECRET), None);
        assert_eq!(
            p.warnings,
            ["dropped an unsupported connection-string parameter (name omitted)"; 4]
        );
    }

    #[test]
    fn empty_and_prefix_only_and_missing_account() {
        assert!(matches!(parse_dsn(""), Err(DsnError::Empty { .. })));
        assert!(matches!(parse_dsn("   "), Err(DsnError::Empty { .. })));
        assert!(matches!(
            parse_dsn("snowflake://"),
            Err(DsnError::Empty { .. })
        ));
        assert!(matches!(
            parse_dsn("user:pw@/db"),
            Err(DsnError::MissingAccountAndHost { .. })
        ));
    }

    #[test]
    fn trailing_fragment_is_stripped() {
        let p = parse("u:pw@acct/db?warehouse=wh#frag");
        assert_eq!(get_str(&p, param_names::WAREHOUSE), Some("wh"));
        assert_eq!(get_str(&p, param_names::DATABASE), Some("db"));
    }
}
