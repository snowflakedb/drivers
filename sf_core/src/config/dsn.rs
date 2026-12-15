//! Parse a Snowflake DSN connection string into sf_core connection parameters.
//!
//! Supports `user[:password]@<account>/db/schema`, `.../db`, and
//! `user[:password]@host:port/db/schema?account=<account>` forms, with an
//! optional case-insensitive `snowflake://` prefix. An authority without a
//! port is an account, unless it is a bracketed IPv6 literal or contains
//! `.snowflakecomputing.`, in which case it is a host. Only parameters sf_core
//! recognizes (per [`crate::config::param_registry`]) are emitted; every other
//! key is dropped into [`ParsedDsn::warnings`]. Host derivation from `account`
//! is left to [`crate::config::resolver`].
//!
//! The user name and password must percent-encode `:`, `@`, `/`, `?` and `#`
//! (`%3A`, `%40`, `%2F`, `%3F`, `%23`).

use std::collections::HashMap;
use std::str::FromStr;

use snafu::{Location, ResultExt, Snafu};

use crate::config::param_registry::{ParamKey, param_names};
use crate::config::settings::Setting;

/// Outcome of [`parse_dsn`]: recognized params plus notes for anything dropped.
#[derive(Debug, Clone, PartialEq)]
pub struct ParsedDsn {
    /// Canonical-keyed connection params, ready for `connection_set_options`.
    pub params: HashMap<String, Setting>,
    /// One note per dropped key (unsupported/unknown key, `region`, OCSP param,
    /// unparseable boolean) or query override. Names the key only, never a value.
    pub warnings: Vec<String>,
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
    #[snafu(display(
        "unsupported connection-string scheme {scheme:?}; only 'snowflake://' is accepted"
    ))]
    UnsupportedScheme {
        scheme: String,
        #[snafu(implicit)]
        location: Location,
    },
    /// Neither an account nor a host could be determined.
    #[snafu(display("connection string specifies neither an account nor a host"))]
    MissingAccountAndHost {
        #[snafu(implicit)]
        location: Location,
    },
    /// The `host:port` authority carried an empty, non-numeric, or
    /// out-of-range port. The offending value is deliberately excluded so a
    /// mistyped credential (e.g. `user:secret` with no host) can never leak
    /// through the error.
    #[snafu(display(
        "invalid port in connection string; percent-encode any ':', '@', '/', '?' or '#' in the user name or password"
    ))]
    InvalidPort {
        source: std::num::ParseIntError,
        #[snafu(implicit)]
        location: Location,
    },
    /// A bracketed IPv6 host is missing its `]` or is followed by something
    /// other than `:port`.
    #[snafu(display("invalid bracketed IPv6 host in connection string"))]
    InvalidHost {
        #[snafu(implicit)]
        location: Location,
    },
    /// An `@` follows the first `?` or `#` before any `=`, which means the user
    /// name or password holds an unencoded `?` or `#` that cut the string short.
    #[snafu(display(
        "connection string has an '@' after a '?' or '#'; percent-encode '?' (%3F) and '#' (%23) in the user name or password"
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
        source: std::string::FromUtf8Error,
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

    // Query keys never contain '@', so an '@' before the first '=' after the
    // first '?' or '#' can only be the userinfo terminator of a user name or
    // password whose '?' or '#' was left unencoded.
    if let Some(delim) = stripped.find(['?', '#']) {
        let first_key = stripped[delim + 1..].split(['=', '&']).next().unwrap_or("");
        if first_key.contains('@') {
            return UnencodedUserinfoDelimiterSnafu.fail();
        }
    }

    let no_fragment = stripped.split('#').next().unwrap_or(stripped);
    let (main, query) = match no_fragment.split_once('?') {
        Some((m, q)) => (m, Some(q)),
        None => (no_fragment, None),
    };

    let mut b = Builder::default();

    let (userinfo, host_and_path) = match main.rfind('@') {
        Some(at) => (&main[..at], &main[at + 1..]),
        None => ("", main),
    };

    if !userinfo.is_empty() {
        let (user, password) = match userinfo.split_once(':') {
            Some((u, pw)) => (u, Some(pw)),
            None => (userinfo, None),
        };
        if !user.is_empty() {
            b.set_str(param_names::USER, &query_unescape("user", user)?);
        }
        if let Some(pw) = password {
            b.set_str(param_names::PASSWORD, &query_unescape("password", pw)?);
        }
    }

    let (authority, path) = match host_and_path.split_once('/') {
        Some((a, p)) => (a, Some(p)),
        None => (host_and_path, None),
    };

    let (host, port) = split_authority(authority)?;
    match port {
        Some(port_str) => {
            let port: u16 = port_str.parse().context(InvalidPortSnafu)?;
            if !host.is_empty() {
                b.set_str(param_names::HOST, host);
            }
            b.params
                .insert(param_names::PORT.into(), Setting::Int(i64::from(port)));
        }
        None if host.is_empty() => {}
        None if host.starts_with('[') || is_snowflake_host(host) => {
            b.set_str(param_names::HOST, host);
        }
        None => b.set_from_path(param_names::ACCOUNT, host),
    }

    if let Some(path) = path {
        let mut segs = path.splitn(3, '/');
        if let Some(db) = segs.next().filter(|s| !s.is_empty()) {
            b.set_from_path(param_names::DATABASE, &query_unescape("database", db)?);
        }
        if let Some(schema) = segs.next().filter(|s| !s.is_empty()) {
            b.set_from_path(param_names::SCHEMA, &query_unescape("schema", schema)?);
        }
    }

    if let Some(query) = query {
        for pair in query.split('&') {
            if pair.is_empty() {
                continue;
            }
            match pair.split_once('=') {
                Some((key, raw_value)) if !key.is_empty() => {
                    let value = query_unescape("parameter value", raw_value)?;
                    b.apply_query_param(key, &value);
                }
                _ => b.warnings.push(
                    "dropped a malformed connection-string parameter (missing key or '='); content omitted in case it is sensitive".to_string(),
                ),
            }
        }
    }

    if !b.params.contains_key(param_names::ACCOUNT.as_str())
        && !b.params.contains_key(param_names::HOST.as_str())
    {
        return MissingAccountAndHostSnafu.fail();
    }

    Ok(ParsedDsn {
        params: b.params,
        warnings: b.warnings,
    })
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
        UnsupportedSchemeSnafu {
            scheme: scheme.to_string(),
        }
        .fail()
    }
}

