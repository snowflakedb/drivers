use std::collections::HashMap;
use std::fmt;
use std::path::PathBuf;

use snafu::OptionExt;
use url::Url;

use super::private_key::{has_private_key_params, read_private_key};
use super::token::{
    has_bearer_token, read_required_bearer_token, read_required_header_bearer_token,
};
use crate::config::ParamStore;
use crate::config::param_names::*;
use crate::config::rest_parameters::{
    BrowserHooks, ClientInfo, DEFAULT_AUTHENTICATION_TIMEOUT_SECS, LoginMethod, LoginParameters,
    NativeOktaConfig, OAuthAuthorizationCodeConfig, OAuthClientCredentialsConfig, OAuthFlowOptions,
    WifProvider, WorkloadIdentityConfig, jwt_timeout_secs, parse_browser_redirect_port,
    require_http_header_value, upload_stream_spill_threshold,
};
use crate::config::settings::{Setting, Settings};
use crate::config::{
    ConfigError, InvalidParameterValueSnafu, MissingParameterSnafu, ValidationSnafu,
};
use crate::sensitive::SensitiveString;
use crate::telemetry::flush_config::TelemetryFlushConfig;
use crate::tls::config::{ProxyConfig, TlsConfig, TlsVersion};

// ---------------------------------------------------------------------------
// Typed config structs
// ---------------------------------------------------------------------------

/// Fully validated, typed connection configuration.
#[derive(Debug)]
pub struct ConnectionConfig {
    pub server: ServerConfig,
    pub auth: AuthConfig,
    pub session: SessionContext,
    pub tls: TlsConfig,
    pub proxy: ProxyConfig,
    pub disable_parallel_user_prompt: bool,
    pub enable_dpop_bound_session: bool,
    pub diagnostic: DiagnosticConfig,
    /// Secondary-roles activation mode sent at login (e.g. `ALL` or `NONE`).
    pub secondary_roles: Option<String>,
    pub telemetry_flush: TelemetryFlushConfig,
}

/// Configuration for SnowCD-style connectivity diagnostics.
#[derive(Debug, Clone, Default)]
pub enum DiagnosticConfig {
    #[default]
    Disabled,
    Enabled {
        /// Directory where the diagnostic report file is written.
        log_path: Option<PathBuf>,
        /// Path to a pre-fetched `allowlist.json`; if absent the driver fetches
        /// the allowlist live via `system$allowlist()`.
        allowlist_path: Option<PathBuf>,
        preserve_underscores_in_hostname: bool,
    },
}

impl DiagnosticConfig {
    pub(crate) fn enabled_from_settings(
        settings: &ParamStore,
        log_path: Option<PathBuf>,
        allowlist_path: Option<PathBuf>,
    ) -> Self {
        DiagnosticConfig::Enabled {
            log_path,
            allowlist_path,
            preserve_underscores_in_hostname: settings
                .get_bool(PRESERVE_UNDERSCORES_IN_HOSTNAME)
                .unwrap_or(false),
        }
    }
}

#[derive(Debug)]
pub struct ServerConfig {
    pub account: String,
    pub server_url: String,
}

#[derive(Debug)]
pub enum AuthConfig {
    Password {
        user: String,
        password: SensitiveString,
        passcode_in_password: bool,
        passcode: Option<SensitiveString>,
    },
    Mfa {
        user: String,
        password: SensitiveString,
        passcode_in_password: bool,
        passcode: Option<SensitiveString>,
        client_store_temporary_credential: bool,
    },
    Jwt {
        user: String,
        private_key_pem: SensitiveString,
        passphrase: Option<SensitiveString>,
        jwt_timeout_secs: i64,
    },
    Pat {
        user: String,
        token: SensitiveString,
    },
    /// PAT plus an external session id. Skips login; every request carries
    /// `Authorization: Bearer <PAT>` and `X-Snowflake-External-Session-ID`.
    PatWithExternalSession {
        user: String,
        token: SensitiveString,
        external_session_id: SensitiveString,
    },
    NativeOkta(NativeOktaConfig),
    ExternalBrowser {
        user: String,
        authentication_timeout_secs: u64,
        client_store_temporary_credential: bool,
        /// `0` binds an ephemeral port. Any other value is the local port.
        browser_redirect_port: u16,
    },
    /// Legacy pre-acquired OAuth access token (`AUTHENTICATOR=OAUTH` +
    /// raw `token=`). Forwarded unchanged to Snowflake
    /// (`AUTHENTICATOR=OAUTH`, `TOKEN=<access_token>`, no `OAUTH_TYPE`).
    OAuthAccessToken {
        user: String,
        token: SensitiveString,
    },
    /// OAuth 2.0 Authorization Code (with PKCE) flow.
    OAuthAuthorizationCode(Box<OAuthAuthorizationCodeConfig>),
    /// OAuth 2.0 Client Credentials flow, external IdP only.
    OAuthClientCredentials(OAuthClientCredentialsConfig),
    /// Pre-acquired session token + master token pair, bypassing normal login.
    SessionToken {
        session_token: SensitiveString,
        master_token: SensitiveString,
        master_validity_in_seconds: Option<u64>,
    },
    /// Workload Identity Federation. The driver fetches an identity token from
    /// the cloud provider's metadata service and presents it to GS under
    /// `AUTHENTICATOR=WORKLOAD_IDENTITY`.
    WorkloadIdentity(WorkloadIdentityConfig),
}

#[derive(Debug)]
pub struct SessionContext {
    pub database: Option<String>,
    pub schema: Option<String>,
    pub warehouse: Option<String>,
    pub role: Option<String>,
}

// ---------------------------------------------------------------------------
// Validation types — canonical definitions, re-exported by apis::validation
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ValidationSeverity {
    Error,
    Warning,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ValidationCode {
    Unspecified,
    MissingRequired,
    InvalidType,
    InvalidValue,
    UnknownParameter,
    DeprecatedParameter,
    ConflictingParameters,
    ConflictingWifParameters,
}

#[derive(Debug, Clone)]
pub struct ValidationIssue {
    pub severity: ValidationSeverity,
    pub parameter: String,
    pub message: String,
    pub code: ValidationCode,
}

impl fmt::Display for ValidationIssue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "[{:?}] {}: {}",
            self.severity, self.parameter, self.message
        )
    }
}

fn non_empty_string(settings: &ParamStore, key: crate::config::ParamKey) -> Option<String> {
    settings.get_string(key).filter(|value| !value.is_empty())
}

// TODO(SNOW-3575172): send this value as STS AssumeRole ExternalId.
fn unsupported_aws_external_id(settings: &ParamStore, key: &str) -> bool {
    if !key.eq_ignore_ascii_case("workloadIdentityAwsExternalId") {
        return false;
    }
    let Some(Setting::String(value)) = settings.get_any(key) else {
        return false;
    };
    if value.is_empty() {
        return false;
    }
    settings
        .get_string(AUTHENTICATOR)
        .is_some_and(|auth| auth.eq_ignore_ascii_case("WORKLOAD_IDENTITY"))
        && settings
            .get_string(WORKLOAD_IDENTITY_PROVIDER)
            .is_some_and(|provider| WifProvider::parse_str(&provider) == Some(WifProvider::Aws))
}

/// Characters permitted in a Snowflake account identifier: ASCII alphanumerics
/// plus `.`, `-`, and `_` (underscores are normalized to hyphens in the derived
/// host). Used by `validate_settings` to reject account values carrying
/// URL-significant characters before any host is derived (SNOW-3663586).
pub(crate) fn is_allowed_account_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_')
}

// ---------------------------------------------------------------------------
// Server URL derivation (mirrored from rest_parameters::get_server_url)
// ---------------------------------------------------------------------------

/// Resolve the effective protocol from settings.
///
/// `ssl` takes precedence when present because it has no registry default
/// and therefore is always an explicit user choice.  `protocol` serves as
/// the fallback (the fallback `"https"` is hardcoded here).
fn resolve_protocol(settings: &ParamStore) -> String {
    if let Some(ssl_on) = settings.get_bool(SSL) {
        return if ssl_on { "https" } else { "http" }.to_string();
    }
    settings
        .get_string(PROTOCOL)
        .unwrap_or_else(|| "https".to_string())
}

fn derive_server_url(settings: &ParamStore) -> Result<String, ConfigError> {
    if let Some(url) = settings.get_string(SERVER_URL) {
        return Ok(url);
    }

    let protocol = resolve_protocol(settings);
    let host = settings.get_string(HOST).context(MissingParameterSnafu {
        parameter: String::from(HOST),
    })?;
    if protocol != "https" && protocol != "http" {
        tracing::warn!("Unexpected protocol specified during server url construction: {protocol}");
    }

    let base_url = format!("{protocol}://{host}");
    if let Some(port) = settings.get_int(PORT) {
        return Ok(format!("{base_url}:{port}"));
    }

    Ok(base_url)
}

// ---------------------------------------------------------------------------
// TLS / CRL config building
// ---------------------------------------------------------------------------

/// Build the TLS config from settings.
///
/// Delegates to the single canonical parser [`TlsConfig::from_settings`]
/// (which itself parses the CRL config) rather than re-deriving each field
/// here, so a new TLS field is added in exactly one place and can't be
/// silently dropped on this path (design-discipline rule 2).
fn build_tls_config(settings: &ParamStore) -> Result<TlsConfig, ConfigError> {
    TlsConfig::from_settings(settings)
}

/// Thin wrapper around [`ProxyConfig::from_settings`].
fn build_proxy_config(settings: &ParamStore) -> ProxyConfig {
    ProxyConfig::from_settings(settings)
}

// ---------------------------------------------------------------------------
// Auth config building (mirrored from rest_parameters::LoginMethod)
// ---------------------------------------------------------------------------

fn parse_authentication_timeout(settings: &ParamStore) -> u64 {
    settings
        .get_int(AUTHENTICATION_TIMEOUT)
        .and_then(|v| u64::try_from(v).ok())
        .unwrap_or(DEFAULT_AUTHENTICATION_TIMEOUT_SECS)
}

/// Login method chosen when `authenticator` is unset or empty.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum DefaultAuthenticator {
    /// `SNOWFLAKE_JWT` when `private_key` or `private_key_file` is set, otherwise `SNOWFLAKE`.
    #[default]
    PreferKeyPair,
    /// `SNOWFLAKE` when `password` is set. Otherwise `SNOWFLAKE_JWT` when `private_key` or
    /// `private_key_file` is set, and `SNOWFLAKE` when neither is.
    ///
    /// Used by wrappers whose old driver logs in with the password and ignores a private key
    /// when `authenticator` is unset, so existing connection settings keep their login method.
    /// Wrappers without that history use `PreferKeyPair`.
    PreferPassword,
}

impl DefaultAuthenticator {
    fn infer(self, settings: &ParamStore) -> &'static str {
        let key_pair = has_private_key_params(settings)
            && match self {
                Self::PreferKeyPair => true,
                Self::PreferPassword => non_empty_string(settings, PASSWORD).is_none(),
            };
        if key_pair {
            "SNOWFLAKE_JWT"
        } else {
            "SNOWFLAKE"
        }
    }
}

fn effective_authenticator(
    settings: &ParamStore,
    default_authenticator: DefaultAuthenticator,
) -> String {
    non_empty_string(settings, AUTHENTICATOR)
        .unwrap_or_else(|| default_authenticator.infer(settings).to_owned())
}

fn build_auth_config(
    settings: &ParamStore,
    default_authenticator: DefaultAuthenticator,
) -> Result<AuthConfig, ConfigError> {
    // Session token auth takes precedence over all other authenticators.
    if let Some(session_token) = non_empty_string(settings, SESSION_TOKEN) {
        let master_token =
            non_empty_string(settings, MASTER_TOKEN).context(MissingParameterSnafu {
                parameter: String::from(MASTER_TOKEN),
            })?;
        return Ok(AuthConfig::SessionToken {
            session_token: session_token.into(),
            master_token: master_token.into(),
            master_validity_in_seconds: settings.get_u64(MASTER_VALIDITY_IN_SECONDS),
        });
    }

    let authenticator = effective_authenticator(settings, default_authenticator);
    let auth_upper = authenticator.to_ascii_uppercase();

    if auth_upper == "SNOWFLAKE_JWT" {
        let jwt_timeout_secs = jwt_timeout_secs(settings)?;
        let config = AuthConfig::Jwt {
            user: non_empty_string(settings, USER).context(MissingParameterSnafu {
                parameter: String::from(USER),
            })?,
            private_key_pem: read_private_key(settings)?,
            passphrase: settings.get_sensitive_string(PRIVATE_KEY_PASSWORD),
            jwt_timeout_secs,
        };
        tracing::debug!(jwt_timeout_secs, "configured key-pair JWT lifetime");
        return Ok(config);
    }

    match auth_upper.as_str() {
        "SNOWFLAKE" | "SNOWFLAKE_PASSWORD" => Ok(AuthConfig::Password {
            user: non_empty_string(settings, USER).context(MissingParameterSnafu {
                parameter: String::from(USER),
            })?,
            password: settings
                .get_sensitive_string(PASSWORD)
                .filter(|s| !s.reveal().is_empty())
                .context(MissingParameterSnafu {
                    parameter: String::from(PASSWORD),
                })?,
            passcode_in_password: settings.get_bool(PASSCODE_IN_PASSWORD).unwrap_or(false),
            passcode: settings.get_sensitive_string(PASSCODE),
        }),
        "USERNAME_PASSWORD_MFA" => Ok(AuthConfig::Mfa {
            user: non_empty_string(settings, USER).context(MissingParameterSnafu {
                parameter: String::from(USER),
            })?,
            password: settings
                .get_sensitive_string(PASSWORD)
                .filter(|s| !s.reveal().is_empty())
                .context(MissingParameterSnafu {
                    parameter: String::from(PASSWORD),
                })?,
            passcode_in_password: settings.get_bool(PASSCODE_IN_PASSWORD).unwrap_or(false),
            passcode: settings.get_sensitive_string(PASSCODE),
            client_store_temporary_credential: settings
                .get_bool(CLIENT_STORE_TEMPORARY_CREDENTIAL)
                .unwrap_or(true),
        }),
        "PROGRAMMATIC_ACCESS_TOKEN" => Ok(AuthConfig::Pat {
            // SNOW-3647715: `user` optional — PAT encodes the principal.
            user: non_empty_string(settings, USER).unwrap_or_default(),
            token: read_required_bearer_token(settings)?,
        }),
        "PAT_WITH_EXTERNAL_SESSION" => Ok(AuthConfig::PatWithExternalSession {
            user: non_empty_string(settings, USER).unwrap_or_default(),
            token: read_required_header_bearer_token(settings)?,
            external_session_id: SensitiveString::from(require_http_header_value(
                EXTERNAL_SESSION_ID.as_str(),
                non_empty_string(settings, EXTERNAL_SESSION_ID).context(MissingParameterSnafu {
                    parameter: String::from(EXTERNAL_SESSION_ID),
                })?,
            )?),
        }),
        // ─── OAuth: legacy pre-acquired access token ─────────────────────
        // `AUTHENTICATOR=OAUTH` + raw `token=`. Forwarded unchanged to
        // Snowflake; LOGIN_NAME is always set (cross-driver consensus:
        // JDBC/Go/Python set username; .NET's empty-string quirk is not ported).
        "OAUTH" => Ok(AuthConfig::OAuthAccessToken {
            // SNOW-3647715: `user` optional — the token's claims identify
            // the Snowflake principal.
            user: non_empty_string(settings, USER).unwrap_or_default(),
            token: read_required_bearer_token(settings)?,
        }),
        // ─── OAuth: Authorization Code (with PKCE) ───────────────────────
        // Snowflake-as-IdP defaults (LOCAL_APPLICATION substitution +
        // default endpoints) are applied at flow time.
        "OAUTH_AUTHORIZATION_CODE" => Ok(AuthConfig::OAuthAuthorizationCode(Box::new(
            OAuthAuthorizationCodeConfig::from_settings(settings)?,
        ))),
        // ─── OAuth: Client Credentials (external IdP only) ───────────────
        // client_id/client_secret/token_url are mandatory because
        // Snowflake's GS does not issue tokens for
        // grant_type=client_credentials.
        "OAUTH_CLIENT_CREDENTIALS" => Ok(AuthConfig::OAuthClientCredentials(
            OAuthClientCredentialsConfig::from_settings(settings)?,
        )),
        _ if auth_upper.starts_with("HTTPS://") => {
            let okta_url = Url::parse(&authenticator).map_err(|_| {
                InvalidParameterValueSnafu {
                    parameter: String::from(AUTHENTICATOR),
                    value: authenticator.clone(),
                    explanation: "The authenticator URL is not a valid URL".to_string(),
                }
                .build()
            })?;

            Ok(AuthConfig::NativeOkta(NativeOktaConfig {
                username: non_empty_string(settings, USER).context(MissingParameterSnafu {
                    parameter: String::from(USER),
                })?,
                okta_username: settings.get_string(OKTA_USERNAME),
                password: settings.get_sensitive_string(PASSWORD).context(
                    MissingParameterSnafu {
                        parameter: String::from(PASSWORD),
                    },
                )?,
                okta_url,
                disable_saml_url_check: settings.get_bool(DISABLE_SAML_URL_CHECK).unwrap_or(false),
                authentication_timeout_secs: parse_authentication_timeout(settings),
                saml_max_attempts: NativeOktaConfig::saml_max_attempts_from_settings(settings),
            }))
        }
        "EXTERNALBROWSER" => Ok(AuthConfig::ExternalBrowser {
            user: non_empty_string(settings, USER).context(MissingParameterSnafu {
                parameter: String::from(USER),
            })?,
            authentication_timeout_secs: parse_authentication_timeout(settings),
            client_store_temporary_credential: settings
                .get_bool(CLIENT_STORE_TEMPORARY_CREDENTIAL)
                .unwrap_or(true),
            browser_redirect_port: parse_browser_redirect_port(settings)?,
        }),
        "WORKLOAD_IDENTITY" => Ok(AuthConfig::WorkloadIdentity(
            WorkloadIdentityConfig::from_settings(settings)?,
        )),
        _ => InvalidParameterValueSnafu {
            parameter: String::from(AUTHENTICATOR),
            value: authenticator,
            explanation: crate::config::AUTHENTICATOR_ALLOWED_VALUES.to_string(),
        }
        .fail(),
    }
}

// ---------------------------------------------------------------------------
// ConnectionConfig::build
// ---------------------------------------------------------------------------

impl ConnectionConfig {
    /// Build a typed config from a resolved settings map.
    ///
    /// The input should come from `resolver::resolve` or `resolver::resolve_with_paths`.
    /// Runs `validate_settings` first and returns all validation errors
    /// collected (not just the first) via `ConfigError::Validation`.
    /// Runtime errors that go beyond static validation (e.g. base64
    /// decoding failures, file I/O) are still returned individually.
    pub fn build(settings: &ParamStore) -> Result<Self, ConfigError> {
        Self::build_with_default_authenticator(settings, DefaultAuthenticator::default())
    }

    /// [`Self::build`] with `default_authenticator` choosing the login method when
    /// `authenticator` is unset.
    pub fn build_with_default_authenticator(
        settings: &ParamStore,
        default_authenticator: DefaultAuthenticator,
    ) -> Result<Self, ConfigError> {
        let issues = validate_settings_with_default_authenticator(settings, default_authenticator);
        let (errors, warnings): (Vec<_>, Vec<_>) = issues
            .into_iter()
            .partition(|i| i.severity == ValidationSeverity::Error);
        for ignored in warnings
            .iter()
            .filter(|i| i.code == ValidationCode::ConflictingWifParameters)
        {
            tracing::warn!(parameter = %ignored.parameter, "{}", ignored.message);
        }
        if !errors.is_empty() {
            return ValidationSnafu { issues: errors }.fail();
        }

        let account = non_empty_string(settings, ACCOUNT).context(MissingParameterSnafu {
            parameter: String::from(ACCOUNT),
        })?;
        let server_url = derive_server_url(settings)?;
        let auth = build_auth_config(settings, default_authenticator)?;
        let tls = build_tls_config(settings)?;
        let proxy = build_proxy_config(settings);

        let session = SessionContext {
            database: settings.get_string(DATABASE),
            schema: settings.get_string(SCHEMA),
            warehouse: settings.get_string(WAREHOUSE),
            role: settings.get_string(ROLE),
        };

        let disable_parallel_user_prompt = settings
            .get_bool(DISABLE_PARALLEL_USER_PROMPT)
            .unwrap_or(true);
        let enable_dpop_bound_session = settings
            .get_bool(ENABLE_DPOP_BOUND_SESSION)
            .unwrap_or(false);
        let telemetry_flush = TelemetryFlushConfig::from_params(settings)?;

        Ok(Self {
            server: ServerConfig {
                account,
                server_url,
            },
            auth,
            session,
            tls,
            proxy,
            disable_parallel_user_prompt,
            enable_dpop_bound_session,
            diagnostic: if settings.get_bool(ENABLE_CONNECTION_DIAG).unwrap_or(false) {
                DiagnosticConfig::enabled_from_settings(
                    settings,
                    settings
                        .get_string(CONNECTION_DIAG_LOG_PATH)
                        .map(PathBuf::from),
                    settings
                        .get_string(CONNECTION_DIAG_ALLOWLIST_PATH)
                        .map(PathBuf::from),
                )
            } else {
                DiagnosticConfig::Disabled
            },
            secondary_roles: settings.get_string(SECONDARY_ROLES),
            telemetry_flush,
        })
    }
}

