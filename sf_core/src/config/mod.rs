pub mod config_manager;
pub mod configured_redirect_uri;
pub mod connection_config;
pub mod connection_url_parser;
mod error_context;
pub(crate) use error_context::{ConfigErrorClass, ConfigErrorContext};
pub mod ini_loader;
pub mod logging_config_loader;
pub mod logout;
pub mod param_registry;
pub mod param_store;
mod private_key;
mod token;
pub use connection_url_parser::{DsnError, ParsedDsn, parse_dsn};
pub use ini_loader::{IniConfig, get_ini_config, load_ini_files, read_ini_snapshot};
pub use logging_config_loader::{logging_config_from_ini, logging_config_from_toml_section};
pub use param_registry::ParamKey;
pub use param_registry::ParamScope;
pub use param_registry::param_names;
pub use param_store::ParamStore;
pub mod path_resolver;
pub mod resolver;
pub mod rest_parameters;
pub mod retry;
pub use retry::TimeoutConfig;
pub mod settings;
pub mod toml_loader;

use error_trace::ErrorTrace;
use snafu::{Location, Snafu};

pub(crate) const AUTHENTICATOR_ALLOWED_VALUES: &str = "Allowed values are snowflake, snowflake_jwt, snowflake_password, programmatic_access_token, pat_with_external_session, username_password_mfa, externalbrowser, oauth, oauth_client_credentials, oauth_authorization_code, workload_identity or an https:// URL for native Okta SSO (case-insensitive)";

#[derive(Debug, Snafu, ErrorTrace)]
pub enum ConfigError {
    #[snafu(display("Missing required parameter: {parameter}"))]
    MissingParameter {
        parameter: String,
        #[snafu(implicit)]
        location: Location,
    },
    /// One of two interchangeable parameters is required and neither is set.
    /// `parameter` stays a canonical registry key so wrappers can resolve it;
    /// `alternative` is named in the message only.
    #[snafu(display("Missing required parameter: {parameter} or {alternative}"))]
    #[snafu(visibility(pub(crate)))]
    MissingEitherParameter {
        parameter: String,
        alternative: String,
        #[snafu(implicit)]
        location: Location,
    },
    #[snafu(display("Invalid value '{value}' for parameter '{parameter}' - {explanation}"))]
    #[snafu(visibility(pub(crate)))]
    InvalidParameterValue {
        parameter: String,
        value: String,
        explanation: String,
        #[snafu(implicit)]
        location: Location,
    },
    #[snafu(display("Conflicting parameters: {explanation}"))]
    ConflictingParameters {
        parameter: String,
        value: String,
        explanation: String,
        #[snafu(implicit)]
        location: Location,
    },
    #[snafu(display("Failed to read config file at {path}: {source}"))]
    ConfigFileRead {
        path: String,
        source: std::io::Error,
        #[snafu(implicit)]
        location: Location,
    },
    #[snafu(display("Failed to parse TOML from {path}: {source}"))]
    TomlParse {
        path: String,
        #[snafu(source(from(toml::de::Error, Box::new)))]
        source: Box<toml::de::Error>,
        #[snafu(implicit)]
        location: Location,
    },
    #[snafu(display("Failed to parse INI: {message}"))]
    IniParse {
        message: String,
        #[snafu(implicit)]
        location: Location,
    },
    #[snafu(display("sf.odbc.ini has already been loaded"))]
    IniAlreadyLoaded {
        #[snafu(implicit)]
        location: Location,
    },
    #[snafu(display("Insecure file permissions on {path}: {reason}"))]
    InsecurePermissions {
        path: String,
        reason: String,
        #[snafu(implicit)]
        location: Location,
    },
    #[snafu(display("Connection '{name}' not found in config files"))]
    ConnectionNotFound {
        name: String,
        #[snafu(implicit)]
        location: Location,
    },
    #[snafu(display(
        "Could not determine platform config directory. Set SNOWFLAKE_HOME environment variable to specify the configuration directory."
    ))]
    ConfigDirNotFound {
        #[snafu(implicit)]
        location: Location,
    },
    #[snafu(display(
        "Configuration validation failed ({} issue(s)): {}",
        issues.len(),
        issues
            .iter()
            .map(|i| format!("{}: {}", i.parameter, i.message))
            .collect::<Vec<_>>()
            .join("; ")
    ))]
    Validation {
        issues: Vec<crate::config::connection_config::ValidationIssue>,
        #[snafu(implicit)]
        location: Location,
    },
}