/// Splits an authority into host and optional port. A bracketed IPv6 literal
/// keeps its brackets so it can be dropped straight into a URL.
fn split_authority(authority: &str) -> Result<(&str, Option<&str>), DsnError> {
    if !authority.starts_with('[') {
        return Ok(match authority.split_once(':') {
            Some((h, p)) => (h, Some(p)),
            None => (authority, None),
        });
    }
    let end = authority
        .find(']')
        .ok_or_else(|| InvalidHostSnafu.build())?;
    let (host, rest) = authority.split_at(end + 1);
    match rest {
        "" => Ok((host, None)),
        _ => match rest.strip_prefix(':') {
            Some(port) => Ok((host, Some(port))),
            None => InvalidHostSnafu.fail(),
        },
    }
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
fn query_unescape(component: &'static str, s: &str) -> Result<String, DsnError> {
    let plus_as_space = s.replace('+', " ");
    urlencoding::decode(&plus_as_space)
        .map(|cow| cow.into_owned())
        .context(PercentDecodeSnafu { component })
}

/// The boolean token set accepted by the reference DSN parser (`ParseBool`).
fn parse_bool(s: &str) -> Option<bool> {
    match s {
        "1" | "t" | "T" | "TRUE" | "true" | "True" => Some(true),
        "0" | "f" | "F" | "FALSE" | "false" | "False" => Some(false),
        _ => None,
    }
}

#[derive(Default)]
struct Builder {
    params: HashMap<String, Setting>,
    warnings: Vec<String>,
    /// Keys set from the path/authority that no query parameter has
    /// overridden yet; distinguishes an override from a repeated query key.
    from_path: Vec<ParamKey>,
}

impl Builder {
    fn set_str(&mut self, key: ParamKey, value: &str) {
        self.params
            .insert(key.into(), Setting::String(value.to_string()));
    }

    fn set_from_path(&mut self, key: ParamKey, value: &str) {
        self.set_str(key, value);
        self.from_path.push(key);
    }

    /// Sets a value from the query, warning when it overrides one taken from
    /// the path/authority or repeats an earlier query parameter.
    fn set_override(&mut self, key: ParamKey, dsn_key: &str, value: &str) {
        if value.is_empty() {
            self.warnings
                .push(format!("ignored empty query parameter `{dsn_key}`"));
            return;
        }
        if let Some(i) = self.from_path.iter().position(|k| *k == key) {
            self.from_path.swap_remove(i);
            self.warnings.push(format!(
                "query parameter `{dsn_key}` overrides the value from the connection-string path/authority"
            ));
        } else if self.params.contains_key(key.as_str()) {
            self.warnings.push(format!(
                "query parameter `{dsn_key}` is repeated; the last value wins"
            ));
        }
        self.set_str(key, value);
    }

    /// Stores a parsed boolean under `key`, flipping polarity when `invert` is
    /// set; warns on an unparseable boolean.
    fn set_bool(&mut self, key: ParamKey, dsn_key: &str, value: &str, invert: bool) {
        match parse_bool(value) {
            Some(b) => {
                self.params.insert(key.into(), Setting::Bool(b ^ invert));
            }
            None => self
                .warnings
                .push(format!("dropped `{dsn_key}`: value is not a valid boolean")),
        }
    }

    /// Stores an integer parsed as `T` (whose range bounds the value); warns
    /// when the value does not parse.
    fn set_int<T: FromStr + Into<i64>>(&mut self, key: ParamKey, dsn_key: &str, value: &str) {
        match value.parse::<T>() {
            Ok(n) => {
                self.params.insert(key.into(), Setting::Int(n.into()));
            }
            Err(_) => self.warnings.push(format!(
                "dropped `{dsn_key}`: value is not a valid integer in range"
            )),
        }
    }

    /// Map one DSN query key/value onto sf_core's canonical set, or drop it
    /// with a warning when sf_core has no equivalent.
    fn apply_query_param(&mut self, key: &str, value: &str) {
        use param_names as p;
        match key {
            "account" => self.set_override(p::ACCOUNT, key, value),
            "database" => self.set_override(p::DATABASE, key, value),
            "schema" => self.set_override(p::SCHEMA, key, value),

            "warehouse" => self.set_str(p::WAREHOUSE, value),
            "role" => self.set_str(p::ROLE, value),
            "protocol" => self.set_str(p::PROTOCOL, value),
            "passcode" => self.set_str(p::PASSCODE, value),
            "token" => self.set_str(p::TOKEN, value),
            "application" => self.set_str(p::APPLICATION, value),
            "privateKey" => self.set_str(p::PRIVATE_KEY, value),
            "oauthClientId" => self.set_str(p::OAUTH_CLIENT_ID, value),
            "oauthClientSecret" => self.set_str(p::OAUTH_CLIENT_SECRET, value),
            "oauthAuthorizationUrl" => self.set_str(p::OAUTH_AUTHORIZATION_URL, value),
            "oauthTokenRequestUrl" => self.set_str(p::OAUTH_TOKEN_REQUEST_URL, value),
            "oauthRedirectUri" => self.set_str(p::OAUTH_REDIRECT_URI, value),
            "oauthScope" => self.set_str(p::OAUTH_SCOPE, value),
            "workloadIdentityProvider" => self.set_str(p::WORKLOAD_IDENTITY_PROVIDER, value),
            "workloadIdentityEntraResource" => {
                self.set_str(p::WORKLOAD_IDENTITY_ENTRA_RESOURCE, value)
            }
            "workloadIdentityImpersonationPath" => {
                self.set_str(p::WORKLOAD_IDENTITY_IMPERSONATION_PATH, value)
            }
            "proxyHost" => self.set_str(p::PROXY_HOST, value),
            "proxyUser" => self.set_str(p::PROXY_USER, value),
            "proxyPassword" => self.set_str(p::PROXY_PASSWORD, value),
            "noProxy" => self.set_str(p::NO_PROXY, value),
            "connectionDiagnosticsAllowlistFile" => {
                self.set_str(p::CONNECTION_DIAG_ALLOWLIST_PATH, value)
            }

            "proxyPort" => self.set_int::<u16>(p::PROXY_PORT, key, value),
            "loginTimeout" => self.set_int::<i64>(p::LOGIN_TIMEOUT, key, value),
            "requestTimeout" => self.set_int::<i64>(p::QUERY_TIMEOUT, key, value),
            "crlHttpClientTimeout" => self.set_int::<i64>(p::CRL_HTTP_TIMEOUT, key, value),
            "crlDownloadMaxSize" => self.set_int::<i64>(p::CRL_MAX_DOWNLOAD_SIZE, key, value),

            "passcodeInPassword" => self.set_bool(p::PASSCODE_IN_PASSWORD, key, value, false),
            "enableSingleUseRefreshTokens" => {
                self.set_bool(p::OAUTH_ENABLE_SINGLE_USE_REFRESH_TOKENS, key, value, false)
            }
            "validateDefaultParameters" => {
                self.set_bool(p::VALIDATE_DEFAULT_PARAMETERS, key, value, false)
            }
            "clientStoreTemporaryCredential" => {
                self.set_bool(p::CLIENT_STORE_TEMPORARY_CREDENTIAL, key, value, false)
            }
            "logQueryText" => self.set_bool(p::LOG_QUERY_TEXT, key, value, false),
            "logQueryParameters" => self.set_bool(p::LOG_QUERY_PARAMETERS, key, value, false),
            "disableSamlURLCheck" => self.set_bool(p::DISABLE_SAML_URL_CHECK, key, value, false),
            "serverSessionKeepAlive" => {
                self.set_bool(p::SERVER_SESSION_KEEP_ALIVE, key, value, false)
            }
            "crlAllowCertificatesWithoutCrlURL" => {
                self.set_bool(p::CRL_ALLOW_CERTIFICATES_WITHOUT_CRL_URL, key, value, false)
            }
            "connectionDiagnosticsEnabled" => {
                self.set_bool(p::ENABLE_CONNECTION_DIAG, key, value, false)
            }
            "singleAuthenticationPrompt" => {
                self.set_bool(p::DISABLE_PARALLEL_USER_PROMPT, key, value, false)
            }
            "crlInMemoryCacheDisabled" => {
                self.set_bool(p::CRL_ENABLE_MEMORY_CACHING, key, value, true)
            }
            "crlOnDiskCacheDisabled" => self.set_bool(p::CRL_ENABLE_DISK_CACHING, key, value, true),

            "authenticator" => {
                if value.eq_ignore_ascii_case("tokenaccessor") {
                    self.warnings.push(
                        "dropped `authenticator=tokenaccessor`: no sf_core equivalent".to_string(),
                    );
                } else {
                    self.set_str(p::AUTHENTICATOR, value);
                }
            }

            "certRevocationCheckMode" => match value.to_ascii_lowercase().as_str() {
                "disabled" => self.set_str(p::CRL_CHECK_MODE, "DISABLED"),
                "advisory" => self.set_str(p::CRL_CHECK_MODE, "ADVISORY"),
                "enabled" => self.set_str(p::CRL_CHECK_MODE, "ENABLED"),
                _ => self.warnings.push(
                    "dropped `certRevocationCheckMode`: value is not disabled/advisory/enabled"
                        .to_string(),
                ),
            },

            "region" => self.warnings.push(
                "dropped `region`: sf_core has no region parameter; encode the region in the account identifier (account.region)"
                    .to_string(),
            ),

            other => self
                .warnings
                .push(format!("dropped unsupported connection-string parameter `{other}`")),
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
        parse_dsn(dsn).unwrap_or_else(|e| panic!("parse_dsn({dsn:?}) failed: {e}"))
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
    fn other_scheme_is_rejected() {
        for dsn in ["http://acct/db", "mysql://user@acct/db"] {
            match parse_dsn(dsn) {
                Err(DsnError::UnsupportedScheme { scheme, .. }) => {
                    assert!(dsn.starts_with(&scheme), "scheme {scheme:?} for {dsn:?}");
                }
                other => panic!("expected UnsupportedScheme for {dsn:?}, got {other:?}"),
            }
        }
    }

    #[test]
    fn unescapes_credentials_and_path_and_plus_as_space() {
        let p = parse("user%40name:p%2Fw%3F%23@acct/d+b?role=a+b");
        assert_eq!(get_str(&p, param_names::USER), Some("user@name"));
        assert_eq!(get_str(&p, param_names::PASSWORD), Some("p/w?#"));
        assert_eq!(get_str(&p, param_names::DATABASE), Some("d b"));
        assert_eq!(get_str(&p, param_names::ROLE), Some("a b"));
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

        // The last '@' ends the userinfo, so an unencoded '@' or '/' stays in
        // the password.
        let p = parse("user:p@s/s@acct/db");
        assert_eq!(get_str(&p, param_names::PASSWORD), Some("p@s/s"));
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
    fn unencoded_question_or_hash_in_password_errors_without_leaking() {
        for dsn in [
            "u:S3C#R3T@acct",
            "u:S3C?R3T@acct",
            "u:S3C?R3T@acct/db?warehouse=wh",
            "u:S3C#R3T@acct/db?warehouse=wh",
            "u:p@S3C?R3T@acct",
        ] {
            let err = parse_dsn(dsn).unwrap_err();
            assert!(
                matches!(err, DsnError::UnencodedUserinfoDelimiter { .. }),
                "{dsn:?}: {err:?}"
            );
            assert_no_leak(&format!("{err} {err:?}"), &["S3C", "R3T"]);
        }

        // With an '=' before the '@' the cut cannot be told apart from a query
        // value; the port error then names the likely cause.
        let err = parse_dsn("u:S3C?k=R3T@acct").unwrap_err();
        assert!(matches!(err, DsnError::InvalidPort { .. }), "{err:?}");
        assert!(err.to_string().contains("percent-encode"), "{err}");
        assert_no_leak(&format!("{err} {err:?}"), &["S3C", "R3T"]);
    }

    #[test]
    fn at_sign_in_query_value_is_not_userinfo() {
        let p = parse("u:pw@acct?proxyUser=a@b&oauthRedirectUri=http://x@y/cb");
        assert_eq!(get_str(&p, param_names::USER), Some("u"));
        assert_eq!(get_str(&p, param_names::ACCOUNT), Some("acct"));
        assert_eq!(get_str(&p, param_names::PROXY_USER), Some("a@b"));
        assert_eq!(
            get_str(&p, param_names::OAUTH_REDIRECT_URI),
            Some("http://x@y/cb")
        );
        assert!(p.warnings.is_empty(), "warnings: {:?}", p.warnings);
    }

    #[test]
    fn dotted_account_authority_is_verbatim_not_truncated() {
        let p = parse("u:pw@acct.us-east-1/db");
        assert_eq!(get_str(&p, param_names::ACCOUNT), Some("acct.us-east-1"));
        assert_eq!(p.params.get(param_names::HOST.as_str()), None);
    }

    #[test]
    fn host_only_authority() {
        for host in [
            "myacct.snowflakecomputing.com",
            "MyAcct.us-east-1.SNOWFLAKECOMPUTING.COM",
            "myacct.snowflakecomputing.cn",
        ] {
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

        for dsn in ["u:pw@[::1/db", "u:pw@[::1]x/db"] {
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
        ] {
            assert!(
                matches!(parse_dsn(dsn), Err(DsnError::InvalidPort { .. })),
                "{dsn:?}"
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
            ("proxyPort", "70000"),
            ("proxyPort", "-1"),
            ("loginTimeout", "S3CRET"),
            ("loginTimeout", "1.5"),
            ("crlDownloadMaxSize", ""),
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
        for token in ["S3CRET", "yes", "TrUe", ""] {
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
        let p = parse("acct?certRevocationCheckMode=strict");
        assert_eq!(p.params.get(param_names::CRL_CHECK_MODE.as_str()), None);
        assert_eq!(p.warnings.len(), 1, "{:?}", p.warnings);
    }

    #[test]
    fn removed_console_login_option_is_dropped() {
        for value in ["true", "false"] {
            let p = parse(&format!("acct?disableConsoleLogin={value}"));
            assert_eq!(p.params.len(), 1);
            assert_eq!(get_str(&p, param_names::ACCOUNT), Some("acct"));
            assert_eq!(
                p.warnings,
                ["dropped unsupported connection-string parameter `disableConsoleLogin`"]
            );
        }
    }

    #[test]
    fn authenticator_tokenaccessor_dropped() {
        let p = parse("u:pw@acct?authenticator=TokenAccessor");
        assert_eq!(p.params.get(param_names::AUTHENTICATOR.as_str()), None);
        assert_eq!(p.warnings.len(), 1);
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
                "query parameter `database` is repeated; the last value wins",
                "query parameter `schema` is repeated; the last value wins",
            ]
        );

        let p = parse("acct/db0?database=a&database=b");
        assert_eq!(get_str(&p, param_names::DATABASE), Some("b"));
        assert_eq!(
            p.warnings,
            [
                "query parameter `database` overrides the value from the connection-string path/authority",
                "query parameter `database` is repeated; the last value wins",
            ]
        );

        let p = parse("host:443?account=a&account=b");
        assert_eq!(get_str(&p, param_names::ACCOUNT), Some("b"));
        assert_eq!(
            p.warnings,
            ["query parameter `account` is repeated; the last value wins"]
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
        let p = parse("acct?warehouse=a=b%3Dc");
        assert_eq!(get_str(&p, param_names::WAREHOUSE), Some("a=b=c"));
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
    fn percent_encoded_keys_are_not_decoded() {
        // Matches the reference parser, which unescapes values only.
        let p = parse("acct?ware%68ouse=wh");
        assert_eq!(p.params.get(param_names::WAREHOUSE.as_str()), None);
        assert_eq!(
            p.warnings,
            ["dropped unsupported connection-string parameter `ware%68ouse`"]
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

    #[test]
    fn every_emitted_key_resolves_in_registry() {
        let registry = crate::config::param_registry::registry();
        let keys = STRING_KEYS
            .iter()
            .chain(INT_KEYS)
            .map(|(_, k)| *k)
            .chain(BOOL_KEYS.iter().map(|(_, k, _)| *k))
            .chain([
                param_names::USER,
                param_names::PASSWORD,
                param_names::ACCOUNT,
                param_names::HOST,
                param_names::PORT,
                param_names::DATABASE,
                param_names::SCHEMA,
                param_names::CRL_CHECK_MODE,
            ]);
        for key in keys {
            assert!(
                registry.resolve(key.as_str()).is_some(),
                "emitted key {key:?} does not resolve in the param registry"
            );
        }
    }
}