fn login_method_from_auth_config(auth: &AuthConfig) -> LoginMethod {
    match auth {
        AuthConfig::Password {
            user,
            password,
            passcode_in_password,
            passcode,
        } => LoginMethod::Password {
            username: user.clone(),
            password: password.clone(),
            passcode_in_password: *passcode_in_password,
            passcode: passcode.clone(),
        },
        AuthConfig::Mfa {
            user,
            password,
            passcode_in_password,
            passcode,
            client_store_temporary_credential,
        } => LoginMethod::UserPasswordMfa {
            username: user.clone(),
            password: password.clone(),
            passcode_in_password: *passcode_in_password,
            passcode: passcode.clone(),
            client_store_temporary_credential: *client_store_temporary_credential,
        },
        AuthConfig::Jwt {
            user,
            private_key_pem,
            passphrase,
            jwt_timeout_secs,
        } => LoginMethod::PrivateKey {
            username: user.clone(),
            private_key: private_key_pem.clone(),
            passphrase: passphrase.clone(),
            jwt_timeout_secs: *jwt_timeout_secs,
        },
        AuthConfig::Pat { user, token } => LoginMethod::Pat {
            username: user.clone(),
            token: token.clone(),
        },
        AuthConfig::PatWithExternalSession {
            user,
            token,
            external_session_id,
        } => LoginMethod::PatWithExternalSession {
            username: user.clone(),
            token: token.clone(),
            external_session_id: external_session_id.clone(),
        },
        AuthConfig::NativeOkta(okta) => LoginMethod::NativeOkta(NativeOktaConfig {
            username: okta.username.clone(),
            okta_username: okta.okta_username.clone(),
            password: okta.password.clone(),
            okta_url: okta.okta_url.clone(),
            disable_saml_url_check: okta.disable_saml_url_check,
            authentication_timeout_secs: okta.authentication_timeout_secs,
            saml_max_attempts: okta.saml_max_attempts,
        }),
        AuthConfig::ExternalBrowser {
            user,
            authentication_timeout_secs,
            client_store_temporary_credential,
            browser_redirect_port,
        } => LoginMethod::ExternalBrowser {
            username: user.clone(),
            authentication_timeout_secs: *authentication_timeout_secs,
            client_store_temporary_credential: *client_store_temporary_credential,
            browser_redirect_port: *browser_redirect_port,
        },
        AuthConfig::OAuthAccessToken { user, token } => LoginMethod::OAuthAccessToken {
            username: user.clone(),
            token: token.clone(),
        },
        // Clone the whole config in one shot: the source and target are the
        // same `OAuthAuthorizationCodeConfig` type, so a field-by-field copy
        // would only add change-amplification risk (silently dropping any
        // future field). The launcher factory is a cheap `Arc` clone.
        AuthConfig::OAuthAuthorizationCode(cfg) => LoginMethod::OAuthAuthorizationCode(cfg.clone()),
        AuthConfig::OAuthClientCredentials(cfg) => {
            LoginMethod::OAuthClientCredentials(OAuthClientCredentialsConfig {
                username: cfg.username.clone(),
                client_id: cfg.client_id.clone(),
                client_secret: cfg.client_secret.clone(),
                token_url: cfg.token_url.clone(),
                scope: cfg.scope.clone(),
                credentials_in_body: cfg.credentials_in_body,
                flow_options: OAuthFlowOptions {
                    enable_dpop: cfg.flow_options.enable_dpop,
                    authentication_timeout_secs: cfg.flow_options.authentication_timeout_secs,
                },
            })
        }
        AuthConfig::SessionToken {
            session_token,
            master_token,
            master_validity_in_seconds,
        } => LoginMethod::SessionToken {
            session_token: session_token.clone(),
            master_token: master_token.clone(),
            master_validity_in_seconds: *master_validity_in_seconds,
        },
        AuthConfig::WorkloadIdentity(cfg) => {
            LoginMethod::WorkloadIdentity(WorkloadIdentityConfig {
                provider: cfg.provider,
                entra_resource: cfg.entra_resource.clone(),
                azure_client_id: cfg.azure_client_id.clone(),
                impersonation_path: cfg.impersonation_path.clone(),
                oidc_token: cfg.oidc_token.clone(),
                aws_use_outbound_token: cfg.aws_use_outbound_token,
                wif_host: cfg.wif_host.clone(),
            })
        }
    }
}

impl LoginParameters {
    /// Build Snowflake login parameters from a validated [`ConnectionConfig`].
    ///
    /// Session defaults (`database`, `schema`, `warehouse`, `role`) reflect the resolved
    /// connection seed at login time.
    pub fn from_connection_config(
        config: &ConnectionConfig,
        client_info: ClientInfo,
        session_parameters: Option<HashMap<String, String>>,
        spcs_token: Option<SensitiveString>,
        validate_session_token: bool,
        browser_hooks: BrowserHooks,
    ) -> Self {
        Self {
            account_name: config.server.account.clone(),
            login_method: login_method_from_auth_config(&config.auth),
            server_url: config.server.server_url.clone(),
            database: config.session.database.clone(),
            schema: config.session.schema.clone(),
            warehouse: config.session.warehouse.clone(),
            role: config.session.role.clone(),
            secondary_roles: config.secondary_roles.clone(),
            client_info,
            session_parameters,
            spcs_token,
            disable_parallel_user_prompt: config.disable_parallel_user_prompt,
            enable_dpop_bound_session: config.enable_dpop_bound_session,
            validate_session_token,
            browser_hooks,
        }
    }
}

// ---------------------------------------------------------------------------
// validate_settings – pre-flight check that collects all issues
// ---------------------------------------------------------------------------

/// Push an `InvalidValue` issue when `key` is present and non-empty but
/// cannot be parsed as a URL. Absent or empty values are intentionally
/// ignored — presence checks (when required) are handled separately by
/// the caller so that a missing-and-malformed value never produces both
/// `MissingRequired` *and* `InvalidValue` for the same parameter.
fn push_invalid_url_issue(
    settings: &ParamStore,
    key: crate::config::ParamKey,
    issues: &mut Vec<ValidationIssue>,
) {
    let Some(raw) = non_empty_string(settings, key) else {
        return;
    };
    if let Err(e) = Url::parse(&raw) {
        issues.push(ValidationIssue {
            severity: ValidationSeverity::Error,
            parameter: key.into(),
            message: format!("Invalid URL for '{key}': could not parse '{raw}': {e}"),
            code: ValidationCode::InvalidValue,
        });
    }
}

pub(crate) const DPOP_BOUND_SESSION_REQUIREMENT: &str = "requires the SNOWFLAKE_JWT (key-pair), \
     WORKLOAD_IDENTITY, OAUTH, OAUTH_AUTHORIZATION_CODE or OAUTH_CLIENT_CREDENTIALS authenticator";

/// Validate settings without building the full config.
/// Returns a list of all issues found (errors and warnings).
pub fn validate_settings(settings: &ParamStore) -> Vec<ValidationIssue> {
    validate_settings_with_default_authenticator(settings, DefaultAuthenticator::default())
}

/// [`validate_settings`] with `default_authenticator` choosing the login method when
/// `authenticator` is unset.
pub fn validate_settings_with_default_authenticator(
    settings: &ParamStore,
    default_authenticator: DefaultAuthenticator,
) -> Vec<ValidationIssue> {
    let mut issues = Vec::new();

    // TODO(sfc-gh-boler): Preserve the current compatibility-first coercion
    // behavior here, but stop reporting present non-coercible values as
    // MissingRequired. Reuse the same coercion rules used by option-setting
    // validation so coercible legacy config values remain accepted while truly
    // wrong-typed values can surface as InvalidType.

    // --- MissingRequired: account ---
    if non_empty_string(settings, ACCOUNT).is_none() {
        issues.push(ValidationIssue {
            severity: ValidationSeverity::Error,
            parameter: ACCOUNT.into(),
            message: "Missing required parameter 'account'".into(),
            code: ValidationCode::MissingRequired,
        });
    }

    // --- InvalidValue: account identifier characters (SNOW-3663586) ---
    // `account` is interpolated into the derived host, so restrict it to the
    // characters a Snowflake account identifier actually uses — ASCII
    // alphanumerics plus `.`, `-`, and `_` (underscores are normalized to
    // hyphens in the host). Reject anything else before a host is derived or
    // contacted. An explicitly supplied `host`/`server_url` is the caller's own
    // endpoint choice and is validated as a URL elsewhere.
    if let Some(account) = settings.get_string(ACCOUNT)
        && let Some(invalid_character) = account.chars().find(|c| !is_allowed_account_char(*c))
    {
        issues.push(ValidationIssue {
            severity: ValidationSeverity::Error,
            parameter: ACCOUNT.into(),
            message: format!(
                "Invalid character {invalid_character:?} in account identifier '{account}'. \
                 Account identifiers may only contain letters, digits, '.', '-', and '_'."
            ),
            code: ValidationCode::InvalidValue,
        });
    }

    if let Err(err) = jwt_timeout_secs(settings) {
        issues.push(ValidationIssue {
            severity: ValidationSeverity::Error,
            parameter: JWT_TIMEOUT.into(),
            message: err.to_string(),
            code: ValidationCode::InvalidValue,
        });
    }

    for (parameter, error) in [
        (
            TELEMETRY_FLUSH_SIZE,
            TelemetryFlushConfig::size_from_params(settings).err(),
        ),
        (
            TELEMETRY_FLUSH_INTERVAL_MS,
            TelemetryFlushConfig::interval_from_params(settings).err(),
        ),
    ] {
        if let Some(err) = error {
            issues.push(ValidationIssue {
                severity: ValidationSeverity::Error,
                parameter: parameter.into(),
                message: err.to_string(),
                code: ValidationCode::InvalidValue,
            });
        }
    }

    if let Err(err) = upload_stream_spill_threshold(settings.get(UPLOAD_STREAM_MAX_BUFFER_BYTES)) {
        issues.push(ValidationIssue {
            severity: ValidationSeverity::Error,
            parameter: UPLOAD_STREAM_MAX_BUFFER_BYTES.into(),
            message: err.to_string(),
            code: ValidationCode::InvalidValue,
        });
    }

    // --- Auth-specific checks based on authenticator ---
    let authenticator_supplied = non_empty_string(settings, AUTHENTICATOR).is_some();
    let authenticator = effective_authenticator(settings, default_authenticator);
    let auth_upper = authenticator.to_ascii_uppercase();

    // Session token auth is detected by the presence of `session_token` rather than
    // an authenticator string (build_auth_config checks SESSION_TOKEN first). Skip all
    // user/password requirements when both tokens are present.
    let has_session_token = non_empty_string(settings, SESSION_TOKEN).is_some();

    // --- MissingRequired: user ---
    // SNOW-3647715: token-based authenticators waive the `user`
    // requirement — the principal is encoded in the IdP-issued token
    // (or PAT) and resolved by GS at login time. WIF also waives the
    // user requirement since the cloud identity is resolved server-side.
    // Session token auth likewise carries no user identity requirement.
    let user_optional = has_session_token
        || matches!(
            auth_upper.as_str(),
            "OAUTH"
                | "OAUTH_AUTHORIZATION_CODE"
                | "OAUTH_CLIENT_CREDENTIALS"
                | "PROGRAMMATIC_ACCESS_TOKEN"
                | "PAT_WITH_EXTERNAL_SESSION"
                | "WORKLOAD_IDENTITY"
        );
    if !user_optional && non_empty_string(settings, USER).is_none() {
        issues.push(ValidationIssue {
            severity: ValidationSeverity::Error,
            parameter: USER.into(),
            message: "Missing required parameter 'user'".into(),
            code: ValidationCode::MissingRequired,
        });
    }
    match auth_upper.as_str() {
        _ if has_session_token => {
            // Session token auth: user/password not required; build_auth_config handles it.
        }
        "SNOWFLAKE" | "SNOWFLAKE_PASSWORD"
            if authenticator_supplied && has_private_key_params(settings) =>
        {
            issues.push(ValidationIssue {
                severity: ValidationSeverity::Error,
                parameter: AUTHENTICATOR.into(),
                message: "Cannot specify basic authenticator together with \
                          private key parameters; use 'SNOWFLAKE_JWT' or remove the private \
                          key parameters"
                    .into(),
                code: ValidationCode::ConflictingParameters,
            });
        }
        "SNOWFLAKE" | "SNOWFLAKE_PASSWORD" => {
            if settings.get_string(PASSWORD).is_none_or(|s| s.is_empty()) {
                issues.push(ValidationIssue {
                    severity: ValidationSeverity::Error,
                    parameter: PASSWORD.into(),
                    message: "Missing required parameter 'password' for password authentication"
                        .into(),
                    code: ValidationCode::MissingRequired,
                });
            }
        }
        "USERNAME_PASSWORD_MFA" => {
            if settings.get_string(PASSWORD).is_none_or(|s| s.is_empty()) {
                issues.push(ValidationIssue {
                    severity: ValidationSeverity::Error,
                    parameter: PASSWORD.into(),
                    message: "Missing required parameter 'password' for MFA authentication".into(),
                    code: ValidationCode::MissingRequired,
                });
            }
        }
        "SNOWFLAKE_JWT" => {
            if !has_private_key_params(settings) {
                issues.push(ValidationIssue {
                    severity: ValidationSeverity::Error,
                    parameter: PRIVATE_KEY.into(),
                    message: "Missing required parameter: 'private_key' or 'private_key_file'"
                        .into(),
                    code: ValidationCode::MissingRequired,
                });
            }
        }
        "PROGRAMMATIC_ACCESS_TOKEN" => {
            if !has_bearer_token(settings) {
                issues.push(ValidationIssue {
                    severity: ValidationSeverity::Error,
                    parameter: TOKEN.into(),
                    message: "Missing required parameter 'token' (or 'token_file_path') for PAT \
                              authentication"
                        .into(),
                    code: ValidationCode::MissingRequired,
                });
            }
        }
        "PAT_WITH_EXTERNAL_SESSION" => {
            if !has_bearer_token(settings) {
                issues.push(ValidationIssue {
                    severity: ValidationSeverity::Error,
                    parameter: TOKEN.into(),
                    message: "Missing required parameter 'token' (or 'token_file_path') for \
                              PAT_WITH_EXTERNAL_SESSION authentication"
                        .into(),
                    code: ValidationCode::MissingRequired,
                });
            }
            if let Some(id) = non_empty_string(settings, EXTERNAL_SESSION_ID) {
                if reqwest::header::HeaderValue::from_str(&id).is_err() {
                    issues.push(ValidationIssue {
                        severity: ValidationSeverity::Error,
                        parameter: EXTERNAL_SESSION_ID.into(),
                        message: "external_session_id must be a valid HTTP header value".into(),
                        code: ValidationCode::InvalidValue,
                    });
                }
            } else {
                issues.push(ValidationIssue {
                    severity: ValidationSeverity::Error,
                    parameter: EXTERNAL_SESSION_ID.into(),
                    message: "Missing required parameter 'external_session_id' for \
                              PAT_WITH_EXTERNAL_SESSION authentication"
                        .into(),
                    code: ValidationCode::MissingRequired,
                });
            }
        }
        "OAUTH" => {
            // Legacy OAuth forwards a pre-acquired access token
            // verbatim; the only required payload-side parameter is
            // `token` or `token_file_path`. user/account are already
            // validated above.
            if !has_bearer_token(settings) {
                issues.push(ValidationIssue {
                    severity: ValidationSeverity::Error,
                    parameter: TOKEN.into(),
                    message: "Missing required parameter 'token' (or 'token_file_path') for OAuth \
                              authentication"
                        .into(),
                    code: ValidationCode::MissingRequired,
                });
            }
        }
        // TODO(SNOW-3552175): The OAuth arms below duplicate URL-shape
        // checks already implemented (fail-fast) in
        // `rest_parameters::OAuth*Config::from_settings`. We re-do them
        // here so that pre-flight validation can report every issue in
        // a single pass instead of surfacing them one-at-a-time at
        // build time. The structural fix is to have
        // `*Config::from_settings` (and the other auth `from_settings`
        // impls) return `Vec<ValidationIssue>` instead of
        // `Result<_, ConfigError>` and let `build_auth_config`
        // aggregate — at that point this duplication can be removed
        // across all auth methods, not just OAuth. This also dovetails
        // with the typed `AuthenticationError` enum work in
        // SNOW-3549115.
        "OAUTH_AUTHORIZATION_CODE" => {
            // AC flow defaults to Snowflake-as-IdP when
            // client_id/secret are absent, so we only require `user`
            // here (already validated above). All three OAuth URL
            // parameters are optional, but when supplied they must be
            // parseable URLs — validate shape so a connection string
            // with multiple malformed URLs reports all of them at once.
            push_invalid_url_issue(settings, OAUTH_AUTHORIZATION_URL, &mut issues);
            push_invalid_url_issue(settings, OAUTH_TOKEN_REQUEST_URL, &mut issues);
            push_invalid_url_issue(settings, OAUTH_REDIRECT_URI, &mut issues);
        }
        "OAUTH_CLIENT_CREDENTIALS" => {
            // CC flow is external-IdP only: client_id, client_secret,
            // and oauth_token_request_url must be provided up-front
            // (Snowflake's GS does not mint CC tokens).
            if settings
                .get_string(OAUTH_CLIENT_ID)
                .is_none_or(|s| s.is_empty())
            {
                issues.push(ValidationIssue {
                    severity: ValidationSeverity::Error,
                    parameter: OAUTH_CLIENT_ID.into(),
                    message: "Missing required parameter 'oauth_client_id' for OAuth client \
                              credentials authentication"
                        .into(),
                    code: ValidationCode::MissingRequired,
                });
            }
            if settings
                .get_string(OAUTH_CLIENT_SECRET)
                .is_none_or(|s| s.is_empty())
            {
                issues.push(ValidationIssue {
                    severity: ValidationSeverity::Error,
                    parameter: OAUTH_CLIENT_SECRET.into(),
                    message: "Missing required parameter 'oauth_client_secret' for OAuth client \
                              credentials authentication"
                        .into(),
                    code: ValidationCode::MissingRequired,
                });
            }
            if settings
                .get_string(OAUTH_TOKEN_REQUEST_URL)
                .is_none_or(|s| s.is_empty())
            {
                issues.push(ValidationIssue {
                    severity: ValidationSeverity::Error,
                    parameter: OAUTH_TOKEN_REQUEST_URL.into(),
                    message: "Missing required parameter 'oauth_token_request_url' for OAuth \
                              client credentials authentication"
                        .into(),
                    code: ValidationCode::MissingRequired,
                });
            }
            // Shape-validate `oauth_token_request_url` in addition to
            // the presence check above. Absent/empty values were
            // already reported as `MissingRequired`, so this only adds
            // an `InvalidValue` issue when a non-empty value is
            // malformed.
            push_invalid_url_issue(settings, OAUTH_TOKEN_REQUEST_URL, &mut issues);
        }
        "EXTERNALBROWSER" => {
            // no validation required; user is already validated above.
        }
        "WORKLOAD_IDENTITY" => {
            // provider is required
            if settings
                .get_string(WORKLOAD_IDENTITY_PROVIDER)
                .is_none_or(|s| s.is_empty())
            {
                issues.push(ValidationIssue {
                    severity: ValidationSeverity::Error,
                    parameter: WORKLOAD_IDENTITY_PROVIDER.into(),
                    message: format!(
                        "Missing required parameter 'workload_identity_provider' for \
                              WORKLOAD_IDENTITY authentication. \
                              Allowed values: {}",
                        WifProvider::allowed_values()
                    ),
                    code: ValidationCode::MissingRequired,
                });
            } else if let Some(p) = settings.get_string(WORKLOAD_IDENTITY_PROVIDER)
                && WifProvider::parse_str(&p).is_none()
            {
                issues.push(ValidationIssue {
                    severity: ValidationSeverity::Error,
                    parameter: WORKLOAD_IDENTITY_PROVIDER.into(),
                    message: format!(
                        "Invalid workload_identity_provider '{p}'. \
                             Allowed values: {}",
                        WifProvider::allowed_values()
                    ),
                    code: ValidationCode::InvalidValue,
                });
            }
            // OIDC provider requires token
            if let Some(provider_str) = settings.get_string(WORKLOAD_IDENTITY_PROVIDER)
                && WifProvider::parse_str(&provider_str) == Some(WifProvider::Oidc)
                && !has_bearer_token(settings)
            {
                issues.push(ValidationIssue {
                    severity: ValidationSeverity::Error,
                    parameter: TOKEN.into(),
                    message: "Missing required parameter 'token' (or 'token_file_path') for OIDC \
                              workload identity authentication"
                        .into(),
                    code: ValidationCode::MissingRequired,
                });
            }
            // impersonation_path is unsupported for OIDC: OIDC has no notion of
            // impersonation the way cloud-metadata-based attestation does. Matches
            // legacy snowflake-connector-python/Node.js/.NET, which all reject this
            // client-side; JDBC/Go/C/PHP previously ignored it silently.
            if let Some(provider_str) = settings.get_string(WORKLOAD_IDENTITY_PROVIDER)
                && WifProvider::parse_str(&provider_str) == Some(WifProvider::Oidc)
                && settings
                    .get_string(WORKLOAD_IDENTITY_IMPERSONATION_PATH)
                    .is_some_and(|s| !s.is_empty())
            {
                issues.push(ValidationIssue {
                    severity: ValidationSeverity::Error,
                    parameter: WORKLOAD_IDENTITY_IMPERSONATION_PATH.into(),
                    message: "workload_identity_impersonation_path is currently only supported \
                              for GCP, AWS, and AZURE"
                        .into(),
                    code: ValidationCode::ConflictingWifParameters,
                });
            }
            // Azure impersonation is single-hop: exactly one SP client_id allowed
            if let Some(provider_str) = settings.get_string(WORKLOAD_IDENTITY_PROVIDER)
                && WifProvider::parse_str(&provider_str) == Some(WifProvider::Azure)
                && let Some(path_str) = settings.get_string(WORKLOAD_IDENTITY_IMPERSONATION_PATH)
                && !path_str.is_empty()
            {
                let hop_count = path_str.split(',').count();
                if hop_count != 1 {
                    issues.push(ValidationIssue {
                        severity: ValidationSeverity::Error,
                        parameter: WORKLOAD_IDENTITY_IMPERSONATION_PATH.into(),
                        message: format!(
                            "Azure WIF impersonation only supports a single service principal \
                             (single-hop). 'workload_identity_impersonation_path' must contain \
                             exactly one client_id, got {hop_count}."
                        ),
                        code: ValidationCode::InvalidValue,
                    });
                }
            }
            if let Some(provider) = settings
                .get_string(WORKLOAD_IDENTITY_PROVIDER)
                .as_deref()
                .and_then(WifProvider::parse_str)
                && let Err(ConfigError::ConflictingParameters {
                    parameter,
                    explanation,
                    ..
                }) = WorkloadIdentityConfig::new(
                    provider,
                    None,
                    None,
                    Vec::new(),
                    None,
                    false,
                    settings.get_string(WIF_HOST),
                )
            {
                issues.push(ValidationIssue {
                    severity: ValidationSeverity::Error,
                    parameter,
                    message: explanation,
                    code: ValidationCode::ConflictingWifParameters,
                });
            }
        }
        _ if auth_upper.starts_with("HTTPS://") => {
            if Url::parse(&authenticator).is_err() {
                issues.push(ValidationIssue {
                    severity: ValidationSeverity::Error,
                    parameter: AUTHENTICATOR.into(),
                    message: format!(
                        "The authenticator URL '{}' is not a valid URL",
                        authenticator
                    ),
                    code: ValidationCode::InvalidValue,
                });
            }
            if settings.get_string(PASSWORD).is_none() {
                issues.push(ValidationIssue {
                    severity: ValidationSeverity::Error,
                    parameter: PASSWORD.into(),
                    message: "Missing required parameter 'password' for native Okta authentication"
                        .into(),
                    code: ValidationCode::MissingRequired,
                });
            }
        }
        _ => {
            issues.push(ValidationIssue {
                severity: ValidationSeverity::Error,
                parameter: AUTHENTICATOR.into(),
                message: format!(
                    "Invalid authenticator '{authenticator}'. {}",
                    crate::config::AUTHENTICATOR_ALLOWED_VALUES
                ),
                code: ValidationCode::InvalidValue,
            });
        }
    }

    // --- ConflictingParameters: enable_dpop_bound_session + authenticator ---
    let binds_to_dpop_key = !has_session_token
        && matches!(
            auth_upper.as_str(),
            "SNOWFLAKE_JWT"
                | "WORKLOAD_IDENTITY"
                | "OAUTH"
                | "OAUTH_AUTHORIZATION_CODE"
                | "OAUTH_CLIENT_CREDENTIALS"
        );
    if settings
        .get_bool(ENABLE_DPOP_BOUND_SESSION)
        .unwrap_or(false)
        && !binds_to_dpop_key
    {
        issues.push(ValidationIssue {
            severity: ValidationSeverity::Error,
            parameter: ENABLE_DPOP_BOUND_SESSION.into(),
            message: format!("'{ENABLE_DPOP_BOUND_SESSION}' {DPOP_BOUND_SESSION_REQUIREMENT}"),
            code: ValidationCode::ConflictingParameters,
        });
    }

    // --- MissingRequired: host (when server_url is absent) ---
    if settings.get_string(SERVER_URL).is_none() && settings.get_string(HOST).is_none() {
        issues.push(ValidationIssue {
            severity: ValidationSeverity::Error,
            parameter: HOST.into(),
            message: "Missing required parameter 'host' (or 'server_url')".into(),
            code: ValidationCode::MissingRequired,
        });
    }

    // --- ConflictingParameters: ssl + protocol ---
    if settings.get_bool(SSL).is_some() && settings.get_string(PROTOCOL).is_some() {
        issues.push(ValidationIssue {
            severity: ValidationSeverity::Error,
            parameter: SSL.into(),
            message: "Both 'ssl' and 'protocol' are set. Please provide only one.".into(),
            code: ValidationCode::ConflictingParameters,
        });
    }

    // --- InvalidValue: protocol ---
    if let Some(protocol) = settings.get_string(PROTOCOL)
        && protocol != "http"
        && protocol != "https"
    {
        issues.push(ValidationIssue {
            severity: ValidationSeverity::Error,
            parameter: PROTOCOL.into(),
            message: format!("Invalid protocol '{protocol}'. Allowed values: 'http', 'https'"),
            code: ValidationCode::InvalidValue,
        });
    }

    // --- InvalidValue: crl_check_mode ---
    // TODO: make matching case-insensitive (e.g. "disabled", "Enabled")
    if let Some(mode) = settings.get_string(CRL_CHECK_MODE) {
        let valid = ["DISABLED", "ENABLED", "ADVISORY", "0", "1", "2"];
        if !valid.contains(&mode.as_str()) {
            issues.push(ValidationIssue {
                severity: ValidationSeverity::Error,
                parameter: CRL_CHECK_MODE.into(),
                message: format!(
                    "Invalid crl_check_mode '{mode}'. Allowed: DISABLED, ENABLED, ADVISORY, 0, 1, 2"
                ),
                code: ValidationCode::InvalidValue,
            });
        }
    }

    // --- InvalidValue / ConflictingParameters: min_tls_version / max_tls_version ---
    // Reuse the canonical parser so the accepted spellings can't drift from
    // `TlsConfig::from_settings` (design-discipline rule 2). Each bad value is
    // reported independently, then the [min, max] ordering, upholding this
    // function's "collect ALL errors" contract.
    let parse_tls = |key: crate::config::ParamKey| {
        settings
            .get_string(key)
            .map(|v| (v.clone(), TlsVersion::parse(&v, key)))
    };
    let min_parsed = parse_tls(MIN_TLS_VERSION);
    let max_parsed = parse_tls(MAX_TLS_VERSION);
    for (key, parsed) in [
        (MIN_TLS_VERSION, &min_parsed),
        (MAX_TLS_VERSION, &max_parsed),
    ] {
        if let Some((raw, Err(err))) = parsed {
            issues.push(ValidationIssue {
                severity: ValidationSeverity::Error,
                parameter: key.into(),
                message: format!("Invalid {key} '{raw}': {err}"),
                code: ValidationCode::InvalidValue,
            });
        }
    }
    if let (Some((_, Ok(min))), Some((_, Ok(max)))) = (&min_parsed, &max_parsed)
        && min > max
    {
        issues.push(ValidationIssue {
            severity: ValidationSeverity::Error,
            parameter: MAX_TLS_VERSION.into(),
            message: format!(
                "max_tls_version ({}) must be at least min_tls_version ({})",
                max.label(),
                min.label()
            ),
            code: ValidationCode::ConflictingParameters,
        });
    }

    // --- ConflictingParameters: private_key + private_key_file ---
    let has_pk = settings.get(PRIVATE_KEY).is_some();
    let has_pk_file = settings.get_string(PRIVATE_KEY_FILE).is_some();
    if has_pk && has_pk_file {
        issues.push(ValidationIssue {
            severity: ValidationSeverity::Error,
            parameter: PRIVATE_KEY.into(),
            message: "Both 'private_key' and 'private_key_file' are set. Please provide only one."
                .into(),
            code: ValidationCode::ConflictingParameters,
        });
    }

    // --- ConflictingWifParameters: WIF-only params are ignored without WORKLOAD_IDENTITY ---
    if !matches!(auth_upper.as_str(), "WORKLOAD_IDENTITY") {
        let ignored_wif_param = |param: crate::config::ParamKey| ValidationIssue {
            severity: ValidationSeverity::Warning,
            parameter: param.into(),
            message: format!("{param} is ignored because authenticator is not WORKLOAD_IDENTITY"),
            code: ValidationCode::ConflictingWifParameters,
        };
        for param in [
            WORKLOAD_IDENTITY_PROVIDER,
            WORKLOAD_IDENTITY_ENTRA_RESOURCE,
            WORKLOAD_IDENTITY_AZURE_CLIENT_ID,
            WORKLOAD_IDENTITY_IMPERSONATION_PATH,
            WIF_HOST,
        ] {
            if non_empty_string(settings, param).is_some() {
                issues.push(ignored_wif_param(param));
            }
        }
        if settings.get_bool_or(WORKLOAD_IDENTITY_AWS_USE_OUTBOUND_TOKEN, false) {
            issues.push(ignored_wif_param(WORKLOAD_IDENTITY_AWS_USE_OUTBOUND_TOKEN));
        }
    }

    // --- UnknownParameter: keys not in ParamRegistry ---
    let registry = crate::config::param_registry::registry();
    for key in settings.keys() {
        if registry.is_known(key) {
            continue;
        }
        if unsupported_aws_external_id(settings, key) {
            issues.push(ValidationIssue {
                severity: ValidationSeverity::Error,
                parameter: key.clone(),
                message: "Connection property workloadIdentityAwsExternalId is not enabled".into(),
                code: ValidationCode::InvalidValue,
            });
            continue;
        }
        issues.push(ValidationIssue {
            severity: ValidationSeverity::Warning,
            parameter: key.clone(),
            message: format!("Unknown parameter '{key}'"),
            code: ValidationCode::UnknownParameter,
        });
    }

    issues
}

// ---------------------------------------------------------------------------
// Unit tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{ParamKey, param_names};
    use crate::crl::config::CertRevocationCheckMode;

    const OAUTH_URL_PARAMS: [ParamKey; 3] = [
        param_names::OAUTH_AUTHORIZATION_URL,
        param_names::OAUTH_TOKEN_REQUEST_URL,
        param_names::OAUTH_REDIRECT_URI,
    ];

    fn settings_from(pairs: &[(ParamKey, Setting)]) -> ParamStore {
        let mut settings = ParamStore::with_registry_defaults();
        for (key, value) in pairs {
            settings.insert(*key, value.clone());
        }
        settings
    }

    fn minimal_password_settings() -> ParamStore {
        settings_from(&[
            (param_names::ACCOUNT, Setting::String("myaccount".into())),
            (param_names::USER, Setting::String("myuser".into())),
            (param_names::PASSWORD, Setting::String("mypassword".into())),
            (
                param_names::HOST,
                Setting::String("myaccount.snowflakecomputing.com".into()),
            ),
        ])
    }

    fn minimal_mfa_settings() -> ParamStore {
        let mut settings = minimal_password_settings();
        settings.insert(
            param_names::AUTHENTICATOR,
            Setting::String("USERNAME_PASSWORD_MFA".into()),
        );
        settings
    }

    /// The Python wrapper's `AuthenticatorType` source file, embedded at compile
    /// time so the test below reads the values Python actually ships rather than a
    /// copy of them. A move or rename breaks the build, which is the intent.
    const PYTHON_AUTHENTICATOR_TYPE_SRC: &str =
        include_str!("../../../python/src/snowflake/connector/_internal/authenticator_type.py");

    /// Pull the enum member values out of the embedded Python source, i.e. the
    /// `"SNOWFLAKE"` in `DEFAULT = "SNOWFLAKE"`.
    fn python_authenticator_values() -> Vec<String> {
        PYTHON_AUTHENTICATOR_TYPE_SRC
            .lines()
            .filter_map(|line| {
                let (name, rest) = line.trim().split_once(" = \"")?;
                let value = rest.strip_suffix('"')?;
                // Enum members only: SCREAMING_SNAKE name, uppercase value. Keeps
                // prose in the module docstring from being picked up.
                let ident = |s: &str| {
                    !s.is_empty() && s.chars().all(|c| c.is_ascii_uppercase() || c == '_')
                };
                (ident(name) && ident(value)).then(|| value.to_string())
            })
            .collect()
    }

    /// Every authenticator spelling the Python wrapper exposes must be one this
    /// parser recognises.
    ///
    /// Those constants (`snowflake.connector.network.*_AUTHENTICATOR`, and
    /// `constants.AuthenticatorType` which they are built from) are *inputs*: a
    /// caller reads one and hands it straight back as `authenticator=`. A value
    /// Python advertises but this parser rejects is a broken round trip — the
    /// wrapper offering an option the driver refuses.
    ///
    /// The Python list is hand-maintained; this test is what keeps it honest, by
    /// reading the real file and running the real parser. It is deliberately
    /// one-directional: the parser also accepts spellings Python does not expose
    /// (`""` and `"SNOWFLAKE_PASSWORD"` for password auth, `https://` URLs for
    /// native Okta SSO), and that is fine. Only the reverse is a bug.
    ///
    /// Tolerant of every error except the one meaning "I do not know this
    /// authenticator": most of these flows need credentials this test does not
    /// supply, so a missing-parameter error still proves the spelling was
    /// recognised.
    ///
    /// Note `config::rest_parameters` has a parallel match over the same strings
    /// for the non-`ParamStore` path, which this does not cover.
    #[test]
    fn recognises_every_authenticator_spelling_exposed_to_python() {
        let values = python_authenticator_values();

        // If the Python file's shape changes, fail loudly rather than silently
        // verifying an empty list.
        assert!(
            values.len() >= 9,
            "expected at least 9 authenticator values in authenticator_type.py, extracted {:?} \
             — has the file's shape changed?",
            values
        );

        for value in &values {
            let settings = settings_from(&[
                (param_names::ACCOUNT, Setting::String("myaccount".into())),
                (param_names::USER, Setting::String("myuser".into())),
                (param_names::AUTHENTICATOR, Setting::String(value.clone())),
            ]);

            match build_auth_config(&settings, DefaultAuthenticator::default()) {
                Ok(_) => {}
                Err(ConfigError::InvalidParameterValue {
                    ref parameter,
                    ref value,
                    ..
                }) if parameter == param_names::AUTHENTICATOR.as_str() => panic!(
                    "the connection-config parser does not recognise `{value}`, but the Python \
                     wrapper exposes it as an authenticator constant. Either teach the parser \
                     this spelling, or drop it from _internal/authenticator_type.py."
                ),
                Err(_) => {}
            }
        }
    }

    // -- ConnectionConfig::build tests --

    #[test]
    fn build_minimal_password_auth_succeeds() {
        let settings = minimal_password_settings();
        let config = ConnectionConfig::build(&settings).unwrap();

        assert_eq!(config.server.account, "myaccount");
        assert!(
            config
                .server
                .server_url
                .contains("myaccount.snowflakecomputing.com")
        );
        match &config.auth {
            AuthConfig::Password { user, password, .. } => {
                assert_eq!(user, "myuser");
                assert_eq!(password.reveal(), "mypassword");
            }
            _ => panic!("Expected Password auth"),
        }
        assert_eq!(config.session.database, None);
        assert!(config.tls.verify_hostname);
    }

    #[test]
    fn build_password_auth_does_not_open_token_file_path() {
        let mut settings = minimal_password_settings();
        settings.insert(
            param_names::AUTHENTICATOR,
            Setting::String("SNOWFLAKE".into()),
        );
        settings.insert(
            param_names::TOKEN_FILE_PATH,
            Setting::String("/no/such/pat-token-file".into()),
        );

        let config = ConnectionConfig::build(&settings).unwrap();
        match &config.auth {
            AuthConfig::Password { user, password, .. } => {
                assert_eq!(user, "myuser");
                assert_eq!(password.reveal(), "mypassword");
            }
            other => panic!("Expected Password auth, got {other:?}"),
        }
    }

    #[test]
    fn build_missing_account_fails() {
        let settings = settings_from(&[
            (param_names::USER, Setting::String("u".into())),
            (param_names::PASSWORD, Setting::String("p".into())),
            (param_names::HOST, Setting::String("h.com".into())),
        ]);
        let err = ConnectionConfig::build(&settings).unwrap_err();
        match err {
            ConfigError::Validation { ref issues, .. } => {
                assert!(
                    issues
                        .iter()
                        .any(|i| i.parameter == param_names::ACCOUNT.as_str()
                            && i.code == ValidationCode::MissingRequired),
                    "Expected MissingRequired for 'account', got: {issues:?}"
                );
            }
            other => panic!("Expected Validation, got: {other}"),
        }
    }

    #[test]
    fn build_empty_account_fails() {
        let settings = settings_from(&[
            (param_names::ACCOUNT, Setting::String(String::new())),
            (param_names::USER, Setting::String("u".into())),
            (param_names::PASSWORD, Setting::String("p".into())),
            (param_names::HOST, Setting::String("h.com".into())),
        ]);
        let err = ConnectionConfig::build(&settings).unwrap_err();
        match err {
            ConfigError::Validation { ref issues, .. } => {
                assert!(
                    issues
                        .iter()
                        .any(|i| i.parameter == param_names::ACCOUNT.as_str()
                            && i.code == ValidationCode::MissingRequired
                            && i.message == "Missing required parameter 'account'"),
                    "Expected MissingRequired for empty 'account', got: {issues:?}"
                );
            }
            other => panic!("Expected Validation, got: {other}"),
        }
    }

    #[test]
    fn build_server_url_from_host_port_protocol() {
        let settings = settings_from(&[
            (param_names::ACCOUNT, Setting::String("acct".into())),
            (param_names::USER, Setting::String("u".into())),
            (param_names::PASSWORD, Setting::String("p".into())),
            (param_names::HOST, Setting::String("myhost.com".into())),
            (param_names::PORT, Setting::Int(8443)),
            (param_names::PROTOCOL, Setting::String("https".into())),
        ]);
        let config = ConnectionConfig::build(&settings).unwrap();
        assert_eq!(config.server.server_url, "https://myhost.com:8443");
    }

    #[test]
    fn build_server_url_direct_override() {
        let settings = settings_from(&[
            (param_names::ACCOUNT, Setting::String("acct".into())),
            (param_names::USER, Setting::String("u".into())),
            (param_names::PASSWORD, Setting::String("p".into())),
            (
                param_names::SERVER_URL,
                Setting::String("https://custom.url".into()),
            ),
        ]);
        let config = ConnectionConfig::build(&settings).unwrap();
        assert_eq!(config.server.server_url, "https://custom.url");
    }

    #[test]
    fn build_server_url_from_ssl_true() {
        let settings = settings_from(&[
            (param_names::ACCOUNT, Setting::String("acct".into())),
            (param_names::USER, Setting::String("u".into())),
            (param_names::PASSWORD, Setting::String("p".into())),
            (param_names::HOST, Setting::String("myhost.com".into())),
            (param_names::SSL, Setting::Bool(true)),
        ]);
        let config = ConnectionConfig::build(&settings).unwrap();
        assert_eq!(config.server.server_url, "https://myhost.com");
    }

    #[test]
    fn build_server_url_from_ssl_false() {
        let settings = settings_from(&[
            (param_names::ACCOUNT, Setting::String("acct".into())),
            (param_names::USER, Setting::String("u".into())),
            (param_names::PASSWORD, Setting::String("p".into())),
            (param_names::HOST, Setting::String("myhost.com".into())),
            (param_names::SSL, Setting::Bool(false)),
        ]);
        let config = ConnectionConfig::build(&settings).unwrap();
        assert_eq!(config.server.server_url, "http://myhost.com");
    }

    #[test]
    fn build_server_url_ssl_and_protocol_conflict() {
        let settings = settings_from(&[
            (param_names::ACCOUNT, Setting::String("acct".into())),
            (param_names::USER, Setting::String("u".into())),
            (param_names::PASSWORD, Setting::String("p".into())),
            (param_names::HOST, Setting::String("myhost.com".into())),
            (param_names::PROTOCOL, Setting::String("http".into())),
            (param_names::SSL, Setting::Bool(true)),
        ]);
        let err = ConnectionConfig::build(&settings).unwrap_err();
        match err {
            ConfigError::Validation { ref issues, .. } => {
                assert!(
                    issues
                        .iter()
                        .any(|i| i.code == ValidationCode::ConflictingParameters
                            && i.parameter == param_names::SSL.as_str()),
                    "Expected ConflictingParameters for ssl + protocol, got: {issues:?}"
                );
            }
            other => panic!("Expected Validation, got: {other}"),
        }
    }

    #[test]
    fn build_proxy_config_empty_by_default() {
        let settings = minimal_password_settings();
        let config = ConnectionConfig::build(&settings).unwrap();
        assert!(config.proxy.host.is_none());
        assert!(config.proxy.port.is_none());
        assert!(config.proxy.user.is_none());
        assert!(config.proxy.password.is_none());
        assert!(config.proxy.no_proxy.is_none());
        assert!(!config.proxy.is_explicit());
    }

    #[test]
    fn build_proxy_config_populated() {
        let mut settings = minimal_password_settings();
        settings.insert(
            param_names::PROXY_HOST,
            Setting::String("proxy.example.com".into()),
        );
        settings.insert(param_names::PROXY_PORT, Setting::Int(8080));
        settings.insert(param_names::PROXY_USER, Setting::String("puser".into()));
        settings.insert(param_names::PROXY_PASSWORD, Setting::String("ppass".into()));
        settings.insert(
            param_names::NO_PROXY,
            Setting::String("internal.example.com,*.local".into()),
        );

        let config = ConnectionConfig::build(&settings).unwrap();
        assert_eq!(config.proxy.host.as_deref(), Some("proxy.example.com"));
        assert_eq!(config.proxy.port, Some(8080));
        assert_eq!(config.proxy.user.as_deref(), Some("puser"));
        assert_eq!(
            config
                .proxy
                .password
                .as_ref()
                .map(|p| p.reveal().to_string()),
            Some("ppass".to_string())
        );
        assert_eq!(
            config.proxy.no_proxy.as_deref(),
            Some("internal.example.com,*.local")
        );
        assert!(config.proxy.is_explicit());
    }

    #[test]
    fn build_proxy_config_port_from_string() {
        // Per ParamStore::get_int, string values like `proxy_port = "8080"` from
        // TOML or DSN strings are coerced to ints. Verify that path works.
        let mut settings = minimal_password_settings();
        settings.insert(
            param_names::PROXY_HOST,
            Setting::String("p.example.com".into()),
        );
        settings.insert(param_names::PROXY_PORT, Setting::String("8080".into()));
        let config = ConnectionConfig::build(&settings).unwrap();
        assert_eq!(config.proxy.port, Some(8080));
    }

    #[test]
    fn build_proxy_config_from_legacy_url_form() {
        // `PROXY=user:pass@host:port` (legacy ODBC) is parsed into the
        // typed fields.
        let mut settings = minimal_password_settings();
        settings.insert(
            param_names::PROXY,
            Setting::String("http://puser:ppass@proxy.example.com:8080".into()),
        );
        let config = ConnectionConfig::build(&settings).unwrap();
        assert_eq!(config.proxy.host.as_deref(), Some("proxy.example.com"));
        assert_eq!(config.proxy.port, Some(8080));
        assert_eq!(config.proxy.user.as_deref(), Some("puser"));
        assert_eq!(
            config
                .proxy
                .password
                .as_ref()
                .map(|p| p.reveal().to_string()),
            Some("ppass".to_string())
        );
    }

    #[test]
    fn build_proxy_config_url_without_scheme_defaults_to_http() {
        let mut settings = minimal_password_settings();
        settings.insert(
            param_names::PROXY,
            Setting::String("proxy.example.com:3128".into()),
        );
        let config = ConnectionConfig::build(&settings).unwrap();
        assert_eq!(config.proxy.host.as_deref(), Some("proxy.example.com"));
        assert_eq!(config.proxy.port, Some(3128));
        assert_eq!(config.proxy.scheme.as_str(), "http");
    }

    #[test]
    fn build_proxy_config_preserves_https_scheme() {
        let mut settings = minimal_password_settings();
        settings.insert(
            param_names::PROXY,
            Setting::String("https://proxy.example.com:8443".into()),
        );
        let config = ConnectionConfig::build(&settings).unwrap();
        assert_eq!(config.proxy.host.as_deref(), Some("proxy.example.com"));
        assert_eq!(config.proxy.port, Some(8443));
        assert_eq!(config.proxy.scheme.as_str(), "https");
    }

    #[test]
    fn build_proxy_config_proxy_scheme_field() {
        let mut settings = minimal_password_settings();
        settings.insert(
            param_names::PROXY_HOST,
            Setting::String("p.example.com".into()),
        );
        settings.insert(param_names::PROXY_PORT, Setting::Int(8443));
        settings.insert(param_names::PROXY_SCHEME, Setting::String("https".into()));
        let config = ConnectionConfig::build(&settings).unwrap();
        assert_eq!(config.proxy.scheme.as_str(), "https");
    }

    #[test]
    fn build_proxy_config_individual_fields_override_url() {
        // When both forms are set, individual fields override the matching
        // URL components per-field. Customer can use the URL for host:port
        // and override only the password from a more secure source.
        let mut settings = minimal_password_settings();
        settings.insert(
            param_names::PROXY,
            Setting::String("http://urluser:urlpass@url.example.com:1111".into()),
        );
        settings.insert(
            param_names::PROXY_PASSWORD,
            Setting::String("override_pass".into()),
        );
        let config = ConnectionConfig::build(&settings).unwrap();
        // host/port/user from URL kept; password overridden.
        assert_eq!(config.proxy.host.as_deref(), Some("url.example.com"));
        assert_eq!(config.proxy.port, Some(1111));
        assert_eq!(config.proxy.user.as_deref(), Some("urluser"));
        assert_eq!(
            config
                .proxy
                .password
                .as_ref()
                .map(|p| p.reveal().to_string()),
            Some("override_pass".to_string())
        );
    }

    #[test]
    fn build_proxy_config_url_percent_decodes_credentials() {
        // Round-trip the canonical encoding: user@corp / p:a/ss@1.
        let mut settings = minimal_password_settings();
        settings.insert(
            param_names::PROXY,
            Setting::String("http://user%40corp:p%3Aa%2Fss%401@proxy.example.com:8080".into()),
        );
        let config = ConnectionConfig::build(&settings).unwrap();
        assert_eq!(config.proxy.user.as_deref(), Some("user@corp"));
        assert_eq!(
            config
                .proxy
                .password
                .as_ref()
                .map(|p| p.reveal().to_string()),
            Some("p:a/ss@1".to_string())
        );
    }

    #[test]
    fn build_proxy_config_use_proxy_env_default_false() {
        let settings = minimal_password_settings();
        let config = ConnectionConfig::build(&settings).unwrap();
        assert!(!config.proxy.use_proxy_env);
        assert!(config.proxy.allow_empty_proxy);
        assert!(!config.proxy.explicitly_disabled);
    }

    #[test]
    fn build_proxy_config_use_proxy_env_opt_in() {
        let mut settings = minimal_password_settings();
        settings.insert(param_names::USE_PROXY_ENV, Setting::Bool(true));
        let config = ConnectionConfig::build(&settings).unwrap();
        assert!(config.proxy.use_proxy_env);
    }

    #[test]
    fn build_proxy_config_empty_proxy_with_allow_empty_proxy_disables() {
        // Legacy ODBC AllowEmptyProxy=true: PROXY="" → explicitly disable.
        let mut settings = minimal_password_settings();
        settings.insert(param_names::PROXY, Setting::String("".into()));
        let config = ConnectionConfig::build(&settings).unwrap();
        assert!(config.proxy.host.is_none());
        assert!(config.proxy.explicitly_disabled);
    }

    #[test]
    fn build_proxy_config_empty_proxy_when_disallowed_is_ignored() {
        let mut settings = minimal_password_settings();
        settings.insert(param_names::PROXY, Setting::String("".into()));
        settings.insert(param_names::ALLOW_EMPTY_PROXY, Setting::Bool(false));
        let config = ConnectionConfig::build(&settings).unwrap();
        assert!(!config.proxy.explicitly_disabled);
    }

    #[test]
    fn build_proxy_config_via_uppercase_alias() {
        // ODBC DSN strings deliver UPPERCASE keys; verify the registry alias
        // resolves them. Note: param_registry resolves canonical keys, but
        // ParamStore uses canonical names. This test inserts the canonical
        // forms (which the registry would have resolved aliases to upstream).
        let mut settings = minimal_password_settings();
        settings.insert(
            param_names::PROXY_HOST,
            Setting::String("p.example.com".into()),
        );
        settings.insert(param_names::PROXY_PORT, Setting::Int(3128));
        let config = ConnectionConfig::build(&settings).unwrap();
        assert_eq!(config.proxy.host.as_deref(), Some("p.example.com"));
        assert_eq!(config.proxy.port, Some(3128));
    }

    #[test]
    fn build_session_context_populated() {
        let mut settings = minimal_password_settings();
        settings.insert(param_names::DATABASE, Setting::String("mydb".into()));
        settings.insert(param_names::SCHEMA, Setting::String("myschema".into()));
        settings.insert(param_names::WAREHOUSE, Setting::String("mywh".into()));
        settings.insert(param_names::ROLE, Setting::String("myrole".into()));

        let config = ConnectionConfig::build(&settings).unwrap();
        assert_eq!(config.session.database.as_deref(), Some("mydb"));
        assert_eq!(config.session.schema.as_deref(), Some("myschema"));
        assert_eq!(config.session.warehouse.as_deref(), Some("mywh"));
        assert_eq!(config.session.role.as_deref(), Some("myrole"));
    }

    #[cfg(not(feature = "fips"))]
    #[test]
    fn build_tls_booleans_from_bool_setting() {
        let mut settings = minimal_password_settings();
        settings.insert(param_names::VERIFY_HOSTNAME, Setting::Bool(false));
        settings.insert(param_names::VERIFY_CERTIFICATES, Setting::Bool(false));

        let config = ConnectionConfig::build(&settings).unwrap();
        assert!(!config.tls.verify_hostname);
        assert!(!config.tls.verify_certificates);
    }

    #[test]
    fn build_tls_booleans_from_string_fallback() {
        let mut settings = minimal_password_settings();
        settings.insert(
            param_names::VERIFY_HOSTNAME,
            Setting::String("false".into()),
        );
        settings.insert(
            param_names::VERIFY_CERTIFICATES,
            Setting::String("true".into()),
        );

        let config = ConnectionConfig::build(&settings).unwrap();
        assert!(!config.tls.verify_hostname);
        assert!(config.tls.verify_certificates);
    }

    #[cfg(not(feature = "fips"))]
    #[test]
    fn tls_skip_verify_disables_both_checks() {
        let mut settings = minimal_password_settings();
        settings.insert(param_names::TLS_SKIP_VERIFY, Setting::Bool(true));

        let config = ConnectionConfig::build(&settings).unwrap();
        assert!(!config.tls.verify_hostname);
        assert!(!config.tls.verify_certificates);
    }

    #[cfg(not(feature = "fips"))]
    #[test]
    fn tls_skip_verify_overrides_individual_verify_flags() {
        let mut settings = minimal_password_settings();
        settings.insert(param_names::TLS_SKIP_VERIFY, Setting::Bool(true));
        settings.insert(param_names::VERIFY_HOSTNAME, Setting::Bool(true));
        settings.insert(param_names::VERIFY_CERTIFICATES, Setting::Bool(true));

        let config = ConnectionConfig::build(&settings).unwrap();
        assert!(!config.tls.verify_hostname);
        assert!(!config.tls.verify_certificates);
    }

    #[cfg(not(feature = "fips"))]
    #[test]
    fn tls_skip_verify_canonicalizes_from_any_case_and_disables_verification() {
        use crate::config::param_registry::{param_names, registry};

        for raw_key in ["tls_skip_verify", "TLS_SKIP_VERIFY", "Tls_Skip_Verify"] {
            let canonical = registry()
                .resolve(raw_key)
                .unwrap_or_else(|| panic!("{raw_key} should resolve"))
                .canonical_name;
            assert_eq!(canonical, param_names::TLS_SKIP_VERIFY);

            let mut settings = minimal_password_settings();
            settings.insert(canonical, Setting::Bool(true));

            let config = ConnectionConfig::build(&settings).unwrap();
            assert!(
                !config.tls.verify_hostname,
                "{raw_key} should disable hostname check"
            );
            assert!(
                !config.tls.verify_certificates,
                "{raw_key} should disable cert check"
            );
        }
    }

    #[cfg(not(feature = "fips"))]
    #[test]
    fn tls_skip_verify_bypasses_crl_even_when_crl_check_mode_enabled() {
        // Locks the registry description's CRL claim against drift: tls_skip_verify forces
        // verify_certificates=false, and create_tls_client_with_config (tls/client.rs) then
        // early-returns an insecure client without installing the CRL verifier — so CRL is
        // bypassed even at crl_check_mode=ENABLED. The mode itself is left intact, just unused.
        let mut settings = minimal_password_settings();
        settings.insert(param_names::TLS_SKIP_VERIFY, Setting::Bool(true));
        settings.insert(
            param_names::CRL_CHECK_MODE,
            Setting::String("ENABLED".into()),
        );

        let config = ConnectionConfig::build(&settings).unwrap();
        assert!(!config.tls.verify_certificates);
        assert!(!config.tls.verify_hostname);
        assert!(matches!(
            config.tls.crl_config.check_mode,
            CertRevocationCheckMode::Enabled
        ));
    }

    #[test]
    fn build_pat_auth() {
        let settings = settings_from(&[
            (param_names::ACCOUNT, Setting::String("acct".into())),
            (param_names::USER, Setting::String("u".into())),
            (param_names::TOKEN, Setting::String("tok123".into())),
            (
                param_names::AUTHENTICATOR,
                Setting::String("PROGRAMMATIC_ACCESS_TOKEN".into()),
            ),
            (param_names::HOST, Setting::String("h.com".into())),
        ]);
        let config = ConnectionConfig::build(&settings).unwrap();
        match &config.auth {
            AuthConfig::Pat { user, token } => {
                assert_eq!(user, "u");
                assert_eq!(token.reveal(), "tok123");
            }
            _ => panic!("Expected Pat auth"),
        }
    }

    #[test]
    fn build_pat_auth_from_token_file_path() {
        use std::io::Write;

        let mut token_file = tempfile::NamedTempFile::new().expect("temp token file");
        token_file
            .write_all(b"file-pat-token\n")
            .expect("write token");
        token_file.flush().expect("flush token");

        let settings = settings_from(&[
            (param_names::ACCOUNT, Setting::String("acct".into())),
            (param_names::USER, Setting::String("u".into())),
            (
                param_names::TOKEN_FILE_PATH,
                Setting::String(token_file.path().to_str().unwrap().into()),
            ),
            (
                param_names::AUTHENTICATOR,
                Setting::String("PROGRAMMATIC_ACCESS_TOKEN".into()),
            ),
            (param_names::HOST, Setting::String("h.com".into())),
        ]);
        let config = ConnectionConfig::build(&settings).unwrap();
        match &config.auth {
            AuthConfig::Pat { user, token } => {
                assert_eq!(user, "u");
                assert_eq!(token.reveal(), "file-pat-token");
            }
            other => panic!("Expected Pat auth, got {other:?}"),
        }
    }

    #[test]
    fn validate_pat_token_file_path_satisfies_token_requirement() {
        let settings = settings_from(&[
            (param_names::ACCOUNT, Setting::String("acct".into())),
            (param_names::USER, Setting::String("u".into())),
            (
                param_names::TOKEN_FILE_PATH,
                Setting::String("/path/to/pat.token".into()),
            ),
            (
                param_names::AUTHENTICATOR,
                Setting::String("PROGRAMMATIC_ACCESS_TOKEN".into()),
            ),
            (param_names::HOST, Setting::String("h.com".into())),
        ]);
        let issues = validate_settings(&settings);
        assert!(
            !issues
                .iter()
                .any(|issue| issue.code == ValidationCode::MissingRequired),
            "token_file_path should satisfy the PAT token requirement, got: {issues:?}"
        );
        assert!(
            !issues
                .iter()
                .any(|issue| issue.code == ValidationCode::UnknownParameter
                    && issue.parameter == param_names::TOKEN_FILE_PATH.as_str()),
            "token_file_path should be a known parameter, got: {issues:?}"
        );
    }

    #[test]
    fn build_session_token_auth_without_user_succeeds() {
        // session_token + master_token bypass the user/password requirement;
        // no --user flag is needed (mirrors snowflake-cli's --session-token usage).
        let settings = settings_from(&[
            (param_names::ACCOUNT, Setting::String("acct".into())),
            (
                param_names::HOST,
                Setting::String("acct.snowflakecomputing.com".into()),
            ),
            (
                param_names::SESSION_TOKEN,
                Setting::String("sess_tok".into()),
            ),
            (
                param_names::MASTER_TOKEN,
                Setting::String("mstr_tok".into()),
            ),
        ]);
        let config = ConnectionConfig::build(&settings).unwrap();
        match &config.auth {
            AuthConfig::SessionToken {
                session_token,
                master_token,
                ..
            } => {
                assert_eq!(session_token.reveal(), "sess_tok");
                assert_eq!(master_token.reveal(), "mstr_tok");
            }
            _ => panic!("Expected SessionToken auth"),
        }
    }

    #[test]
    fn build_session_token_auth_with_user_succeeds() {
        // user is accepted but not required for session token auth.
        let settings = settings_from(&[
            (param_names::ACCOUNT, Setting::String("acct".into())),
            (
                param_names::HOST,
                Setting::String("acct.snowflakecomputing.com".into()),
            ),
            (param_names::USER, Setting::String("alice".into())),
            (
                param_names::SESSION_TOKEN,
                Setting::String("sess_tok".into()),
            ),
            (
                param_names::MASTER_TOKEN,
                Setting::String("mstr_tok".into()),
            ),
        ]);
        let config = ConnectionConfig::build(&settings).unwrap();
        assert!(matches!(config.auth, AuthConfig::SessionToken { .. }));
    }

    #[test]
    fn build_password_auth_with_snowflake_lowercase() {
        let settings = settings_from(&[
            (param_names::ACCOUNT, Setting::String("acct".into())),
            (param_names::USER, Setting::String("u".into())),
            (param_names::PASSWORD, Setting::String("p".into())),
            (
                param_names::AUTHENTICATOR,
                Setting::String("snowflake".into()),
            ),
            (param_names::HOST, Setting::String("h.com".into())),
        ]);
        let config = ConnectionConfig::build(&settings).unwrap();
        match &config.auth {
            AuthConfig::Password { user, password, .. } => {
                assert_eq!(user, "u");
                assert_eq!(password.reveal(), "p");
            }
            _ => panic!("Expected Password auth for 'snowflake' authenticator"),
        }
    }

    #[test]
    fn build_password_auth_with_snowflake_mixed_case() {
        let settings = settings_from(&[
            (param_names::ACCOUNT, Setting::String("acct".into())),
            (param_names::USER, Setting::String("u".into())),
            (param_names::PASSWORD, Setting::String("p".into())),
            (
                param_names::AUTHENTICATOR,
                Setting::String("Snowflake".into()),
            ),
            (param_names::HOST, Setting::String("h.com".into())),
        ]);
        let config = ConnectionConfig::build(&settings).unwrap();
        match &config.auth {
            AuthConfig::Password { .. } => {}
            _ => panic!("Expected Password auth for 'Snowflake' authenticator"),
        }
    }

    #[test]
    fn build_password_auth_with_snowflake_password_lowercase() {
        let settings = settings_from(&[
            (param_names::ACCOUNT, Setting::String("acct".into())),
            (param_names::USER, Setting::String("u".into())),
            (param_names::PASSWORD, Setting::String("p".into())),
            (
                param_names::AUTHENTICATOR,
                Setting::String("snowflake_password".into()),
            ),
            (param_names::HOST, Setting::String("h.com".into())),
        ]);
        let config = ConnectionConfig::build(&settings).unwrap();
        match &config.auth {
            AuthConfig::Password { .. } => {}
            _ => panic!("Expected Password auth for 'snowflake_password' authenticator"),
        }
    }

    #[test]
    fn build_pat_auth_case_insensitive() {
        let settings = settings_from(&[
            (param_names::ACCOUNT, Setting::String("acct".into())),
            (param_names::USER, Setting::String("u".into())),
            (param_names::TOKEN, Setting::String("tok123".into())),
            (
                param_names::AUTHENTICATOR,
                Setting::String("programmatic_access_token".into()),
            ),
            (param_names::HOST, Setting::String("h.com".into())),
        ]);
        let config = ConnectionConfig::build(&settings).unwrap();
        match &config.auth {
            AuthConfig::Pat { user, token } => {
                assert_eq!(user, "u");
                assert_eq!(token.reveal(), "tok123");
            }
            _ => panic!("Expected Pat auth for lowercase 'programmatic_access_token'"),
        }
    }

    #[test]
    fn build_pat_auth_mixed_case() {
        let settings = settings_from(&[
            (param_names::ACCOUNT, Setting::String("acct".into())),
            (param_names::USER, Setting::String("u".into())),
            (param_names::TOKEN, Setting::String("tok123".into())),
            (
                param_names::AUTHENTICATOR,
                Setting::String("Programmatic_Access_Token".into()),
            ),
            (param_names::HOST, Setting::String("h.com".into())),
        ]);
        let config = ConnectionConfig::build(&settings).unwrap();
        match &config.auth {
            AuthConfig::Pat { .. } => {}
            _ => panic!("Expected Pat auth for mixed-case authenticator"),
        }
    }

    #[test]
    fn build_pat_with_external_session_auth() {
        let settings = settings_from(&[
            (param_names::ACCOUNT, Setting::String("acct".into())),
            (param_names::TOKEN, Setting::String("tok123".into())),
            (
                param_names::AUTHENTICATOR,
                Setting::String("PAT_WITH_EXTERNAL_SESSION".into()),
            ),
            (
                param_names::EXTERNAL_SESSION_ID,
                Setting::String("ext-session-1".into()),
            ),
            (param_names::HOST, Setting::String("h.com".into())),
        ]);
        let config = ConnectionConfig::build(&settings).unwrap();
        match &config.auth {
            AuthConfig::PatWithExternalSession {
                user,
                token,
                external_session_id,
            } => {
                assert!(user.is_empty());
                assert_eq!(token.reveal(), "tok123");
                assert_eq!(external_session_id.reveal(), "ext-session-1");
                let debug = format!("{config:?}");
                assert!(
                    !debug.contains("ext-session-1"),
                    "external_session_id must be redacted in Debug, got {debug}"
                );
            }
            other => panic!("Expected PatWithExternalSession auth, got {other:?}"),
        }
        assert_eq!(config.session.database, None);
    }

    #[test]
    fn build_pat_with_external_session_lowercase() {
        let settings = settings_from(&[
            (param_names::ACCOUNT, Setting::String("acct".into())),
            (param_names::USER, Setting::String("u".into())),
            (param_names::TOKEN, Setting::String("tok123".into())),
            (
                param_names::AUTHENTICATOR,
                Setting::String("pat_with_external_session".into()),
            ),
            (
                param_names::EXTERNAL_SESSION_ID,
                Setting::String("ext-session-1".into()),
            ),
            (param_names::HOST, Setting::String("h.com".into())),
        ]);
        let config = ConnectionConfig::build(&settings).unwrap();
        assert!(matches!(
            config.auth,
            AuthConfig::PatWithExternalSession { .. }
        ));
    }

    #[test]
    fn validate_pat_with_external_session_missing_token_and_id() {
        let settings = settings_from(&[
            (param_names::ACCOUNT, Setting::String("acct".into())),
            (
                param_names::AUTHENTICATOR,
                Setting::String("PAT_WITH_EXTERNAL_SESSION".into()),
            ),
            (param_names::HOST, Setting::String("h.com".into())),
        ]);
        let issues = validate_settings(&settings);
        assert!(
            issues.iter().any(|i| {
                i.parameter == param_names::TOKEN.as_str()
                    && i.code == ValidationCode::MissingRequired
            }),
            "expected missing token, got {issues:?}"
        );
        assert!(
            issues.iter().any(|i| {
                i.parameter == param_names::EXTERNAL_SESSION_ID.as_str()
                    && i.code == ValidationCode::MissingRequired
            }),
            "expected missing external_session_id, got {issues:?}"
        );
    }

    #[test]
    fn validate_pat_with_external_session_header_unsafe_id() {
        let settings = settings_from(&[
            (param_names::ACCOUNT, Setting::String("acct".into())),
            (param_names::TOKEN, Setting::String("tok123".into())),
            (
                param_names::AUTHENTICATOR,
                Setting::String("PAT_WITH_EXTERNAL_SESSION".into()),
            ),
            (
                param_names::EXTERNAL_SESSION_ID,
                Setting::String("ext\nid".into()),
            ),
            (param_names::HOST, Setting::String("h.com".into())),
        ]);
        let issues = validate_settings(&settings);
        assert!(
            issues.iter().any(|i| {
                i.parameter == param_names::EXTERNAL_SESSION_ID.as_str()
                    && i.code == ValidationCode::InvalidValue
                    && !i.message.contains("ext\nid")
            }),
            "expected invalid external_session_id, got {issues:?}"
        );
        let err = build_auth_config(&settings, DefaultAuthenticator::default()).unwrap_err();
        match &err {
            ConfigError::InvalidParameterValue {
                parameter, value, ..
            } => {
                assert_eq!(parameter, param_names::EXTERNAL_SESSION_ID.as_str());
                assert_eq!(value, "****");
            }
            other => panic!("Expected InvalidParameterValue, got {other:?}"),
        }
        assert!(
            !err.to_string().contains("ext\nid"),
            "invalid external_session_id must be redacted, got {err}"
        );
    }

    #[test]
    fn build_mfa_auth_case_insensitive() {
        let settings = settings_from(&[
            (param_names::ACCOUNT, Setting::String("acct".into())),
            (param_names::USER, Setting::String("u".into())),
            (param_names::PASSWORD, Setting::String("p".into())),
            (
                param_names::AUTHENTICATOR,
                Setting::String("username_password_mfa".into()),
            ),
            (param_names::HOST, Setting::String("h.com".into())),
        ]);
        let config = ConnectionConfig::build(&settings).unwrap();
        match &config.auth {
            AuthConfig::Mfa { .. } => {}
            _ => panic!("Expected Mfa auth for lowercase 'username_password_mfa'"),
        }
    }

    #[test]
    fn jwt_timeout_reaches_login_method_with_default_and_override() {
        let pem = "-----BEGIN PRIVATE KEY-----\nMIIFake\n-----END PRIVATE KEY-----\n";
        let base = [
            (param_names::ACCOUNT, Setting::String("acct".into())),
            (param_names::USER, Setting::String("u".into())),
            (
                param_names::AUTHENTICATOR,
                Setting::String("SNOWFLAKE_JWT".into()),
            ),
            (param_names::PRIVATE_KEY, Setting::String(pem.into())),
            (param_names::HOST, Setting::String("h.com".into())),
        ];
        for (configured, expected) in [
            (None, 120),
            (Some(Setting::Int(600)), 600),
            (Some(Setting::Int(0)), 120),
            (Some(Setting::String("0".into())), 120),
        ] {
            let mut settings = settings_from(&base);
            if let Some(value) = configured {
                settings.insert(JWT_TIMEOUT, value);
            }
            let config = ConnectionConfig::build(&settings).unwrap();
            let method = login_method_from_auth_config(&config.auth);
            assert!(
                matches!(method, LoginMethod::PrivateKey { jwt_timeout_secs, .. } if jwt_timeout_secs == expected)
            );
        }
    }

    #[test]
    fn invalid_jwt_timeout_returns_validation_error() {
        for invalid in [
            Setting::Int(-1),
            Setting::String("-5".into()),
            Setting::String("1.5".into()),
            Setting::String("not-an-integer".into()),
            Setting::Bool(true),
        ] {
            let settings = settings_from(&[
                (param_names::ACCOUNT, Setting::String("acct".into())),
                (param_names::USER, Setting::String("u".into())),
                (param_names::PASSWORD, Setting::String("p".into())),
                (JWT_TIMEOUT, invalid.clone()),
            ]);
            let err = ConnectionConfig::build(&settings).unwrap_err();
            assert!(
                matches!(err, ConfigError::Validation { ref issues, .. }
                    if issues.iter().any(|issue|
                        issue.parameter == JWT_TIMEOUT.as_str()
                            && issue.code == ValidationCode::InvalidValue
                            && issue.message.contains("non-negative integer"))),
                "expected jwt_timeout validation error for {invalid:?}: {err:?}"
            );
        }
    }

    #[test]
    fn invalid_telemetry_flush_settings_return_validation_error() {
        for (parameter, invalid) in [
            (TELEMETRY_FLUSH_SIZE, Setting::Int(0)),
            (TELEMETRY_FLUSH_SIZE, Setting::Int(10_001)),
            (TELEMETRY_FLUSH_SIZE, Setting::String("many".into())),
            (TELEMETRY_FLUSH_INTERVAL_MS, Setting::Int(999)),
            (TELEMETRY_FLUSH_INTERVAL_MS, Setting::String("1.5".into())),
        ] {
            let settings = settings_from(&[
                (ParamKey::new("account"), Setting::String("acct".into())),
                (ParamKey::new("user"), Setting::String("u".into())),
                (ParamKey::new("password"), Setting::String("p".into())),
                (parameter, invalid.clone()),
            ]);
            let err = ConnectionConfig::build(&settings).unwrap_err();
            assert!(
                matches!(err, ConfigError::Validation { ref issues, .. }
                    if issues.iter().any(|issue|
                        issue.parameter == parameter.as_str()
                            && issue.code == ValidationCode::InvalidValue
                            && issue.message.contains("must be an integer from"))),
                "expected {parameter} validation error for {invalid:?}: {err:?}"
            );
        }
    }

    #[test]
    fn valid_telemetry_flush_settings_build() {
        let settings = settings_from(&[
            (ParamKey::new("account"), Setting::String("acct".into())),
            (ParamKey::new("user"), Setting::String("u".into())),
            (ParamKey::new("password"), Setting::String("p".into())),
            (ParamKey::new("host"), Setting::String("h.com".into())),
            (TELEMETRY_FLUSH_SIZE, Setting::String("50".into())),
            (TELEMETRY_FLUSH_INTERVAL_MS, Setting::Int(5_000)),
        ]);

        let config = ConnectionConfig::build(&settings).unwrap();

        assert_eq!(
            config.telemetry_flush,
            TelemetryFlushConfig {
                size: 50,
                interval: std::time::Duration::from_secs(5),
            }
        );
    }

    #[test]
    fn invalid_telemetry_flush_size_and_interval_are_both_reported() {
        let settings = settings_from(&[
            (ParamKey::new("account"), Setting::String("acct".into())),
            (ParamKey::new("user"), Setting::String("u".into())),
            (ParamKey::new("password"), Setting::String("p".into())),
            (TELEMETRY_FLUSH_SIZE, Setting::Int(0)),
            (TELEMETRY_FLUSH_INTERVAL_MS, Setting::Int(999)),
        ]);

        let flush_issues: Vec<_> = validate_settings(&settings)
            .into_iter()
            .filter(|issue| issue.message.contains("must be an integer from"))
            .map(|issue| (issue.parameter, issue.code, issue.severity))
            .collect();

        assert_eq!(
            flush_issues,
            vec![
                (
                    TELEMETRY_FLUSH_SIZE.as_str().to_string(),
                    ValidationCode::InvalidValue,
                    ValidationSeverity::Error,
                ),
                (
                    TELEMETRY_FLUSH_INTERVAL_MS.as_str().to_string(),
                    ValidationCode::InvalidValue,
                    ValidationSeverity::Error,
                ),
            ]
        );
    }

    #[test]
    fn build_jwt_auth_logs_effective_lifetime_without_the_key() {
        use std::sync::{Arc, Mutex};
        use tracing::Subscriber;
        use tracing_subscriber::Layer;
        use tracing_subscriber::layer::{Context, SubscriberExt};

        struct Capture(Arc<Mutex<Vec<String>>>);

        impl<S: Subscriber> Layer<S> for Capture {
            fn on_event(&self, event: &tracing::Event<'_>, _ctx: Context<'_, S>) {
                let mut visitor = FieldVisitor::default();
                event.record(&mut visitor);
                self.0
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .push(visitor.text);
            }
        }

        #[derive(Default)]
        struct FieldVisitor {
            text: String,
        }

        impl tracing::field::Visit for FieldVisitor {
            fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
                self.text.push_str(&format!("{}={value:?};", field.name()));
            }

            fn record_i64(&mut self, field: &tracing::field::Field, value: i64) {
                self.text.push_str(&format!("{}={value};", field.name()));
            }

            fn record_str(&mut self, field: &tracing::field::Field, value: &str) {
                self.text.push_str(&format!("{}={value};", field.name()));
            }
        }

        let events = Arc::new(Mutex::new(Vec::new()));
        let _callsite_interest = crate::logging::per_thread_callsite_interest();
        let subscriber = tracing_subscriber::registry().with(Capture(Arc::clone(&events)));
        let _guard = tracing::subscriber::set_default(subscriber);

        let pem = "\n  -----BEGIN ENCRYPTED PRIVATE KEY-----\nMIIFake\n-----END ENCRYPTED PRIVATE KEY-----\n";
        let settings = settings_from(&[
            (param_names::ACCOUNT, Setting::String("acct".into())),
            (param_names::USER, Setting::String("u".into())),
            (
                param_names::AUTHENTICATOR,
                Setting::String("SNOWFLAKE_JWT".into()),
            ),
            (param_names::PRIVATE_KEY, Setting::String(pem.into())),
            (
                param_names::PRIVATE_KEY_PASSWORD,
                Setting::String("secret".into()),
            ),
            (JWT_TIMEOUT, Setting::Int(600)),
            (param_names::HOST, Setting::String("h.com".into())),
        ]);
        ConnectionConfig::build(&settings).unwrap();

        let logged = events
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .join("\n");
        assert!(
            logged.contains("jwt_timeout_secs=600"),
            "expected the effective lifetime, got {logged}"
        );
        assert!(
            !logged.contains("MIIFake") && !logged.contains("secret"),
            "key material must stay out of the log, got {logged}"
        );
    }

    #[test]
    fn build_jwt_auth_case_insensitive() {
        let settings = settings_from(&[
            (param_names::ACCOUNT, Setting::String("acct".into())),
            (param_names::USER, Setting::String("u".into())),
            (
                param_names::AUTHENTICATOR,
                Setting::String("snowflake_jwt".into()),
            ),
            (param_names::PRIVATE_KEY, Setting::String("some_key".into())),
            (param_names::HOST, Setting::String("h.com".into())),
        ]);
        let result = ConnectionConfig::build(&settings);
        // Will fail at key parsing, but should NOT fail at authenticator recognition
        let err_msg = result.unwrap_err().to_string();
        assert!(
            !err_msg.contains("Invalid authenticator"),
            "Should recognize 'snowflake_jwt' (lowercase): {err_msg}"
        );
    }

    #[test]
    fn build_jwt_auth_accepts_plaintext_pem_private_key() {
        // Leading whitespace is ignored when detecting PEM (trim_start).
        let pem = "\n  -----BEGIN ENCRYPTED PRIVATE KEY-----\nMIIFake\n-----END ENCRYPTED PRIVATE KEY-----\n";
        let settings = settings_from(&[
            (param_names::ACCOUNT, Setting::String("acct".into())),
            (param_names::USER, Setting::String("u".into())),
            (
                param_names::AUTHENTICATOR,
                Setting::String("SNOWFLAKE_JWT".into()),
            ),
            (param_names::PRIVATE_KEY, Setting::String(pem.into())),
            (
                param_names::PRIVATE_KEY_PASSWORD,
                Setting::String("secret".into()),
            ),
            (param_names::HOST, Setting::String("h.com".into())),
        ]);
        let config = ConnectionConfig::build(&settings).unwrap();
        match &config.auth {
            AuthConfig::Jwt {
                private_key_pem,
                passphrase,
                ..
            } => {
                assert_eq!(private_key_pem.reveal(), pem);
                assert_eq!(
                    passphrase.as_ref().map(|p| p.reveal().as_str()),
                    Some("secret")
                );
            }
            other => panic!("Expected Jwt auth, got {other:?}"),
        }
    }

    #[test]
    fn build_jwt_auth_accepts_base64_encoded_pem_private_key() {
        use base64::{Engine as _, engine::general_purpose::STANDARD};

        let pem = "-----BEGIN PRIVATE KEY-----\nMIIFake\n-----END PRIVATE KEY-----\n";
        let settings = settings_from(&[
            (param_names::ACCOUNT, Setting::String("acct".into())),
            (param_names::USER, Setting::String("u".into())),
            (
                param_names::AUTHENTICATOR,
                Setting::String("SNOWFLAKE_JWT".into()),
            ),
            (
                param_names::PRIVATE_KEY,
                Setting::String(STANDARD.encode(pem.as_bytes())),
            ),
            (param_names::HOST, Setting::String("h.com".into())),
        ]);
        let config = ConnectionConfig::build(&settings).unwrap();
        match &config.auth {
            AuthConfig::Jwt {
                private_key_pem, ..
            } => {
                assert_eq!(private_key_pem.reveal(), pem);
            }
            other => panic!("Expected Jwt auth, got {other:?}"),
        }
    }

    #[test]
    fn build_jwt_auth_rejects_invalid_base64_private_key_string() {
        let settings = settings_from(&[
            (param_names::ACCOUNT, Setting::String("acct".into())),
            (param_names::USER, Setting::String("u".into())),
            (
                param_names::AUTHENTICATOR,
                Setting::String("SNOWFLAKE_JWT".into()),
            ),
            (
                param_names::PRIVATE_KEY,
                Setting::String("not-valid-base64!!!".into()),
            ),
            (param_names::HOST, Setting::String("h.com".into())),
        ]);
        let err = ConnectionConfig::build(&settings).unwrap_err();
        match err {
            ConfigError::InvalidParameterValue {
                ref parameter,
                ref explanation,
                ..
            } => {
                assert_eq!(parameter, param_names::PRIVATE_KEY.as_str());
                assert!(
                    explanation.contains("Could not decode base64 private key"),
                    "Expected base64 decode explanation, got: {explanation}"
                );
            }
            other => panic!("Expected InvalidParameterValue, got: {other}"),
        }
    }

    #[test]
    fn build_mfa_auth() {
        let config = ConnectionConfig::build(&minimal_mfa_settings()).unwrap();
        match &config.auth {
            AuthConfig::Mfa {
                user,
                password,
                passcode_in_password,
                passcode,
                client_store_temporary_credential,
            } => {
                assert_eq!(user, "myuser");
                assert_eq!(password.reveal(), "mypassword");
                assert!(!passcode_in_password);
                assert!(passcode.is_none());
                assert!(*client_store_temporary_credential);
            }
            other => panic!("Expected Mfa auth, got {other:?}"),
        }
    }

    #[test]
    fn build_mfa_auth_with_passcode() {
        let mut settings = minimal_mfa_settings();
        settings.insert(param_names::PASSCODE, Setting::String("123456".into()));

        let config = ConnectionConfig::build(&settings).unwrap();
        match &config.auth {
            AuthConfig::Mfa { passcode, .. } => {
                assert_eq!(
                    passcode.as_ref().map(|v| v.reveal().as_str()),
                    Some("123456")
                );
            }
            other => panic!("Expected Mfa auth, got {other:?}"),
        }
    }

    #[test]
    fn build_mfa_auth_with_passcode_in_password() {
        let mut settings = minimal_mfa_settings();
        settings.insert(
            param_names::PASSCODE_IN_PASSWORD,
            Setting::String("true".into()),
        );

        let config = ConnectionConfig::build(&settings).unwrap();
        match &config.auth {
            AuthConfig::Mfa {
                passcode_in_password,
                ..
            } => {
                assert!(*passcode_in_password);
            }
            other => panic!("Expected Mfa auth, got {other:?}"),
        }
    }

    #[test]
    fn build_mfa_auth_with_temporary_credential_caching() {
        let mut settings = minimal_mfa_settings();
        settings.insert(
            param_names::CLIENT_STORE_TEMPORARY_CREDENTIAL,
            Setting::String("1".into()),
        );

        let config = ConnectionConfig::build(&settings).unwrap();
        match &config.auth {
            AuthConfig::Mfa {
                client_store_temporary_credential,
                ..
            } => {
                assert!(*client_store_temporary_credential);
            }
            other => panic!("Expected Mfa auth, got {other:?}"),
        }
    }

    #[test]
    fn build_native_okta_auth() {
        let settings = settings_from(&[
            (param_names::ACCOUNT, Setting::String("acct".into())),
            (param_names::USER, Setting::String("u".into())),
            (param_names::PASSWORD, Setting::String("p".into())),
            (
                param_names::AUTHENTICATOR,
                Setting::String("https://example.okta.com".into()),
            ),
            (param_names::HOST, Setting::String("h.com".into())),
        ]);
        let config = ConnectionConfig::build(&settings).unwrap();
        match &config.auth {
            AuthConfig::NativeOkta(cfg) => {
                assert_eq!(cfg.username, "u");
                assert_eq!(cfg.password.reveal(), "p");
                assert_eq!(cfg.okta_url.as_str(), "https://example.okta.com/");
                assert!(!cfg.disable_saml_url_check);
                assert_eq!(
                    cfg.authentication_timeout_secs,
                    DEFAULT_AUTHENTICATION_TIMEOUT_SECS
                );
            }
            other => panic!("Expected NativeOkta auth, got {other:?}"),
        }
    }

    #[test]
    fn build_conflicting_private_keys_fails() {
        let settings = settings_from(&[
            (param_names::ACCOUNT, Setting::String("acct".into())),
            (param_names::USER, Setting::String("u".into())),
            (
                param_names::AUTHENTICATOR,
                Setting::String("SNOWFLAKE_JWT".into()),
            ),
            (param_names::PRIVATE_KEY, Setting::String("some_key".into())),
            (
                param_names::PRIVATE_KEY_FILE,
                Setting::String("/path/to/key".into()),
            ),
            (param_names::HOST, Setting::String("h.com".into())),
        ]);
        let err = ConnectionConfig::build(&settings).unwrap_err();
        match err {
            ConfigError::Validation { ref issues, .. } => {
                assert!(
                    issues
                        .iter()
                        .any(|i| i.code == ValidationCode::ConflictingParameters),
                    "Expected ConflictingParameters issue, got: {issues:?}"
                );
            }
            other => panic!("Expected Validation, got: {other}"),
        }
    }

    // -- validate_settings tests --

    #[test]
    fn validate_missing_account_reports_issue() {
        let settings = settings_from(&[
            (param_names::USER, Setting::String("u".into())),
            (param_names::PASSWORD, Setting::String("p".into())),
        ]);
        let issues = validate_settings(&settings);
        let account_issues: Vec<_> = issues
            .iter()
            .filter(|i| {
                i.parameter == param_names::ACCOUNT.as_str()
                    && i.code == ValidationCode::MissingRequired
            })
            .collect();
        assert!(!account_issues.is_empty());
    }

    #[test]
    fn validate_empty_account_reports_issue() {
        let settings = settings_from(&[
            (param_names::ACCOUNT, Setting::String(String::new())),
            (param_names::USER, Setting::String("u".into())),
            (param_names::PASSWORD, Setting::String("p".into())),
        ]);
        let issues = validate_settings(&settings);
        let account_issues: Vec<_> = issues
            .iter()
            .filter(|i| {
                i.parameter == param_names::ACCOUNT.as_str()
                    && i.code == ValidationCode::MissingRequired
            })
            .collect();
        assert_eq!(account_issues.len(), 1, "got: {issues:?}");
        assert_eq!(
            account_issues[0].message,
            "Missing required parameter 'account'"
        );
    }

    // SNOW-3663586 / BD#143: account identifiers carrying characters outside
    // the allow-list must be rejected before the host is derived.
    #[test]
    fn validate_account_with_embedded_crlf_reports_issue() {
        for account in ["acct\nx", "acct\rx", "acct\r\nx"] {
            let settings = settings_from(&[
                (param_names::ACCOUNT, Setting::String(account.into())),
                (param_names::USER, Setting::String("u".into())),
                (param_names::PASSWORD, Setting::String("p".into())),
            ]);
            let issues = validate_settings(&settings);
            assert!(
                issues
                    .iter()
                    .any(|i| i.parameter == param_names::ACCOUNT.as_str()
                        && i.code == ValidationCode::InvalidValue),
                "Expected InvalidValue for account {account:?}, got: {issues:?}"
            );
        }
    }

    #[test]
    fn validate_account_with_url_metacharacters_reports_issue() {
        let invalid_account_names = [
            "acct/x",
            "acct?x",
            "acct#x",
            r"acct\x",
            "acct@x",
            "acct:x",
            "acct x",
            "acct%x",
            "acct.attacker.com/x",
            "acct.attacker.com?x",
            "acct.attacker.com#x",
        ];
        for account in invalid_account_names {
            let settings = settings_from(&[
                (param_names::ACCOUNT, Setting::String(account.into())),
                (param_names::USER, Setting::String("u".into())),
                (param_names::PASSWORD, Setting::String("p".into())),
            ]);
            let issues = validate_settings(&settings);
            assert!(
                issues
                    .iter()
                    .any(|i| i.parameter == param_names::ACCOUNT.as_str()
                        && i.code == ValidationCode::InvalidValue),
                "Expected InvalidValue for account {account:?}, got: {issues:?}"
            );
        }
    }

    // BD#143: 3.x ODBC rejects CR/LF in session connection parameters at connect
    // time; the new driver does not - login encodes them as query parameters.
    #[test]
    fn validate_session_connection_parameters_accept_embedded_crlf() {
        let session_params = [
            (param_names::DATABASE, "db\nname"),
            (param_names::SCHEMA, "sch\rname"),
            (param_names::WAREHOUSE, "wh\r\nname"),
            (param_names::ROLE, "role\nname"),
        ];
        for (param, value) in session_params {
            let settings = settings_from(&[
                (param_names::ACCOUNT, Setting::String("acct".into())),
                (param_names::USER, Setting::String("u".into())),
                (param_names::PASSWORD, Setting::String("p".into())),
                (param_names::HOST, Setting::String("h.com".into())),
                (param, Setting::String(value.into())),
            ]);
            let issues = validate_settings(&settings);
            assert!(
                !issues.iter().any(
                    |i| i.parameter == param.as_str() && i.code == ValidationCode::InvalidValue
                ),
                "Expected {param}={value:?} to pass validation, got: {issues:?}"
            );
        }
    }

    #[test]
    fn build_accepts_session_connection_parameters_with_embedded_crlf() {
        let settings = settings_from(&[
            (param_names::ACCOUNT, Setting::String("acct".into())),
            (param_names::USER, Setting::String("u".into())),
            (param_names::PASSWORD, Setting::String("p".into())),
            (param_names::HOST, Setting::String("h.com".into())),
            (param_names::DATABASE, Setting::String("db\nname".into())),
            (param_names::SCHEMA, Setting::String("sch\rname".into())),
            (param_names::WAREHOUSE, Setting::String("wh\r\nname".into())),
            (param_names::ROLE, Setting::String("role\nname".into())),
        ]);
        let config = ConnectionConfig::build(&settings).expect("build should succeed");
        assert_eq!(config.session.database.as_deref(), Some("db\nname"));
        assert_eq!(config.session.schema.as_deref(), Some("sch\rname"));
        assert_eq!(config.session.warehouse.as_deref(), Some("wh\r\nname"));
        assert_eq!(config.session.role.as_deref(), Some("role\nname"));
    }

    // Legitimate account identifier shapes must not be flagged: bare locators,
    // region/cloud-qualified, org-account (hyphen), and underscore-bearing
    // accounts (underscores are later normalized to hyphens in the host).
    #[test]
    fn validate_legitimate_account_identifiers_pass() {
        let valid = [
            "myaccount",
            "myaccount.us-east-1",
            "driverspreprod6.preprod6.us-west-2.aws",
            "myorg-myaccount",
            "my_account",
        ];
        for account in valid {
            let settings = settings_from(&[
                (param_names::ACCOUNT, Setting::String(account.into())),
                (param_names::USER, Setting::String("u".into())),
                (param_names::PASSWORD, Setting::String("p".into())),
                (param_names::HOST, Setting::String("h.com".into())),
            ]);
            let issues = validate_settings(&settings);
            assert!(
                !issues
                    .iter()
                    .any(|i| i.parameter == param_names::ACCOUNT.as_str()
                        && i.code == ValidationCode::InvalidValue),
                "Account {account:?} should be valid, got: {issues:?}"
            );
        }
    }

    #[test]
    fn validate_empty_user_reports_issue() {
        let settings = settings_from(&[
            (param_names::ACCOUNT, Setting::String("acct".into())),
            (param_names::USER, Setting::String(String::new())),
            (param_names::PASSWORD, Setting::String("p".into())),
            (param_names::HOST, Setting::String("h.com".into())),
        ]);

        let issues = validate_settings(&settings);
        assert!(
            issues
                .iter()
                .any(|i| i.parameter == param_names::USER.as_str()
                    && i.code == ValidationCode::MissingRequired),
            "Expected empty user to be treated as missing, got: {issues:?}"
        );
    }

    #[test]
    fn validate_empty_password_reports_issue() {
        let settings = settings_from(&[
            (param_names::ACCOUNT, Setting::String("acct".into())),
            (param_names::USER, Setting::String("user".into())),
            (param_names::PASSWORD, Setting::String(String::new())),
            (param_names::HOST, Setting::String("h.com".into())),
        ]);

        let issues = validate_settings(&settings);
        assert!(
            issues
                .iter()
                .any(|i| i.parameter == param_names::PASSWORD.as_str()
                    && i.code == ValidationCode::MissingRequired),
            "Expected empty password to be treated as missing, got: {issues:?}"
        );
    }

    #[test]
    fn validate_returns_all_issues_not_just_first() {
        let settings = ParamStore::with_registry_defaults();
        let issues = validate_settings(&settings);
        let error_count = issues
            .iter()
            .filter(|i| i.severity == ValidationSeverity::Error)
            .count();
        assert!(
            error_count >= 2,
            "Expected at least account+user errors, got {error_count}"
        );
    }

    #[test]
    fn validate_conflicting_private_keys() {
        let settings = settings_from(&[
            (param_names::ACCOUNT, Setting::String("acct".into())),
            (param_names::USER, Setting::String("u".into())),
            (
                param_names::AUTHENTICATOR,
                Setting::String("SNOWFLAKE_JWT".into()),
            ),
            (param_names::PRIVATE_KEY, Setting::String("k".into())),
            (param_names::PRIVATE_KEY_FILE, Setting::String("/f".into())),
        ]);
        let issues = validate_settings(&settings);
        let conflict: Vec<_> = issues
            .iter()
            .filter(|i| i.code == ValidationCode::ConflictingParameters)
            .collect();
        assert_eq!(conflict.len(), 1);
    }

    #[test]
    fn validate_rejects_invalid_min_tls_version() {
        let mut settings = minimal_password_settings();
        settings.insert(
            param_names::MIN_TLS_VERSION,
            Setting::String("tls99".into()),
        );
        let issues = validate_settings(&settings);
        let bad: Vec<_> = issues
            .iter()
            .filter(|i| {
                i.parameter == param_names::MIN_TLS_VERSION.as_str()
                    && i.code == ValidationCode::InvalidValue
            })
            .collect();
        assert_eq!(bad.len(), 1, "invalid min_tls_version should be reported");
    }

    #[test]
    fn validate_rejects_min_tls_version_above_max() {
        let mut settings = minimal_password_settings();
        settings.insert(
            param_names::MIN_TLS_VERSION,
            Setting::String("tls13".into()),
        );
        settings.insert(
            param_names::MAX_TLS_VERSION,
            Setting::String("tls12".into()),
        );
        let issues = validate_settings(&settings);
        let conflict: Vec<_> = issues
            .iter()
            .filter(|i| {
                i.parameter == param_names::MAX_TLS_VERSION.as_str()
                    && i.code == ValidationCode::ConflictingParameters
            })
            .collect();
        assert_eq!(
            conflict.len(),
            1,
            "min > max should be reported as a conflict"
        );
    }

    #[test]
    fn validate_accepts_canonical_tls_versions() {
        let mut settings = minimal_password_settings();
        settings.insert(
            param_names::MIN_TLS_VERSION,
            Setting::String("tls12".into()),
        );
        settings.insert(
            param_names::MAX_TLS_VERSION,
            Setting::String("tls13".into()),
        );
        let issues = validate_settings(&settings);
        assert!(
            !issues.iter().any(
                |i| [param_names::MIN_TLS_VERSION, param_names::MAX_TLS_VERSION]
                    .iter()
                    .any(|k| i.parameter == k.as_str())
            ),
            "valid tls12/tls13 should not produce issues, got: {issues:?}"
        );
    }

    #[test]
    fn validate_explicit_password_auth_with_private_key_is_conflict() {
        let settings = settings_from(&[
            (param_names::ACCOUNT, Setting::String("acct".into())),
            (param_names::USER, Setting::String("u".into())),
            (
                param_names::AUTHENTICATOR,
                Setting::String("SNOWFLAKE_PASSWORD".into()),
            ),
            (param_names::PRIVATE_KEY, Setting::String("k".into())),
            (param_names::HOST, Setting::String("h.com".into())),
        ]);
        let issues = validate_settings(&settings);
        assert!(
            issues
                .iter()
                .any(|i| i.code == ValidationCode::ConflictingParameters
                    && i.parameter == param_names::AUTHENTICATOR.as_str()),
            "Expected ConflictingParameters for SNOWFLAKE_PASSWORD + private_key, got: {issues:?}"
        );
    }

    fn private_key_settings(password: Option<&str>) -> ParamStore {
        let mut settings = settings_from(&[
            (param_names::ACCOUNT, Setting::String("acct".into())),
            (param_names::USER, Setting::String("u".into())),
            (
                param_names::PRIVATE_KEY,
                Setting::String(
                    "-----BEGIN PRIVATE KEY-----\nMIIFake\n-----END PRIVATE KEY-----\n".into(),
                ),
            ),
            (param_names::HOST, Setting::String("h.com".into())),
        ]);
        if let Some(password) = password {
            settings.insert(param_names::PASSWORD, Setting::String(password.into()));
        }
        settings
    }

    #[test]
    fn unset_authenticator_follows_default_authenticator() {
        use DefaultAuthenticator::{PreferKeyPair, PreferPassword};
        let cases = [
            (PreferKeyPair, Some("p"), "SNOWFLAKE_JWT"),
            (PreferKeyPair, None, "SNOWFLAKE_JWT"),
            (PreferPassword, Some("p"), "SNOWFLAKE"),
            (PreferPassword, Some(""), "SNOWFLAKE_JWT"),
            (PreferPassword, None, "SNOWFLAKE_JWT"),
        ];
        for (default_authenticator, password, expected) in cases {
            let config = ConnectionConfig::build_with_default_authenticator(
                &private_key_settings(password),
                default_authenticator,
            )
            .unwrap();
            let actual = match config.auth {
                AuthConfig::Jwt { .. } => "SNOWFLAKE_JWT",
                AuthConfig::Password { .. } => "SNOWFLAKE",
                ref other => panic!("unexpected auth config {other:?}"),
            };
            assert_eq!(
                actual, expected,
                "{default_authenticator:?} with password {password:?}"
            );
        }
    }

    #[test]
    fn unset_authenticator_without_key_or_password_requires_password() {
        let settings = settings_from(&[
            (param_names::ACCOUNT, Setting::String("acct".into())),
            (param_names::USER, Setting::String("u".into())),
            (param_names::HOST, Setting::String("h.com".into())),
        ]);
        for default_authenticator in [
            DefaultAuthenticator::PreferKeyPair,
            DefaultAuthenticator::PreferPassword,
        ] {
            let issues =
                validate_settings_with_default_authenticator(&settings, default_authenticator);
            assert!(
                issues
                    .iter()
                    .any(|i| i.parameter == "password" && i.code == ValidationCode::MissingRequired),
                "{default_authenticator:?}: expected missing password, got {issues:?}"
            );
        }
    }

    #[test]
    fn explicit_password_authenticator_with_private_key_conflicts_for_every_default() {
        let mut settings = private_key_settings(Some("p"));
        settings.insert(
            param_names::AUTHENTICATOR,
            Setting::String("SNOWFLAKE".into()),
        );
        for default_authenticator in [
            DefaultAuthenticator::PreferKeyPair,
            DefaultAuthenticator::PreferPassword,
        ] {
            let issues =
                validate_settings_with_default_authenticator(&settings, default_authenticator);
            assert!(
                issues.iter().any(|i| i.parameter == "authenticator"
                    && i.code == ValidationCode::ConflictingParameters),
                "{default_authenticator:?}: expected conflict, got {issues:?}"
            );
        }
    }

    #[test]
    fn validate_invalid_protocol() {
        let settings = settings_from(&[
            (param_names::ACCOUNT, Setting::String("acct".into())),
            (param_names::USER, Setting::String("u".into())),
            (param_names::PASSWORD, Setting::String("p".into())),
            (param_names::PROTOCOL, Setting::String("ftp".into())),
        ]);
        let issues = validate_settings(&settings);
        let proto_issues: Vec<_> = issues
            .iter()
            .filter(|i| {
                i.parameter == param_names::PROTOCOL.as_str()
                    && i.code == ValidationCode::InvalidValue
            })
            .collect();
        assert_eq!(proto_issues.len(), 1);
    }

    #[test]
    fn validate_invalid_crl_check_mode() {
        let settings = settings_from(&[
            (param_names::ACCOUNT, Setting::String("acct".into())),
            (param_names::USER, Setting::String("u".into())),
            (param_names::PASSWORD, Setting::String("p".into())),
            (
                param_names::CRL_CHECK_MODE,
                Setting::String("INVALID".into()),
            ),
        ]);
        let issues = validate_settings(&settings);
        let crl_issues: Vec<_> = issues
            .iter()
            .filter(|i| {
                i.parameter == param_names::CRL_CHECK_MODE.as_str()
                    && i.code == ValidationCode::InvalidValue
            })
            .collect();
        assert_eq!(crl_issues.len(), 1);
    }

    #[test]
    fn validate_valid_crl_check_modes() {
        for mode in &["DISABLED", "ENABLED", "ADVISORY", "0", "1", "2"] {
            let settings = settings_from(&[
                (param_names::ACCOUNT, Setting::String("acct".into())),
                (param_names::USER, Setting::String("u".into())),
                (param_names::PASSWORD, Setting::String("p".into())),
                (
                    param_names::CRL_CHECK_MODE,
                    Setting::String(mode.to_string()),
                ),
            ]);
            let issues = validate_settings(&settings);
            let crl_issues: Vec<_> = issues
                .iter()
                .filter(|i| {
                    i.parameter == param_names::CRL_CHECK_MODE.as_str()
                        && i.code == ValidationCode::InvalidValue
                })
                .collect();
            assert!(
                crl_issues.is_empty(),
                "crl_check_mode '{mode}' should be valid"
            );
        }
    }

    #[test]
    fn validate_unknown_parameter_warns() {
        let mut settings = settings_from(&[
            (param_names::ACCOUNT, Setting::String("acct".into())),
            (param_names::USER, Setting::String("u".into())),
            (param_names::PASSWORD, Setting::String("p".into())),
        ]);
        settings.insert_any("totally_bogus_param".into(), Setting::String("x".into()));
        let issues = validate_settings(&settings);
        let unknown: Vec<_> = issues
            .iter()
            .filter(|i| {
                i.parameter == "totally_bogus_param"
                    && i.code == ValidationCode::UnknownParameter
                    && i.severity == ValidationSeverity::Warning
            })
            .collect();
        assert_eq!(unknown.len(), 1);
    }

    #[test]
    fn validate_invalid_authenticator() {
        let settings = settings_from(&[
            (param_names::ACCOUNT, Setting::String("acct".into())),
            (param_names::USER, Setting::String("u".into())),
            (
                param_names::AUTHENTICATOR,
                Setting::String("BOGUS_AUTHENTICATOR".into()),
            ),
        ]);
        let issues = validate_settings(&settings);
        let auth_issues: Vec<_> = issues
            .iter()
            .filter(|i| {
                i.parameter == param_names::AUTHENTICATOR.as_str()
                    && i.code == ValidationCode::InvalidValue
            })
            .collect();
        assert_eq!(auth_issues.len(), 1);
    }

    #[test]
    fn validate_mfa_missing_password_reports_issue() {
        let settings = settings_from(&[
            (param_names::ACCOUNT, Setting::String("acct".into())),
            (param_names::USER, Setting::String("u".into())),
            (
                param_names::AUTHENTICATOR,
                Setting::String("USERNAME_PASSWORD_MFA".into()),
            ),
            (param_names::HOST, Setting::String("h.com".into())),
        ]);

        let issues = validate_settings(&settings);
        assert!(
            issues.iter().any(|i| {
                i.parameter == param_names::PASSWORD.as_str()
                    && i.code == ValidationCode::MissingRequired
                    && i.message.contains("MFA authentication")
            }),
            "Expected missing password issue for MFA auth, got: {issues:?}"
        );
    }

    #[test]
    fn validate_invalid_authenticator_mentions_mfa() {
        let settings = settings_from(&[
            (param_names::ACCOUNT, Setting::String("acct".into())),
            (param_names::USER, Setting::String("u".into())),
            (
                param_names::AUTHENTICATOR,
                Setting::String("BOGUS_AUTHENTICATOR".into()),
            ),
            (param_names::HOST, Setting::String("h.com".into())),
        ]);

        let issues = validate_settings(&settings);
        let auth_issue = issues
            .iter()
            .find(|i| {
                i.parameter == param_names::AUTHENTICATOR.as_str()
                    && i.code == ValidationCode::InvalidValue
            })
            .expect("expected invalid authenticator issue");

        assert!(
            auth_issue.message.contains("username_password_mfa"),
            "Expected MFA authenticator in message, got: {}",
            auth_issue.message
        );
    }

    #[test]
    fn typed_mfa_auth_matches_legacy_login_method() {
        let mut settings = minimal_mfa_settings();
        settings.insert(param_names::PASSCODE, Setting::String("123456".into()));
        settings.insert(
            param_names::PASSCODE_IN_PASSWORD,
            Setting::String("true".into()),
        );
        settings.insert(
            param_names::CLIENT_STORE_TEMPORARY_CREDENTIAL,
            Setting::String("true".into()),
        );

        let typed =
            login_method_from_auth_config(&ConnectionConfig::build(&settings).unwrap().auth);
        let legacy = LoginMethod::from_settings(&settings).unwrap();

        match (typed, legacy) {
            (
                LoginMethod::UserPasswordMfa {
                    username: typed_username,
                    password: typed_password,
                    passcode_in_password: typed_passcode_in_password,
                    passcode: typed_passcode,
                    client_store_temporary_credential: typed_cache,
                },
                LoginMethod::UserPasswordMfa {
                    username: legacy_username,
                    password: legacy_password,
                    passcode_in_password: legacy_passcode_in_password,
                    passcode: legacy_passcode,
                    client_store_temporary_credential: legacy_cache,
                },
            ) => {
                assert_eq!(typed_username, legacy_username);
                assert_eq!(typed_password.reveal(), legacy_password.reveal());
                assert_eq!(typed_passcode_in_password, legacy_passcode_in_password);
                assert_eq!(typed_cache, legacy_cache);
                assert_eq!(
                    typed_passcode.as_ref().map(|v| v.reveal().as_str()),
                    legacy_passcode.as_ref().map(|v| v.reveal().as_str())
                );
            }
            (typed, legacy) => {
                panic!(
                    "Expected matching MFA login methods, got typed={typed:?}, legacy={legacy:?}"
                )
            }
        }
    }

    #[test]
    fn validate_clean_password_auth_no_errors() {
        let settings = settings_from(&[
            (param_names::ACCOUNT, Setting::String("acct".into())),
            (param_names::USER, Setting::String("u".into())),
            (param_names::PASSWORD, Setting::String("p".into())),
            (param_names::HOST, Setting::String("h.com".into())),
        ]);
        let issues = validate_settings(&settings);
        let errors: Vec<_> = issues
            .iter()
            .filter(|i| i.severity == ValidationSeverity::Error)
            .collect();
        assert!(errors.is_empty(), "Expected no errors: {errors:?}");
    }

    #[test]
    fn validate_missing_host_without_server_url() {
        let settings = settings_from(&[
            (param_names::ACCOUNT, Setting::String("acct".into())),
            (param_names::USER, Setting::String("u".into())),
            (param_names::PASSWORD, Setting::String("p".into())),
        ]);
        let issues = validate_settings(&settings);
        let host_issues: Vec<_> = issues
            .iter()
            .filter(|i| {
                i.parameter == param_names::HOST.as_str()
                    && i.code == ValidationCode::MissingRequired
            })
            .collect();
        assert_eq!(host_issues.len(), 1);
    }

    #[test]
    fn validate_server_url_satisfies_host_requirement() {
        let settings = settings_from(&[
            (param_names::ACCOUNT, Setting::String("acct".into())),
            (param_names::USER, Setting::String("u".into())),
            (param_names::PASSWORD, Setting::String("p".into())),
            (
                param_names::SERVER_URL,
                Setting::String("https://custom.url".into()),
            ),
        ]);
        let issues = validate_settings(&settings);
        let host_issues: Vec<_> = issues
            .iter()
            .filter(|i| {
                i.parameter == param_names::HOST.as_str()
                    && i.code == ValidationCode::MissingRequired
            })
            .collect();
        assert!(host_issues.is_empty());
    }

    // -- validate_settings: OAuth URL-shape tests --

    fn oauth_ac_base_settings() -> Vec<(ParamKey, Setting)> {
        vec![
            (param_names::ACCOUNT, Setting::String("acct".into())),
            (param_names::USER, Setting::String("u".into())),
            (param_names::HOST, Setting::String("h.com".into())),
            (
                param_names::AUTHENTICATOR,
                Setting::String("OAUTH_AUTHORIZATION_CODE".into()),
            ),
        ]
    }

    fn oauth_cc_base_settings() -> Vec<(ParamKey, Setting)> {
        vec![
            (param_names::ACCOUNT, Setting::String("acct".into())),
            (param_names::USER, Setting::String("u".into())),
            (param_names::HOST, Setting::String("h.com".into())),
            (
                param_names::AUTHENTICATOR,
                Setting::String("OAUTH_CLIENT_CREDENTIALS".into()),
            ),
            (param_names::OAUTH_CLIENT_ID, Setting::String("id".into())),
            (
                param_names::OAUTH_CLIENT_SECRET,
                Setting::String("secret".into()),
            ),
        ]
    }

    #[test]
    fn validate_oauth_ac_missing_urls_are_allowed() {
        // AC falls back to Snowflake-as-IdP when URLs are absent,
        // so missing oauth_*_url parameters must not produce errors.
        let settings = settings_from(&oauth_ac_base_settings());
        let issues = validate_settings(&settings);
        let url_errors: Vec<_> = issues
            .iter()
            .filter(|i| {
                i.severity == ValidationSeverity::Error
                    && OAUTH_URL_PARAMS.iter().any(|k| i.parameter == k.as_str())
            })
            .collect();
        assert!(
            url_errors.is_empty(),
            "Expected no OAuth URL errors when URLs are absent, got: {url_errors:?}"
        );
    }

    #[test]
    fn validate_oauth_ac_valid_urls_no_url_errors() {
        let mut pairs = oauth_ac_base_settings();
        pairs.extend([
            (
                param_names::OAUTH_AUTHORIZATION_URL,
                Setting::String("https://idp.example.com/authorize".into()),
            ),
            (
                param_names::OAUTH_TOKEN_REQUEST_URL,
                Setting::String("https://idp.example.com/token".into()),
            ),
            (
                param_names::OAUTH_REDIRECT_URI,
                Setting::String("http://localhost:8080/callback".into()),
            ),
        ]);
        let settings = settings_from(&pairs);
        let issues = validate_settings(&settings);
        let url_errors: Vec<_> = issues
            .iter()
            .filter(|i| {
                i.code == ValidationCode::InvalidValue
                    && OAUTH_URL_PARAMS.iter().any(|k| i.parameter == k.as_str())
            })
            .collect();
        assert!(
            url_errors.is_empty(),
            "Expected no URL InvalidValue errors for well-formed URLs, got: {url_errors:?}"
        );
    }

    #[test]
    fn validate_oauth_ac_invalid_authorization_url_reports_invalid_value() {
        let mut pairs = oauth_ac_base_settings();
        pairs.push((
            param_names::OAUTH_AUTHORIZATION_URL,
            Setting::String("not a url".into()),
        ));
        let settings = settings_from(&pairs);
        let issues = validate_settings(&settings);
        assert!(
            issues.iter().any(
                |i| i.parameter == param_names::OAUTH_AUTHORIZATION_URL.as_str()
                    && i.code == ValidationCode::InvalidValue
            ),
            "Expected InvalidValue for malformed oauth_authorization_url, got: {issues:?}"
        );
    }

    #[test]
    fn validate_oauth_ac_collects_all_three_url_shape_errors() {
        // Regression test for the Option A fix: a connection string
        // with three malformed AC URLs must report three issues in a
        // single pre-flight pass, not just the first.
        let mut pairs = oauth_ac_base_settings();
        pairs.extend([
            (
                param_names::OAUTH_AUTHORIZATION_URL,
                Setting::String("bad-auth-url".into()),
            ),
            (
                param_names::OAUTH_TOKEN_REQUEST_URL,
                Setting::String("bad-token-url".into()),
            ),
            (
                param_names::OAUTH_REDIRECT_URI,
                Setting::String("bad-redirect".into()),
            ),
        ]);
        let settings = settings_from(&pairs);
        let issues = validate_settings(&settings);

        let url_errors: Vec<_> = issues
            .iter()
            .filter(|i| {
                i.code == ValidationCode::InvalidValue
                    && OAUTH_URL_PARAMS.iter().any(|k| i.parameter == k.as_str())
            })
            .collect();
        assert_eq!(
            url_errors.len(),
            3,
            "Expected one InvalidValue issue per malformed URL, got: {issues:?}"
        );
    }

    #[test]
    fn validate_oauth_cc_missing_required_params_reports_three_issues() {
        // Pre-existing presence-check behaviour: CC mandates
        // client_id, client_secret, oauth_token_request_url. All
        // three must be reported together.
        let settings = settings_from(&[
            (param_names::ACCOUNT, Setting::String("acct".into())),
            (param_names::USER, Setting::String("u".into())),
            (param_names::HOST, Setting::String("h.com".into())),
            (
                param_names::AUTHENTICATOR,
                Setting::String("OAUTH_CLIENT_CREDENTIALS".into()),
            ),
        ]);
        let issues = validate_settings(&settings);

        for missing in [
            param_names::OAUTH_CLIENT_ID,
            param_names::OAUTH_CLIENT_SECRET,
            param_names::OAUTH_TOKEN_REQUEST_URL,
        ] {
            assert!(
                issues.iter().any(|i| i.parameter == missing.as_str()
                    && i.code == ValidationCode::MissingRequired),
                "Expected MissingRequired for '{missing}', got: {issues:?}"
            );
        }
    }

    #[test]
    fn validate_oauth_cc_missing_token_url_does_not_report_invalid_value() {
        // When oauth_token_request_url is absent we must surface
        // MissingRequired only — never both MissingRequired *and*
        // InvalidValue for the same parameter.
        let settings = settings_from(&oauth_cc_base_settings());
        let issues = validate_settings(&settings);

        let invalid_value_issues: Vec<_> = issues
            .iter()
            .filter(|i| {
                i.parameter == param_names::OAUTH_TOKEN_REQUEST_URL.as_str()
                    && i.code == ValidationCode::InvalidValue
            })
            .collect();
        assert!(
            invalid_value_issues.is_empty(),
            "Absent oauth_token_request_url must not produce InvalidValue, got: {issues:?}"
        );
    }

    #[test]
    fn validate_oauth_cc_invalid_token_url_reports_invalid_value() {
        let mut pairs = oauth_cc_base_settings();
        pairs.push((
            param_names::OAUTH_TOKEN_REQUEST_URL,
            Setting::String("not a url".into()),
        ));
        let settings = settings_from(&pairs);
        let issues = validate_settings(&settings);

        // Presence check is satisfied (value is non-empty), so
        // MissingRequired must not fire for this parameter.
        assert!(
            !issues.iter().any(
                |i| i.parameter == param_names::OAUTH_TOKEN_REQUEST_URL.as_str()
                    && i.code == ValidationCode::MissingRequired
            ),
            "MissingRequired must not fire when value is present, got: {issues:?}"
        );
        assert!(
            issues.iter().any(
                |i| i.parameter == param_names::OAUTH_TOKEN_REQUEST_URL.as_str()
                    && i.code == ValidationCode::InvalidValue
            ),
            "Expected InvalidValue for malformed oauth_token_request_url, got: {issues:?}"
        );
    }

    #[test]
    fn get_bool_rejects_unrecognized_string() {
        let settings = settings_from(&[
            (param_names::ACCOUNT, Setting::String("acct".into())),
            (param_names::USER, Setting::String("u".into())),
            (param_names::PASSWORD, Setting::String("p".into())),
            (param_names::HOST, Setting::String("h.com".into())),
            (param_names::VERIFY_HOSTNAME, Setting::String("ture".into())),
        ]);
        let config = ConnectionConfig::build(&settings).unwrap();
        // Unrecognized string falls through to default (true), not silently false
        assert!(config.tls.verify_hostname);
    }

    #[test]
    fn crl_check_mode_builds_correct_enum() {
        for (input, expected) in [
            ("DISABLED", CertRevocationCheckMode::Disabled),
            ("0", CertRevocationCheckMode::Disabled),
            ("ENABLED", CertRevocationCheckMode::Enabled),
            ("1", CertRevocationCheckMode::Enabled),
            ("ADVISORY", CertRevocationCheckMode::Advisory),
            ("2", CertRevocationCheckMode::Advisory),
        ] {
            let mut settings = minimal_password_settings();
            settings.insert(param_names::CRL_CHECK_MODE, Setting::String(input.into()));
            let config = ConnectionConfig::build(&settings).unwrap();
            assert_eq!(
                config.tls.crl_config.check_mode, expected,
                "crl_check_mode '{input}' should produce {expected:?}"
            );
        }
    }

    #[test]
    fn build_succeeds_with_account_only_no_host() {
        use crate::config::path_resolver::ConfigPaths;
        use crate::config::resolver;

        let mut explicit = ParamStore::new();
        explicit.insert(param_names::ACCOUNT, Setting::String("myaccount".into()));
        explicit.insert(param_names::USER, Setting::String("myuser".into()));
        explicit.insert(param_names::PASSWORD, Setting::String("mypassword".into()));

        let paths = ConfigPaths {
            config_file: None,
            connections_file: None,
        };
        let resolved = resolver::resolve_with_paths(&explicit, &paths, false).unwrap();
        let config = ConnectionConfig::build(&resolved).unwrap();

        assert_eq!(config.server.account, "myaccount");
        assert_eq!(
            config.server.server_url,
            "https://myaccount.snowflakecomputing.com"
        );
    }

    #[test]
    fn build_succeeds_with_server_url_only_no_account_for_nodejs() {
        use crate::config::param_registry::Wrapper;
        use crate::config::path_resolver::ConfigPaths;
        use crate::config::resolver;

        let mut explicit = ParamStore::new();
        explicit.insert(
            param_names::SERVER_URL,
            Setting::String("https://myaccount.snowflakecomputing.com".into()),
        );
        explicit.insert(param_names::USER, Setting::String("myuser".into()));
        explicit.insert(param_names::PASSWORD, Setting::String("mypassword".into()));

        let paths = ConfigPaths {
            config_file: None,
            connections_file: None,
        };
        let resolved = resolver::resolve_with_paths_for_wrapper(
            &explicit,
            &paths,
            false,
            Some(Wrapper::NodeJs),
        )
        .unwrap();
        let config = ConnectionConfig::build(&resolved).unwrap();

        assert_eq!(config.server.account, "myaccount");
        assert_eq!(
            config.server.server_url,
            "https://myaccount.snowflakecomputing.com"
        );
    }

    // ── WIF tests ──────────────────────────────────────────────────────

    fn wif_base_settings(provider: &str) -> Vec<(ParamKey, Setting)> {
        vec![
            (param_names::ACCOUNT, Setting::String("acct".into())),
            (
                param_names::HOST,
                Setting::String("acct.snowflakecomputing.com".into()),
            ),
            (
                param_names::AUTHENTICATOR,
                Setting::String("WORKLOAD_IDENTITY".into()),
            ),
            (
                param_names::WORKLOAD_IDENTITY_PROVIDER,
                Setting::String(provider.into()),
            ),
        ]
    }

    #[test]
    fn validate_wif_missing_provider_reports_issue() {
        let settings = settings_from(&[
            (param_names::ACCOUNT, Setting::String("acct".into())),
            (
                param_names::HOST,
                Setting::String("acct.snowflakecomputing.com".into()),
            ),
            (
                param_names::AUTHENTICATOR,
                Setting::String("WORKLOAD_IDENTITY".into()),
            ),
        ]);
        let issues = validate_settings(&settings);
        assert!(
            issues.iter().any(|i| {
                i.parameter == param_names::WORKLOAD_IDENTITY_PROVIDER.as_str()
                    && i.code == ValidationCode::MissingRequired
            }),
            "Expected MissingRequired for missing workload_identity_provider, got: {issues:?}"
        );
    }

    #[test]
    fn validate_wif_invalid_provider_reports_issue() {
        let settings = settings_from(&[
            (param_names::ACCOUNT, Setting::String("acct".into())),
            (
                param_names::HOST,
                Setting::String("acct.snowflakecomputing.com".into()),
            ),
            (
                param_names::AUTHENTICATOR,
                Setting::String("WORKLOAD_IDENTITY".into()),
            ),
            (
                param_names::WORKLOAD_IDENTITY_PROVIDER,
                Setting::String("CLOUD9".into()),
            ),
        ]);
        let issues = validate_settings(&settings);
        assert!(
            issues.iter().any(|i| {
                i.parameter == param_names::WORKLOAD_IDENTITY_PROVIDER.as_str()
                    && i.code == ValidationCode::InvalidValue
            }),
            "Expected InvalidValue for unknown provider, got: {issues:?}"
        );
    }

    #[test]
    fn validate_wif_oidc_requires_token() {
        let settings = settings_from(&wif_base_settings("OIDC"));
        let issues = validate_settings(&settings);
        assert!(
            issues.iter().any(|i| {
                i.parameter == param_names::TOKEN.as_str()
                    && i.code == ValidationCode::MissingRequired
            }),
            "Expected MissingRequired for token with OIDC provider, got: {issues:?}"
        );
    }

    #[test]
    fn validate_wif_oidc_with_impersonation_path_emits_error() {
        let mut pairs = wif_base_settings("OIDC");
        pairs.push((param_names::TOKEN, Setting::String("my-oidc-jwt".into())));
        pairs.push((
            param_names::WORKLOAD_IDENTITY_IMPERSONATION_PATH,
            Setting::String("sa@project.iam.gserviceaccount.com".into()),
        ));
        let settings = settings_from(&pairs);
        let issues = validate_settings(&settings);
        assert!(
            issues.iter().any(|i| {
                i.parameter == param_names::WORKLOAD_IDENTITY_IMPERSONATION_PATH.as_str()
                    && i.severity == ValidationSeverity::Error
                    && i.code == ValidationCode::ConflictingWifParameters
            }),
            "Expected ConflictingWifParameters error for impersonation_path with OIDC, got: {issues:?}"
        );
    }

    #[test]
    fn validate_wif_aws_with_impersonation_path_no_conflict() {
        let mut pairs = wif_base_settings("AWS");
        pairs.push((
            param_names::WORKLOAD_IDENTITY_IMPERSONATION_PATH,
            Setting::String("arn:aws:iam::123:role/A".into()),
        ));
        let settings = settings_from(&pairs);
        let issues = validate_settings(&settings);
        assert!(
            issues
                .iter()
                .all(|i| i.parameter != param_names::WORKLOAD_IDENTITY_IMPERSONATION_PATH.as_str()),
            "AWS + impersonation_path should not conflict, got: {issues:?}"
        );
    }

    #[test]
    fn validate_wif_user_not_required() {
        let settings = settings_from(&wif_base_settings("AWS"));
        let issues = validate_settings(&settings);
        let user_errors: Vec<_> = issues
            .iter()
            .filter(|i| {
                i.parameter == param_names::USER.as_str()
                    && i.code == ValidationCode::MissingRequired
            })
            .collect();
        assert!(
            user_errors.is_empty(),
            "WORKLOAD_IDENTITY should not require 'user', got: {user_errors:?}"
        );
    }

    #[test]
    fn validate_wif_providers_accepted_case_insensitive() {
        for provider in &[
            "aws", "AWS", "azure", "Azure", "AZURE", "gcp", "GCP", "oidc", "OIDC",
        ] {
            let mut settings = wif_base_settings(provider);
            if provider.eq_ignore_ascii_case("OIDC") {
                settings.push((param_names::TOKEN, Setting::String("tok".into())));
            }
            let settings = settings_from(&settings);
            let issues = validate_settings(&settings);
            let provider_errors: Vec<_> = issues
                .iter()
                .filter(|i| {
                    i.parameter == param_names::WORKLOAD_IDENTITY_PROVIDER.as_str()
                        && i.code == ValidationCode::InvalidValue
                })
                .collect();
            assert!(
                provider_errors.is_empty(),
                "Provider '{provider}' should be valid (case-insensitive), got: {issues:?}"
            );
        }
    }

    #[test]
    fn build_wif_aws_auth() {
        let settings = settings_from(&wif_base_settings("AWS"));
        let config = ConnectionConfig::build(&settings).unwrap();
        match &config.auth {
            AuthConfig::WorkloadIdentity(cfg) => {
                assert_eq!(
                    cfg.provider,
                    crate::config::rest_parameters::WifProvider::Aws
                );
                assert!(cfg.impersonation_path.is_empty());
                assert!(cfg.entra_resource.is_none());
                assert!(cfg.oidc_token.is_none());
            }
            other => panic!("Expected WorkloadIdentity auth, got {other:?}"),
        }
    }

    #[test]
    fn build_wif_aws_with_impersonation_path() {
        let mut pairs = wif_base_settings("AWS");
        pairs.push((
            param_names::WORKLOAD_IDENTITY_IMPERSONATION_PATH,
            Setting::String("arn:aws:iam::123:role/A,arn:aws:iam::456:role/B".into()),
        ));
        let settings = settings_from(&pairs);
        let config = ConnectionConfig::build(&settings).unwrap();
        match &config.auth {
            AuthConfig::WorkloadIdentity(cfg) => {
                assert_eq!(
                    cfg.impersonation_path,
                    vec![
                        "arn:aws:iam::123:role/A".to_string(),
                        "arn:aws:iam::456:role/B".to_string(),
                    ]
                );
            }
            other => panic!("Expected WorkloadIdentity auth, got {other:?}"),
        }
    }

    #[test]
    fn build_wif_gcp_auth() {
        let settings = settings_from(&wif_base_settings("GCP"));
        let config = ConnectionConfig::build(&settings).unwrap();
        match &config.auth {
            AuthConfig::WorkloadIdentity(cfg) => {
                assert_eq!(
                    cfg.provider,
                    crate::config::rest_parameters::WifProvider::Gcp
                );
                assert!(cfg.impersonation_path.is_empty());
                assert!(cfg.entra_resource.is_none());
                assert!(cfg.oidc_token.is_none());
            }
            other => panic!("Expected WorkloadIdentity auth, got {other:?}"),
        }
    }

    #[test]
    fn build_wif_gcp_auth_with_impersonation_path() {
        let mut pairs = wif_base_settings("GCP");
        pairs.push((
            param_names::WORKLOAD_IDENTITY_IMPERSONATION_PATH,
            Setting::String(
                "sa-a@proj.iam.gserviceaccount.com,sa-b@proj.iam.gserviceaccount.com".into(),
            ),
        ));
        let settings = settings_from(&pairs);
        let config = ConnectionConfig::build(&settings).unwrap();
        match &config.auth {
            AuthConfig::WorkloadIdentity(cfg) => {
                assert_eq!(
                    cfg.provider,
                    crate::config::rest_parameters::WifProvider::Gcp
                );
                assert_eq!(
                    cfg.impersonation_path,
                    vec![
                        "sa-a@proj.iam.gserviceaccount.com".to_string(),
                        "sa-b@proj.iam.gserviceaccount.com".to_string(),
                    ]
                );
            }
            other => panic!("Expected WorkloadIdentity auth, got {other:?}"),
        }
    }

    #[test]
    fn build_wif_oidc_with_token() {
        let mut pairs = wif_base_settings("OIDC");
        pairs.push((param_names::TOKEN, Setting::String("my-oidc-jwt".into())));
        let settings = settings_from(&pairs);
        let config = ConnectionConfig::build(&settings).unwrap();
        match &config.auth {
            AuthConfig::WorkloadIdentity(cfg) => {
                assert_eq!(
                    cfg.provider,
                    crate::config::rest_parameters::WifProvider::Oidc
                );
                assert_eq!(
                    cfg.oidc_token.as_ref().map(|t| t.reveal().to_string()),
                    Some("my-oidc-jwt".to_string())
                );
            }
            other => panic!("Expected WorkloadIdentity auth, got {other:?}"),
        }
    }

    #[test]
    fn build_wif_aws_with_use_outbound_token() {
        let mut pairs = wif_base_settings("AWS");
        pairs.push((
            param_names::WORKLOAD_IDENTITY_AWS_USE_OUTBOUND_TOKEN,
            Setting::Bool(true),
        ));
        let settings = settings_from(&pairs);
        let config = ConnectionConfig::build(&settings).unwrap();
        match &config.auth {
            AuthConfig::WorkloadIdentity(cfg) => {
                assert_eq!(
                    cfg.provider,
                    crate::config::rest_parameters::WifProvider::Aws
                );
                assert!(cfg.aws_use_outbound_token);
            }
            other => panic!("Expected WorkloadIdentity auth, got {other:?}"),
        }
    }

    #[test]
    fn validate_wif_error_message_mentions_allowed_values() {
        let settings = settings_from(&[
            (param_names::ACCOUNT, Setting::String("acct".into())),
            (
                param_names::HOST,
                Setting::String("acct.snowflakecomputing.com".into()),
            ),
            (
                param_names::AUTHENTICATOR,
                Setting::String("WORKLOAD_IDENTITY".into()),
            ),
        ]);
        let issues = validate_settings(&settings);
        assert!(
            issues.iter().any(|i| {
                i.message.contains("WORKLOAD_IDENTITY")
                    || i.message.contains("workload_identity_provider")
            }),
            "Error message should mention workload_identity_provider: {issues:?}"
        );
    }

    #[test]
    fn build_wif_azure_with_entra_resource() {
        let mut pairs = wif_base_settings("AZURE");
        pairs.push((
            param_names::WORKLOAD_IDENTITY_ENTRA_RESOURCE,
            Setting::String("api://my-custom-app".into()),
        ));
        let settings = settings_from(&pairs);
        let config = ConnectionConfig::build(&settings).unwrap();
        match &config.auth {
            AuthConfig::WorkloadIdentity(cfg) => {
                assert_eq!(
                    cfg.provider,
                    crate::config::rest_parameters::WifProvider::Azure
                );
                assert_eq!(cfg.entra_resource.as_deref(), Some("api://my-custom-app"));
            }
            other => panic!("Expected WorkloadIdentity auth, got {other:?}"),
        }
    }

    #[test]
    fn build_wif_azure_with_client_id() {
        let mut pairs = wif_base_settings("AZURE");
        pairs.push((
            param_names::WORKLOAD_IDENTITY_AZURE_CLIENT_ID,
            Setting::String("user-assigned-mi".into()),
        ));
        let settings = settings_from(&pairs);
        let config = ConnectionConfig::build(&settings).unwrap();
        match &config.auth {
            AuthConfig::WorkloadIdentity(cfg) => {
                assert_eq!(cfg.azure_client_id.as_deref(), Some("user-assigned-mi"));
            }
            other => panic!("Expected WorkloadIdentity auth, got {other:?}"),
        }
    }

    #[test]
    fn validate_azure_impersonation_single_hop_accepted() {
        let mut pairs = wif_base_settings("AZURE");
        pairs.push((
            param_names::WORKLOAD_IDENTITY_IMPERSONATION_PATH,
            Setting::String("my-sp-client-id".into()),
        ));
        let settings = settings_from(&pairs);
        let config = ConnectionConfig::build(&settings).unwrap();
        match &config.auth {
            AuthConfig::WorkloadIdentity(cfg) => {
                assert_eq!(cfg.impersonation_path, vec!["my-sp-client-id".to_string()]);
            }
            other => panic!("Expected WorkloadIdentity auth, got {other:?}"),
        }
        let issues = validate_settings(&settings);
        assert!(
            !issues
                .iter()
                .any(|i| i.parameter == param_names::WORKLOAD_IDENTITY_IMPERSONATION_PATH.as_str()),
            "Single-hop Azure impersonation should pass validation, got: {issues:?}"
        );
    }

    #[test]
    fn validate_azure_impersonation_multi_hop_rejected() {
        let mut pairs = wif_base_settings("AZURE");
        pairs.push((
            param_names::WORKLOAD_IDENTITY_IMPERSONATION_PATH,
            Setting::String("sp-client-id-1,sp-client-id-2".into()),
        ));
        let settings = settings_from(&pairs);
        let issues = validate_settings(&settings);
        assert!(
            issues.iter().any(|i| {
                i.parameter == param_names::WORKLOAD_IDENTITY_IMPERSONATION_PATH.as_str()
                    && i.code == ValidationCode::InvalidValue
                    && i.message.contains("single-hop")
            }),
            "Multi-hop Azure impersonation should fail validation with InvalidValue, got: {issues:?}"
        );
    }

    #[test]
    fn validate_aws_external_id_rejected() {
        let mut settings = settings_from(&wif_base_settings("AWS"));
        settings.insert_any(
            "workloadIdentityAwsExternalId".into(),
            Setting::String("external-id".into()),
        );
        let issues = validate_settings(&settings);
        assert!(
            issues.iter().any(|i| {
                i.parameter == "workloadIdentityAwsExternalId"
                    && i.severity == ValidationSeverity::Error
                    && i.message.contains("not enabled")
            }),
            "Non-empty AWS external id should fail validation, got: {issues:?}"
        );
    }

    #[test]
    fn validate_azure_no_impersonation_accepted() {
        let settings = settings_from(&wif_base_settings("AZURE"));
        let issues = validate_settings(&settings);
        assert!(
            !issues
                .iter()
                .any(|i| i.parameter == param_names::WORKLOAD_IDENTITY_IMPERSONATION_PATH.as_str()),
            "Azure without impersonation should pass, got: {issues:?}"
        );
    }

    // ── WIF-only params are ignored without WORKLOAD_IDENTITY ──

    #[test]
    fn validate_wif_params_under_non_wif_auth_are_ignored_with_warnings() {
        let cases = [
            (
                param_names::WORKLOAD_IDENTITY_PROVIDER,
                Setting::String("aws".into()),
            ),
            (
                param_names::WORKLOAD_IDENTITY_ENTRA_RESOURCE,
                Setting::String("https://resource.snowflake.com".into()),
            ),
            (
                param_names::WORKLOAD_IDENTITY_AZURE_CLIENT_ID,
                Setting::String("user-assigned-mi".into()),
            ),
            (
                param_names::WORKLOAD_IDENTITY_IMPERSONATION_PATH,
                Setting::String("arn:aws:iam::123:role/A".into()),
            ),
            (
                param_names::WIF_HOST,
                Setting::String("sts.snowflake.com".into()),
            ),
            (
                param_names::WORKLOAD_IDENTITY_AWS_USE_OUTBOUND_TOKEN,
                Setting::Bool(true),
            ),
        ];
        for authenticator in [None, Some("snowflake"), Some("SNOWFLAKE_JWT")] {
            for (param, value) in &cases {
                let mut settings = minimal_password_settings();
                if let Some(authenticator) = authenticator {
                    settings.insert(
                        param_names::AUTHENTICATOR,
                        Setting::String(authenticator.into()),
                    );
                }
                settings.insert(*param, value.clone());

                let wif_issues: Vec<_> = validate_settings(&settings)
                    .into_iter()
                    .filter(|i| i.code == ValidationCode::ConflictingWifParameters)
                    .map(|i| (i.severity, i.parameter, i.message))
                    .collect();

                assert_eq!(
                    wif_issues,
                    vec![(
                        ValidationSeverity::Warning,
                        (*param).to_string(),
                        format!(
                            "{param} is ignored because authenticator is not WORKLOAD_IDENTITY"
                        ),
                    )],
                    "{param} under {authenticator:?}"
                );
            }
        }
    }

    #[test]
    fn validate_unset_aws_outbound_token_under_non_wif_auth_is_not_reported() {
        let mut settings = minimal_password_settings();
        settings.insert(
            WORKLOAD_IDENTITY_AWS_USE_OUTBOUND_TOKEN,
            Setting::Bool(false),
        );

        let issues = validate_settings(&settings);

        assert!(
            !issues
                .iter()
                .any(|i| i.code == ValidationCode::ConflictingWifParameters),
            "got: {issues:?}"
        );
    }

    #[test]
    fn build_password_auth_ignores_wif_params() {
        let mut settings = minimal_password_settings();
        settings.insert(WORKLOAD_IDENTITY_PROVIDER, Setting::String("AWS".into()));
        settings.insert(WIF_HOST, Setting::String("not a host://".into()));

        let config = ConnectionConfig::build(&settings).unwrap();

        assert!(
            matches!(config.auth, AuthConfig::Password { .. }),
            "got: {:?}",
            config.auth
        );
    }

    #[test]
    fn validate_wif_host_rejected_unless_provider_is_aws() {
        let mut azure = wif_base_settings("AZURE");
        azure.push((
            param_names::WIF_HOST,
            Setting::String("sts.example.com".into()),
        ));
        let azure_issues = validate_settings(&settings_from(&azure));
        assert!(
            azure_issues.iter().any(|i| {
                i.parameter == param_names::WIF_HOST.as_str()
                    && i.code == ValidationCode::ConflictingWifParameters
                    && i.message == "wif_host is supported only for AWS"
            }),
            "wif_host with a non-AWS provider should fail, got: {azure_issues:?}"
        );

        let mut aws = wif_base_settings("AWS");
        aws.push((
            param_names::WIF_HOST,
            Setting::String("sts.example.com".into()),
        ));
        let aws_issues = validate_settings(&settings_from(&aws));
        assert!(
            !aws_issues
                .iter()
                .any(|i| i.parameter == param_names::WIF_HOST.as_str()),
            "wif_host with AWS should be accepted, got: {aws_issues:?}"
        );
    }

    #[test]
    fn validate_wif_host_is_not_checked_until_the_provider_parses() {
        let missing = settings_from(&[
            (param_names::ACCOUNT, Setting::String("acct".into())),
            (
                param_names::HOST,
                Setting::String("acct.snowflakecomputing.com".into()),
            ),
            (
                param_names::AUTHENTICATOR,
                Setting::String("WORKLOAD_IDENTITY".into()),
            ),
            (
                param_names::WIF_HOST,
                Setting::String("sts.example.com".into()),
            ),
        ]);
        let missing_issues = validate_settings(&missing);
        assert!(
            missing_issues.iter().any(|i| {
                i.parameter == param_names::WORKLOAD_IDENTITY_PROVIDER.as_str()
                    && i.code == ValidationCode::MissingRequired
            }),
            "missing provider should be reported, got: {missing_issues:?}"
        );
        assert!(
            !missing_issues
                .iter()
                .any(|i| i.parameter == param_names::WIF_HOST.as_str()),
            "missing provider should not also reject wif_host, got: {missing_issues:?}"
        );

        let unparsed = settings_from(&[
            (param_names::ACCOUNT, Setting::String("acct".into())),
            (
                param_names::HOST,
                Setting::String("acct.snowflakecomputing.com".into()),
            ),
            (
                param_names::AUTHENTICATOR,
                Setting::String("WORKLOAD_IDENTITY".into()),
            ),
            (
                param_names::WORKLOAD_IDENTITY_PROVIDER,
                Setting::String("not-a-provider".into()),
            ),
            (
                param_names::WIF_HOST,
                Setting::String("sts.example.com".into()),
            ),
        ]);
        let unparsed_issues = validate_settings(&unparsed);
        assert!(
            unparsed_issues.iter().any(|i| {
                i.parameter == param_names::WORKLOAD_IDENTITY_PROVIDER.as_str()
                    && i.code == ValidationCode::InvalidValue
            }),
            "unparsed provider should be reported, got: {unparsed_issues:?}"
        );
        assert!(
            !unparsed_issues
                .iter()
                .any(|i| i.parameter == param_names::WIF_HOST.as_str()),
            "unparsed provider should not also reject wif_host, got: {unparsed_issues:?}"
        );
    }

    #[test]
    fn validate_wif_params_with_wif_auth_no_conflict_error() {
        // WIF params + WORKLOAD_IDENTITY auth → no ConflictingWifParameters
        let mut pairs = wif_base_settings("AWS");
        pairs.push((
            param_names::WORKLOAD_IDENTITY_ENTRA_RESOURCE,
            Setting::String("https://resource.example.com".into()),
        ));
        pairs.push((
            param_names::WORKLOAD_IDENTITY_IMPERSONATION_PATH,
            Setting::String("arn:aws:iam::123:role/A".into()),
        ));
        let settings = settings_from(&pairs);
        let issues = validate_settings(&settings);
        assert!(
            !issues
                .iter()
                .any(|i| i.code == ValidationCode::ConflictingWifParameters
                    && [
                        param_names::WORKLOAD_IDENTITY_PROVIDER,
                        param_names::WORKLOAD_IDENTITY_ENTRA_RESOURCE,
                        param_names::WORKLOAD_IDENTITY_IMPERSONATION_PATH,
                    ]
                    .iter()
                    .any(|k| i.parameter == k.as_str())),
            "WIF params with WORKLOAD_IDENTITY auth should not emit ConflictingWifParameters, got: {issues:?}"
        );
    }

    fn dpop_bound_session_issues(settings: &ParamStore) -> Vec<ValidationIssue> {
        validate_settings(settings)
            .into_iter()
            .filter(|issue| issue.parameter == ENABLE_DPOP_BOUND_SESSION.as_str())
            .collect()
    }

    fn wif_settings() -> ParamStore {
        settings_from(&[
            (param_names::ACCOUNT, Setting::String("myaccount".into())),
            (
                param_names::AUTHENTICATOR,
                Setting::String("WORKLOAD_IDENTITY".into()),
            ),
            (
                param_names::WORKLOAD_IDENTITY_PROVIDER,
                Setting::String("AWS".into()),
            ),
            (
                param_names::HOST,
                Setting::String("myaccount.snowflakecomputing.com".into()),
            ),
        ])
    }

    #[test]
    fn dpop_bound_session_conflicts_with_logins_that_cannot_bind() {
        let mut password = minimal_password_settings();
        password.insert(ENABLE_DPOP_BOUND_SESSION, Setting::Bool(true));
        let mut session_token = wif_settings();
        session_token.insert(ENABLE_DPOP_BOUND_SESSION, Setting::Bool(true));
        session_token.insert(SESSION_TOKEN, Setting::String("s".into()));
        session_token.insert(MASTER_TOKEN, Setting::String("m".into()));

        for settings in [password, session_token] {
            let issues = dpop_bound_session_issues(&settings);
            assert_eq!(issues.len(), 1, "got {issues:?}");
            assert_eq!(issues[0].code, ValidationCode::ConflictingParameters);
        }
    }

    #[test]
    fn dpop_bound_session_is_accepted_for_key_pair_workload_identity_and_oauth() {
        let key_pair = |authenticator: Option<&str>| {
            let mut settings = settings_from(&[
                (param_names::ACCOUNT, Setting::String("myaccount".into())),
                (param_names::USER, Setting::String("myuser".into())),
                (param_names::PRIVATE_KEY, Setting::String("pem".into())),
                (param_names::ENABLE_DPOP_BOUND_SESSION, Setting::Bool(true)),
            ]);
            if let Some(authenticator) = authenticator {
                settings.insert(AUTHENTICATOR, Setting::String(authenticator.into()));
            }
            settings
        };
        let mut wif = wif_settings();
        wif.insert(ENABLE_DPOP_BOUND_SESSION, Setting::Bool(true));

        let oauth = |authenticator: &str| {
            settings_from(&[
                (param_names::ACCOUNT, Setting::String("myaccount".into())),
                (
                    param_names::AUTHENTICATOR,
                    Setting::String(authenticator.into()),
                ),
                (param_names::ENABLE_DPOP_BOUND_SESSION, Setting::Bool(true)),
            ])
        };

        for settings in [
            key_pair(Some("SNOWFLAKE_JWT")),
            key_pair(None),
            wif,
            oauth("OAUTH"),
            oauth("OAUTH_AUTHORIZATION_CODE"),
            oauth("OAUTH_CLIENT_CREDENTIALS"),
        ] {
            let issues = dpop_bound_session_issues(&settings);
            assert!(issues.is_empty(), "got {issues:?}");
        }
    }

    #[test]
    fn dpop_bound_session_reaches_the_login_parameters() {
        let login_parameters = |settings: &ParamStore| {
            LoginParameters::from_connection_config(
                &ConnectionConfig::build(settings).unwrap(),
                crate::config::rest_parameters::test_fixtures::test_client_info(),
                None,
                None,
                true,
                BrowserHooks::default(),
            )
        };
        let mut bound = wif_settings();
        bound.insert(ENABLE_DPOP_BOUND_SESSION, Setting::Bool(true));

        assert!(login_parameters(&bound).enable_dpop_bound_session);
        assert!(!login_parameters(&wif_settings()).enable_dpop_bound_session);
    }
}
