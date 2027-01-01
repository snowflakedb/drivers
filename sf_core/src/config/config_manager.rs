use super::connection_config::{ValidationCode, ValidationIssue, ValidationSeverity};
use super::param_registry::{ValueType, Wrapper};
use super::path_resolver::{ConfigPaths, get_config_paths};
use super::settings::Setting;
use super::toml_loader::{FilePermissionCheck, load_toml_file};
use super::{ConfigError, ConnectionNotFoundSnafu, ValidationSnafu};
use crate::apis::database_driver_v1::validation::{
    resolve_toml_options, unknown_parameter_warning, value_type_names,
};
use crate::env_vars;
use std::collections::HashMap;

/// Load configuration for a specific connection from TOML files
pub fn load_connection_config(
    connection_name: &str,
) -> Result<HashMap<String, Setting>, ConfigError> {
    let paths = get_config_paths()?;
    load_connection_config_with_paths(connection_name, &paths, FilePermissionCheck::Enabled)
}

/// Load configuration for a specific connection using explicit config paths.
///
/// Pass `FilePermissionCheck::UnsafeDisabled` to bypass file-permission checks
/// on `config.toml` and `connections.toml` (mirrors the
/// `unsafe_skip_file_permissions_check` connection parameter).
pub fn load_connection_config_with_paths(
    connection_name: &str,
    paths: &ConfigPaths,
    permission_check: FilePermissionCheck,
) -> Result<HashMap<String, Setting>, ConfigError> {
    load_connection_config_for_wrapper(connection_name, paths, permission_check, None)
}

/// Like [`load_connection_config_with_paths`], resolving TOML keys for
/// `wrapper`.
///
/// For a wrapper that [`Wrapper::drops_unknown_options`], each TOML table goes
/// through [`resolve_toml_options`]: a value of the wrong type fails with
/// [`ConfigError::Validation`] naming the TOML key, and an unknown key is
/// logged as a warning and dropped.
pub fn load_connection_config_for_wrapper(
    connection_name: &str,
    paths: &ConfigPaths,
    permission_check: FilePermissionCheck,
    wrapper: Option<Wrapper>,
) -> Result<HashMap<String, Setting>, ConfigError> {
    let empty_toml = toml::Value::Table(toml::map::Map::new());

    let config_toml = match &paths.config_file {
        Some(p) => load_toml_file(p, permission_check)?,
        None => empty_toml.clone(),
    };
    let connections_toml = match &paths.connections_file {
        Some(p) => load_toml_file(p, permission_check)?,
        None => empty_toml,
    };

    let tables = [
        config_toml
            .get("connections")
            .and_then(|v| v.as_table())
            .and_then(|section| section.get(connection_name))
            .and_then(|v| v.as_table()),
        connections_toml
            .get(connection_name)
            .and_then(|v| v.as_table()),
    ];

    let mut settings = HashMap::new();
    let mut found_table = false;
    for table in tables.into_iter().flatten() {
        found_table = true;
        match wrapper {
            Some(wrapper) if wrapper.drops_unknown_options() => {
                settings.extend(resolve_toml_table(wrapper, table)?)
            }
            _ => {
                let registry = super::param_registry::registry();
                let flavor = wrapper.unwrap_or(Wrapper::Python);
                let raw = table.iter().filter_map(|(key, value)| {
                    toml_value_to_setting(value).map(|s| (key.clone(), s))
                });
                settings.extend(raw.map(|(key, setting)| {
                    let canonical = registry
                        .resolve_toml_option_for(flavor, &key)
                        .map(|resolved| resolved.def.canonical_name.into())
                        .unwrap_or(key);
                    (canonical, setting)
                }));
            }
        }
    }

    let missing = if wrapper.is_some_and(Wrapper::drops_unknown_options) {
        !found_table
    } else {
        settings.is_empty()
    };
    if missing {
        return ConnectionNotFoundSnafu {
            name: connection_name,
        }
        .fail();
    }

    Ok(settings)
}

fn resolve_toml_table(
    wrapper: Wrapper,
    table: &toml::map::Map<String, toml::Value>,
) -> Result<HashMap<String, Setting>, ConfigError> {
    let registry = super::param_registry::registry();
    let mut entries: Vec<(&String, &toml::Value)> = table.iter().collect();
    entries.sort_by(|(a, _), (b, _)| a.cmp(b));

    let mut scalars = Vec::with_capacity(entries.len());
    let mut non_scalar_issues = Vec::new();
    for (key, value) in entries {
        if let Some(setting) = toml_value_to_setting(value) {
            scalars.push((key.clone(), setting));
        } else if let Some(resolved) = registry.resolve_toml_option_for(wrapper, key) {
            let got = if matches!(value, toml::Value::Array(_))
                && resolved.def.value_type == ValueType::StringList
            {
                "array with non-string elements"
            } else {
                value.type_str()
            };
            non_scalar_issues.push(ValidationIssue {
                severity: ValidationSeverity::Error,
                parameter: key.clone(),
                message: format!(
                    "Expected type {} for parameter '{key}', got {got}",
                    value_type_names(resolved.def.value_type, resolved.def.additional_value_type),
                ),
                code: ValidationCode::InvalidType,
            });
        } else {
            non_scalar_issues.push(unknown_parameter_warning(key));
        }
    }

    let (resolved, mut issues) = resolve_toml_options(wrapper, scalars);
    issues.extend(non_scalar_issues);
    let (errors, warnings): (Vec<_>, Vec<_>) = issues
        .into_iter()
        .partition(|issue| issue.severity == ValidationSeverity::Error);
    for warning in &warnings {
        tracing::warn!("{}", warning.message);
    }
    if !errors.is_empty() {
        return ValidationSnafu { issues: errors }.fail();
    }
    Ok(resolved)
}

/// Determine the default connection name to use for bare `connect()` calls.
///
/// Resolution order (matches legacy `snowflake-connector-python`):
///   1. `SNOWFLAKE_DEFAULT_CONNECTION_NAME` environment variable.
///   2. `default_connection_name` root scalar in `config.toml`.
///   3. Literal `"default"`.
///
/// Note: an empty `SNOWFLAKE_DEFAULT_CONNECTION_NAME` is treated as absent,
/// which differs from the legacy Python driver (which would look up a profile
/// named `""`).  The universal driver's behavior is intentional: an empty env
/// var is almost certainly a misconfiguration, and treating it as absent lets
/// the next resolution step apply rather than immediately erroring.
///
/// `permission_check` controls whether file-permission checks are applied when
/// reading `config.toml` (pass `UnsafeDisabled` only when
/// `unsafe_skip_file_permissions_check` is set).
pub(crate) fn get_default_connection_name_with_paths(
    paths: &ConfigPaths,
    permission_check: FilePermissionCheck,
) -> Result<String, ConfigError> {
    let env_override = std::env::var(env_vars::SNOWFLAKE_DEFAULT_CONNECTION_NAME).ok();
    resolve_default_connection_name(paths, env_override, permission_check)
}

/// Inner helper that takes the env value as a parameter for testability,
/// mirroring `path_resolver::resolve_snowflake_home`.
fn resolve_default_connection_name(
    paths: &ConfigPaths,
    env_override: Option<String>,
    permission_check: FilePermissionCheck,
) -> Result<String, ConfigError> {
    if let Some(name) = env_override
        && !name.is_empty()
    {
        return Ok(name);
    }

    if let Some(config_path) = &paths.config_file {
        let config_toml = load_toml_file(config_path, permission_check)?;
        if let Some(name) = config_toml
            .get("default_connection_name")
            .and_then(|v| v.as_str())
            && !name.is_empty()
        {
            return Ok(name.to_owned());
        }
    }

    Ok("default".to_owned())
}

/// Load all connections from config files
pub fn load_all_connections(
    permission_check: FilePermissionCheck,
) -> Result<HashMap<String, HashMap<String, Setting>>, ConfigError> {
    let paths = get_config_paths()?;
    load_all_connections_with_paths(&paths, permission_check)
}

/// Load all connections using explicit config paths
pub fn load_all_connections_with_paths(
    paths: &ConfigPaths,
    permission_check: FilePermissionCheck,
) -> Result<HashMap<String, HashMap<String, Setting>>, ConfigError> {
    let mut all_connections = HashMap::new();
    let empty_toml = toml::Value::Table(toml::map::Map::new());

    let config_toml = match &paths.config_file {
        Some(p) => load_toml_file(p, permission_check)?,
        None => empty_toml.clone(),
    };
    if let Some(connections_section) = config_toml.get("connections").and_then(|v| v.as_table()) {
        for (conn_name, conn_config) in connections_section {
            if let Some(table) = conn_config.as_table() {
                let mut settings = HashMap::new();
                for (key, value) in table {
                    if let Some(setting) = toml_value_to_setting(value) {
                        settings.insert(key.clone(), setting);
                    }
                }
                all_connections.insert(conn_name.clone(), settings);
            }
        }
    }

    let connections_toml = match &paths.connections_file {
        Some(p) => load_toml_file(p, permission_check)?,
        None => empty_toml,
    };
    if let Some(table) = connections_toml.as_table() {
        for (conn_name, conn_config) in table {
            if let Some(config_table) = conn_config.as_table() {
                let settings = all_connections
                    .entry(conn_name.clone())
                    .or_insert_with(HashMap::new);
                for (key, value) in config_table {
                    if let Some(setting) = toml_value_to_setting(value) {
                        settings.insert(key.clone(), setting);
                    }
                }
            }
        }
    }

    Ok(all_connections)
}

/// Convert a TOML value to a Setting
fn toml_value_to_setting(value: &toml::Value) -> Option<Setting> {
    match value {
        toml::Value::String(s) => Some(Setting::String(s.clone())),
        toml::Value::Integer(i) => Some(Setting::Int(*i)),
        toml::Value::Float(f) => Some(Setting::Double(*f)),
        toml::Value::Boolean(b) => Some(Setting::Bool(*b)),
        toml::Value::Array(items) => items
            .iter()
            .map(|item| item.as_str().map(str::to_owned))
            .collect::<Option<Vec<String>>>()
            .map(Setting::StringList),
        _ => None,
    }
}

/// Load a specific section from config.toml (not affected by connections.toml)
///
/// Supports both simple and nested sections:
/// - `load_config_section("log")` loads `[log]`
/// - `load_config_section("database.pool")` loads `[database.pool]`
///
/// Returns None if the section doesn't exist or if it's a connections section
pub fn load_config_section(
    section_name: &str,
    permission_check: FilePermissionCheck,
) -> Result<Option<HashMap<String, Setting>>, ConfigError> {
    let paths = get_config_paths()?;
    load_config_section_with_paths(section_name, &paths, permission_check)
}

/// Load a specific section from config.toml using explicit config paths
pub fn load_config_section_with_paths(
    section_name: &str,
    paths: &ConfigPaths,
    permission_check: FilePermissionCheck,
) -> Result<Option<HashMap<String, Setting>>, ConfigError> {
    let config_toml = match &paths.config_file {
        Some(p) => load_toml_file(p, permission_check)?,
        None => return Ok(None),
    };

    if section_name == "connections" || section_name.starts_with("connections.") {
        return Ok(None);
    }

    let path_parts: Vec<&str> = section_name.split('.').collect();
    let mut current_value = &config_toml;

    for part in path_parts {
        match current_value.get(part) {
            Some(value) => current_value = value,
            None => return Ok(None),
        }
    }

    if let Some(section_table) = current_value.as_table() {
        let mut settings = HashMap::new();
        for (key, value) in section_table {
            if let Some(setting) = toml_value_to_setting(value) {
                settings.insert(key.clone(), setting);
            }
        }
        return Ok(Some(settings));
    }

    Ok(None)
}

/// Load and merge every config source into a single TOML document.
///
/// Resolves the platform default config paths, then delegates to
/// [`load_all_config_merged_toml_with_paths`].
pub fn load_all_config_merged_toml() -> Result<toml::Value, ConfigError> {
    let paths = get_config_paths()?;
    load_all_config_merged_toml_with_paths(&paths, FilePermissionCheck::Enabled)
}

/// Load and merge every config source using explicit config paths.
///
/// Returns the full `config.toml` document with **all nesting preserved**, so
/// arbitrarily deep tables such as `[cli.plugins.<name>]` survive intact (the
/// caller serializes the result to JSON). This is deliberately not flattened
/// into a section→key→scalar map: that representation silently drops nested
/// sub-tables, which is exactly the kind of config the CLI stores under `cli`.
///
/// Only reads files for which a path is provided (`Some`). When a path is
/// `None`, that file is skipped entirely — no fallback to platform defaults.
///
/// When a `connections_file` is present and contains at least one connection,
/// its contents **replace** the `connections` table from `config_file` rather
/// than merging, matching the precedence used elsewhere in the driver.
///
/// Pass `FilePermissionCheck::UnsafeDisabled` to bypass file-permission checks.
pub fn load_all_config_merged_toml_with_paths(
    paths: &ConfigPaths,
    permission_check: FilePermissionCheck,
) -> Result<toml::Value, ConfigError> {
    let empty_table = || toml::Value::Table(toml::map::Map::new());

    let mut merged = match &paths.config_file {
        Some(p) => load_toml_file(p, permission_check)?,
        None => empty_table(),
    };

    // Guarantee a table at the root so callers always receive an object.
    if !merged.is_table() {
        merged = empty_table();
    }

    let connections_toml = match &paths.connections_file {
        Some(p) => load_toml_file(p, permission_check)?,
        None => empty_table(),
    };

    // connections.toml replaces config.toml's connections entirely when non-empty.
    if let Some(conn_table) = connections_toml.as_table()
        && !conn_table.is_empty()
        && let Some(root_table) = merged.as_table_mut()
    {
        root_table.insert("connections".to_string(), connections_toml.clone());
    }

    Ok(merged)
}

pub fn load_all_config_json(
    config_file: Option<std::path::PathBuf>,
    connections_file: Option<std::path::PathBuf>,
    permission_check: FilePermissionCheck,
) -> Result<serde_json::Value, ConfigError> {
    let paths = if config_file.is_some() || connections_file.is_some() {
        ConfigPaths {
            config_file,
            connections_file,
        }
    } else {
        get_config_paths()?
    };
    let merged = load_all_config_merged_toml_with_paths(&paths, permission_check)?;
    Ok(toml_value_to_json(&merged))
}

/// Recursively convert a TOML value into a JSON value, preserving all nesting.
///
/// Used to hand the full merged config document to Python via `json.loads`.
/// Unlike a scalar-only flattening, nested tables (e.g. `[cli.plugins.<name>]`)
/// and arrays are carried through intact.
fn toml_value_to_json(value: &toml::Value) -> serde_json::Value {
    match value {
        toml::Value::String(s) => serde_json::Value::String(s.clone()),
        toml::Value::Integer(i) => serde_json::Value::Number((*i).into()),
        toml::Value::Float(f) => serde_json::Number::from_f64(*f)
            .map(serde_json::Value::Number)
            .unwrap_or(serde_json::Value::Null),
        toml::Value::Boolean(b) => serde_json::Value::Bool(*b),
        // TOML datetimes have no JSON counterpart; emit their RFC 3339 string.
        toml::Value::Datetime(dt) => serde_json::Value::String(dt.to_string()),
        toml::Value::Array(arr) => {
            serde_json::Value::Array(arr.iter().map(toml_value_to_json).collect())
        }
        toml::Value::Table(table) => serde_json::Value::Object(
            table
                .iter()
                .map(|(k, v)| (k.clone(), toml_value_to_json(v)))
                .collect(),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::param_names;
    use crate::config::path_resolver::ConfigPaths;
    use std::fs;
    use tempfile::TempDir;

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

    fn load_nodejs_profile(dir: &TempDir) -> Result<HashMap<String, Setting>, ConfigError> {
        load_connection_config_for_wrapper(
            "test",
            &make_paths(dir),
            FilePermissionCheck::Enabled,
            Some(Wrapper::NodeJs),
        )
    }

    fn logged_warnings(body: impl FnOnce()) -> Vec<String> {
        use std::sync::{Arc, Mutex};
        use tracing::Subscriber;
        use tracing_subscriber::Layer;
        use tracing_subscriber::layer::{Context, SubscriberExt};

        struct Capture(Arc<Mutex<Vec<String>>>);

        impl<S: Subscriber> Layer<S> for Capture {
            fn on_event(&self, event: &tracing::Event<'_>, _ctx: Context<'_, S>) {
                let normalized = crate::logging::normalize_event(event);
                if normalized.level == 1 {
                    self.0
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner())
                        .push(normalized.message);
                }
            }
        }

        let warnings = Arc::new(Mutex::new(Vec::new()));
        let _callsite_interest = crate::logging::per_thread_callsite_interest();
        let subscriber = tracing_subscriber::registry().with(Capture(Arc::clone(&warnings)));
        tracing::subscriber::with_default(subscriber, body);
        warnings
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    #[test]
    fn nodejs_profile_accepts_old_driver_spellings() {
        let temp_dir = TempDir::new().unwrap();
        write_config(
            &temp_dir,
            "connections.toml",
            r#"
[test]
account = "acct"
user = "alice"
privateKeyPath = "/tmp/key.p8"
jwt_timeout = 30
browser_action_timeout = 120000
timeout = 500
crl_download_timeout = 3000
crl_cache_validity_time = 86400000
private_key_pass = "secret"
disable_saml_url_check = true
crl_allow_certificates_without_crl_url = true
accessUrl = "https://acct.snowflakecomputing.com"
oauth_client_id = "cid"
workloadIdentityProvider = "AWS"
client_session_keep_alive = true
"#,
        );

        let settings = load_nodejs_profile(&temp_dir).unwrap();

        assert!(
            matches!(settings.get(param_names::USER.as_str()), Some(Setting::String(v)) if v == "alice")
        );
        assert!(matches!(
            settings.get(param_names::PRIVATE_KEY_FILE.as_str()),
            Some(Setting::String(v)) if v == "/tmp/key.p8"
        ));
        assert!(matches!(
            settings.get(param_names::JWT_TIMEOUT.as_str()),
            Some(Setting::Int(30))
        ));
        assert!(matches!(
            settings.get(param_names::AUTHENTICATION_TIMEOUT.as_str()),
            Some(Setting::Int(120))
        ));
        assert!(matches!(
            settings.get(param_names::RETRY_TIMEOUT.as_str()),
            Some(Setting::Int(1))
        ));
        assert!(matches!(
            settings.get(param_names::CRL_HTTP_TIMEOUT.as_str()),
            Some(Setting::Int(3))
        ));
        assert!(matches!(
            settings.get(param_names::CRL_VALIDITY_TIME.as_str()),
            Some(Setting::Int(86400))
        ));
        assert!(matches!(
            settings.get(param_names::PRIVATE_KEY_PASSWORD.as_str()),
            Some(Setting::String(v)) if v == "secret"
        ));
        assert!(matches!(
            settings.get(param_names::DISABLE_SAML_URL_CHECK.as_str()),
            Some(Setting::Bool(true))
        ));
        assert!(matches!(
            settings.get(param_names::CRL_ALLOW_CERTIFICATES_WITHOUT_CRL_URL.as_str()),
            Some(Setting::Bool(true))
        ));
        assert!(matches!(
            settings.get(param_names::SERVER_URL.as_str()),
            Some(Setting::String(v)) if v == "https://acct.snowflakecomputing.com"
        ));
        assert!(matches!(
            settings.get(param_names::OAUTH_CLIENT_ID.as_str()),
            Some(Setting::String(v)) if v == "cid"
        ));
        assert!(matches!(
            settings.get(param_names::WORKLOAD_IDENTITY_PROVIDER.as_str()),
            Some(Setting::String(v)) if v == "AWS"
        ));
        assert!(matches!(
            settings.get(param_names::CLIENT_SESSION_KEEP_ALIVE.as_str()),
            Some(Setting::Bool(true))
        ));
    }

    #[test]
    fn nodejs_profile_coerces_toml_string_values() {
        let temp_dir = TempDir::new().unwrap();
        write_config(
            &temp_dir,
            "connections.toml",
            r#"
[test]
account = "acct"
jwt_timeout = "30"
browser_action_timeout = "120000"
disable_saml_url_check = "true"
"#,
        );

        let settings = load_nodejs_profile(&temp_dir).unwrap();

        assert!(matches!(
            settings.get(param_names::JWT_TIMEOUT.as_str()),
            Some(Setting::Int(30))
        ));
        assert!(matches!(
            settings.get(param_names::AUTHENTICATION_TIMEOUT.as_str()),
            Some(Setting::Int(120))
        ));
        assert!(matches!(
            settings.get(param_names::DISABLE_SAML_URL_CHECK.as_str()),
            Some(Setting::Bool(true))
        ));
    }

    #[test]
    fn nodejs_profile_merges_config_toml_and_connections_toml_across_spellings() {
        let temp_dir = TempDir::new().unwrap();
        write_config(
            &temp_dir,
            "config.toml",
            r#"
[connections.test]
account = "acct"
user = "from_config"
private_key_file = "/from_config.p8"
jwt_timeout = 30
"#,
        );
        write_config(
            &temp_dir,
            "connections.toml",
            r#"
[test]
username = "from_connections"
privateKeyPath = "/from_connections.p8"
clientSessionKeepAlive = true
"#,
        );

        let settings = load_nodejs_profile(&temp_dir).unwrap();

        assert!(
            matches!(settings.get(param_names::ACCOUNT.as_str()), Some(Setting::String(v)) if v == "acct")
        );
        assert!(matches!(
            settings.get(param_names::USER.as_str()),
            Some(Setting::String(v)) if v == "from_connections"
        ));
        assert!(matches!(
            settings.get(param_names::PRIVATE_KEY_FILE.as_str()),
            Some(Setting::String(v)) if v == "/from_connections.p8"
        ));
        assert!(matches!(
            settings.get(param_names::JWT_TIMEOUT.as_str()),
            Some(Setting::Int(30))
        ));
        assert!(matches!(
            settings.get(param_names::CLIENT_SESSION_KEEP_ALIVE.as_str()),
            Some(Setting::Bool(true))
        ));
    }

    #[test]
    fn nodejs_profile_keeps_the_alphabetically_last_of_two_spellings_like_other_wrappers() {
        for content in [
            "[test]\naccount = \"acct\"\nprivate_key_file = \"/b.p8\"\nprivateKeyPath = \"/a.p8\"\n",
            "[test]\naccount = \"acct\"\nprivateKeyPath = \"/a.p8\"\nprivate_key_file = \"/b.p8\"\n",
        ] {
            let temp_dir = TempDir::new().unwrap();
            write_config(&temp_dir, "connections.toml", content);

            let settings = load_nodejs_profile(&temp_dir).unwrap();

            assert!(matches!(
                settings.get(param_names::PRIVATE_KEY_FILE.as_str()),
                Some(Setting::String(v)) if v == "/b.p8"
            ));
        }
    }

    #[test]
    fn nodejs_profile_drops_unknown_keys() {
        let temp_dir = TempDir::new().unwrap();
        write_config(
            &temp_dir,
            "connections.toml",
            r#"
[test]
account = "acct"
notARealOption = "x"
not_a_real_option = "y"
private_key_file_pwd = "python-spelling"
private_key_password = "core-spelling"
server_url = "https://core-spelling.snowflakecomputing.com"
JWT_TIMEOUT = 30
Private_Key_Pass = "mixed-case"
"#,
        );

        let settings = load_nodejs_profile(&temp_dir).unwrap();

        assert_eq!(settings.len(), 1);
        assert!(settings.contains_key(param_names::ACCOUNT.as_str()));
    }

    #[test]
    fn nodejs_profile_logs_unknown_parameter_warnings_for_both_toml_files() {
        let temp_dir = TempDir::new().unwrap();
        write_config(
            &temp_dir,
            "config.toml",
            r#"
[connections.test]
account = "from-config"
not_a_real_option = "from-config"
"#,
        );
        write_config(
            &temp_dir,
            "connections.toml",
            r#"
[test]
account = "from-connections"
private_key_file_pwd = "python-spelling"
"#,
        );

        let warnings = logged_warnings(|| {
            let settings = load_nodejs_profile(&temp_dir).unwrap();
            assert!(matches!(
                settings.get(param_names::ACCOUNT.as_str()),
                Some(Setting::String(value)) if value == "from-connections"
            ));
            assert!(!settings.contains_key("not_a_real_option"));
            assert!(!settings.contains_key("private_key_file_pwd"));
        });

        assert_eq!(
            warnings,
            vec![
                "Unknown parameter 'not_a_real_option'".to_string(),
                "Unknown parameter 'private_key_file_pwd'".to_string(),
            ]
        );
    }

    #[test]
    fn logged_warnings_captures_a_callsite_first_hit_on_another_thread() {
        fn emit_probe_warning() {
            tracing::warn!("capture probe");
        }

        let warnings = logged_warnings(|| {
            std::thread::scope(|s| {
                s.spawn(emit_probe_warning).join().expect("sibling thread");
            });
            emit_probe_warning();
        });

        assert_eq!(warnings, vec!["capture probe".to_string()]);
    }

    #[test]
    fn nodejs_profile_rejects_a_wrongly_typed_value_under_its_profile_key() {
        for (line, expected_key, expected_message) in [
            (
                "jwtTimeout = \"not-a-number\"",
                "jwtTimeout",
                "Expected type Int for parameter 'jwtTimeout', got String",
            ),
            (
                "jwt_timeout = \"not-a-number\"",
                "jwt_timeout",
                "Expected type Int for parameter 'jwt_timeout', got String",
            ),
            (
                "client_session_keep_alive = \"not-a-bool\"",
                "client_session_keep_alive",
                "Expected type Bool for parameter 'client_session_keep_alive', got String",
            ),
            (
                "retry_timeout = true",
                "retry_timeout",
                "Expected type Int for parameter 'retry_timeout', got Bool",
            ),
        ] {
            let temp_dir = TempDir::new().unwrap();
            write_config(
                &temp_dir,
                "connections.toml",
                &format!("[test]\naccount = \"acct\"\n{line}\n"),
            );

            let err = load_nodejs_profile(&temp_dir).unwrap_err();

            let ConfigError::Validation { issues, .. } = err else {
                panic!("expected a validation error for {line}, got {err:?}");
            };
            assert_eq!(issues.len(), 1);
            assert_eq!(issues[0].parameter, expected_key);
            assert_eq!(issues[0].message, expected_message);
        }
    }

    #[test]
    fn non_nodejs_profile_keeps_unknown_keys() {
        for wrapper in [
            None,
            Some(Wrapper::Python),
            Some(Wrapper::Jdbc),
            Some(Wrapper::Odbc),
            Some(Wrapper::DotNet),
        ] {
            let temp_dir = TempDir::new().unwrap();
            write_config(
                &temp_dir,
                "connections.toml",
                r#"
[test]
account = "acct"
notARealOption = "x"
private_key_file_pwd = "secret"
privateKeyPath = "/untouched.p8"
"#,
            );

            let settings = load_connection_config_for_wrapper(
                "test",
                &make_paths(&temp_dir),
                FilePermissionCheck::Enabled,
                wrapper,
            )
            .unwrap();

            assert!(settings.contains_key("notARealOption"));
            assert!(matches!(
                settings.get(param_names::PRIVATE_KEY_PASSWORD.as_str()),
                Some(Setting::String(v)) if v == "secret"
            ));
            assert!(matches!(
                settings.get("privateKeyPath"),
                Some(Setting::String(v)) if v == "/untouched.p8"
            ));
            assert!(!settings.contains_key(param_names::PRIVATE_KEY_FILE.as_str()));
        }
    }

    #[test]
    fn nodejs_profile_rejects_non_scalar_value_for_known_key_and_drops_unknown_non_scalar() {
        let temp_dir = TempDir::new().unwrap();
        write_config(
            &temp_dir,
            "connections.toml",
            "[test]\naccount = \"acct\"\njwtTimeout = [1, 2]\n",
        );

        let err = load_nodejs_profile(&temp_dir).unwrap_err();
        let ConfigError::Validation { issues, .. } = err else {
            panic!("expected validation error, got {err:?}");
        };
        assert_eq!(issues.len(), 1);
        assert_eq!(issues[0].parameter, "jwtTimeout");
        assert_eq!(
            issues[0].message,
            "Expected type Int for parameter 'jwtTimeout', got array"
        );

        let temp_dir = TempDir::new().unwrap();
        write_config(
            &temp_dir,
            "connections.toml",
            "[test]\naccount = \"acct\"\nunknown_list = [1, 2]\n",
        );
        let settings = load_nodejs_profile(&temp_dir).unwrap();
        assert_eq!(settings.len(), 1);
        assert!(settings.contains_key(param_names::ACCOUNT.as_str()));
    }

    #[test]
    fn nodejs_profile_with_only_unknown_keys_is_found_while_non_nodejs_empty_stays_not_found() {
        let temp_dir = TempDir::new().unwrap();
        write_config(
            &temp_dir,
            "connections.toml",
            "[test]\nnot_a_real_option = \"x\"\n",
        );
        let settings = load_nodejs_profile(&temp_dir).unwrap();
        assert!(settings.is_empty());

        let missing = load_connection_config_for_wrapper(
            "missing",
            &make_paths(&temp_dir),
            FilePermissionCheck::Enabled,
            Some(Wrapper::NodeJs),
        )
        .unwrap_err();
        assert!(matches!(missing, ConfigError::ConnectionNotFound { .. }));

        let empty_dir = TempDir::new().unwrap();
        write_config(&empty_dir, "connections.toml", "[test]\n");
        for wrapper in [
            None,
            Some(Wrapper::Python),
            Some(Wrapper::Jdbc),
            Some(Wrapper::Odbc),
            Some(Wrapper::DotNet),
        ] {
            let err = load_connection_config_for_wrapper(
                "test",
                &make_paths(&empty_dir),
                FilePermissionCheck::Enabled,
                wrapper,
            )
            .unwrap_err();
            assert!(
                matches!(err, ConfigError::ConnectionNotFound { .. }),
                "expected ConnectionNotFound for empty table under {wrapper:?}, got {err:?}"
            );
        }
    }

    #[test]
    fn test_toml_value_to_setting() {
        let string_val = toml::Value::String("test".to_string());
        assert!(matches!(
            toml_value_to_setting(&string_val),
            Some(Setting::String(_))
        ));

        let int_val = toml::Value::Integer(42);
        assert!(matches!(
            toml_value_to_setting(&int_val),
            Some(Setting::Int(42))
        ));

        let float_val = toml::Value::Float(1.23);
        assert!(matches!(
            toml_value_to_setting(&float_val),
            Some(Setting::Double(_))
        ));

        let bool_val = toml::Value::Boolean(true);
        assert!(matches!(
            toml_value_to_setting(&bool_val),
            Some(Setting::Bool(true))
        ));
    }

    #[test]
    fn test_load_connection_config() {
        let temp_dir = TempDir::new().unwrap();
        let paths = make_paths(&temp_dir);
        write_config(
            &temp_dir,
            "connections.toml",
            r#"
[testconn]
account = "myaccount"
user = "myuser"
password = "mypass"
"#,
        );

        let result =
            load_connection_config_with_paths("testconn", &paths, FilePermissionCheck::Enabled);
        assert!(result.is_ok());

        let settings = result.unwrap();
        assert!(matches!(
            settings.get(param_names::ACCOUNT.as_str()),
            Some(Setting::String(_))
        ));
        assert!(matches!(
            settings.get(param_names::USER.as_str()),
            Some(Setting::String(_))
        ));
    }

    #[test]
    fn test_connection_not_found() {
        let temp_dir = TempDir::new().unwrap();
        let paths = make_paths(&temp_dir);

        let result =
            load_connection_config_with_paths("nonexistent", &paths, FilePermissionCheck::Enabled);
        assert!(result.is_err());
        assert!(result.unwrap_err().to_string().contains("not found"));
    }

    #[test]
    fn test_connections_toml_overrides_config_toml() {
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

        let result =
            load_connection_config_with_paths("testconn", &paths, FilePermissionCheck::Enabled);
        assert!(result.is_ok());

        let settings = result.unwrap();
        if let Some(Setting::String(account)) = settings.get(param_names::ACCOUNT.as_str()) {
            assert_eq!(account, "connections_account");
        } else {
            panic!("Expected account setting");
        }

        if let Some(Setting::String(user)) = settings.get(param_names::USER.as_str()) {
            assert_eq!(user, "config_user");
        } else {
            panic!("Expected user setting");
        }
    }

    #[test]
    fn test_load_all_connections() {
        let temp_dir = TempDir::new().unwrap();
        let paths = make_paths(&temp_dir);
        write_config(
            &temp_dir,
            "connections.toml",
            r#"
[conn1]
account = "account1"

[conn2]
account = "account2"
"#,
        );

        let result = load_all_connections_with_paths(&paths, FilePermissionCheck::Enabled);
        assert!(result.is_ok());

        let all_conns = result.unwrap();
        assert_eq!(all_conns.len(), 2);
        assert!(all_conns.contains_key("conn1"));
        assert!(all_conns.contains_key("conn2"));
    }

    #[test]
    fn test_load_config_section() {
        let temp_dir = TempDir::new().unwrap();
        let paths = make_paths(&temp_dir);
        write_config(
            &temp_dir,
            "config.toml",
            r#"
[log]
level = "debug"
file = "/var/log/snowflake.log"

[connections.testconn]
account = "myaccount"
"#,
        );

        let result = load_config_section_with_paths("log", &paths, FilePermissionCheck::Enabled);
        assert!(result.is_ok());
        let log_section = result.unwrap();
        assert!(log_section.is_some());

        let settings = log_section.unwrap();
        assert!(matches!(settings.get("level"), Some(Setting::String(_))));
        assert!(matches!(settings.get("file"), Some(Setting::String(_))));
    }

    #[test]
    fn test_load_config_section_nonexistent() {
        let temp_dir = TempDir::new().unwrap();
        let paths = make_paths(&temp_dir);
        write_config(
            &temp_dir,
            "config.toml",
            r#"
[log]
level = "info"
"#,
        );

        let result =
            load_config_section_with_paths("nonexistent", &paths, FilePermissionCheck::Enabled);
        assert!(result.is_ok());
        let section = result.unwrap();
        assert!(section.is_none());
    }

    #[test]
    fn test_load_config_section_excludes_connections() {
        let temp_dir = TempDir::new().unwrap();
        let paths = make_paths(&temp_dir);
        write_config(
            &temp_dir,
            "config.toml",
            r#"
[connections.testconn]
account = "myaccount"
"#,
        );

        let result =
            load_config_section_with_paths("connections", &paths, FilePermissionCheck::Enabled);
        assert!(result.is_ok());
        assert!(result.unwrap().is_none());
    }

    #[test]
    fn test_load_all_config_merged_toml() {
        let temp_dir = TempDir::new().unwrap();
        let paths = make_paths(&temp_dir);
        write_config(
            &temp_dir,
            "config.toml",
            r#"
[log]
level = "debug"
file = "/var/log/snowflake.log"

[proxy]
host = "proxy.example.com"
port = 8080

[connections.testconn]
account = "myaccount"
"#,
        );

        let merged =
            load_all_config_merged_toml_with_paths(&paths, FilePermissionCheck::Enabled).unwrap();
        let table = merged.as_table().expect("root must be a table");

        assert_eq!(table["log"]["level"].as_str(), Some("debug"));
        assert_eq!(table["proxy"]["host"].as_str(), Some("proxy.example.com"));
        assert_eq!(table["proxy"]["port"].as_integer(), Some(8080));
        assert_eq!(
            table["connections"]["testconn"]["account"].as_str(),
            Some("myaccount")
        );
    }

    #[test]
    fn test_load_all_config_json_keeps_nesting_and_scalar_types() {
        let temp_dir = TempDir::new().unwrap();
        write_config(
            &temp_dir,
            "config.toml",
            r#"
[proxy]
host = "proxy.example.com"
port = 8080

[cli.plugins.first]
enabled = true
"#,
        );

        let json = load_all_config_json(
            Some(temp_dir.path().join("config.toml")),
            None,
            FilePermissionCheck::Enabled,
        )
        .unwrap();

        assert_eq!(json["proxy"]["host"], "proxy.example.com");
        assert_eq!(json["proxy"]["port"], 8080);
        assert_eq!(json["cli"]["plugins"]["first"]["enabled"], true);
    }

    #[test]
    fn test_merged_toml_preserves_deeply_nested_sections() {
        // Regression: `[cli.plugins.<name>]` must survive intact. A scalar-only
        // flattening dropped the `plugins` sub-table, leaving `cli` empty and
        // breaking CLI plugin discovery.
        let temp_dir = TempDir::new().unwrap();
        let paths = make_paths(&temp_dir);
        write_config(
            &temp_dir,
            "config.toml",
            r#"
[cli.plugins.broken_plugin]
enabled = true

[cli.plugins.snowpark_hello.config]
greeting = "hello"

[connections.test]
account = "test"
"#,
        );

        let merged =
            load_all_config_merged_toml_with_paths(&paths, FilePermissionCheck::Enabled).unwrap();
        let table = merged.as_table().expect("root must be a table");

        assert_eq!(
            table["cli"]["plugins"]["broken_plugin"]["enabled"].as_bool(),
            Some(true),
            "nested plugin enablement must be preserved"
        );
        assert_eq!(
            table["cli"]["plugins"]["snowpark_hello"]["config"]["greeting"].as_str(),
            Some("hello"),
            "arbitrarily deep plugin config must be preserved"
        );
    }

    #[test]
    fn test_load_nested_section() {
        let temp_dir = TempDir::new().unwrap();
        let paths = make_paths(&temp_dir);
        write_config(
            &temp_dir,
            "config.toml",
            r#"
[database.connection]
timeout = 30
retry_count = 3

[database.pool]
max_size = 10
min_size = 2
"#,
        );

        let result = load_config_section_with_paths(
            "database.connection",
            &paths,
            FilePermissionCheck::Enabled,
        );
        assert!(result.is_ok());
        let section = result.unwrap();
        assert!(section.is_some());

        let settings = section.unwrap();
        assert!(matches!(settings.get("timeout"), Some(Setting::Int(30))));
        assert!(matches!(settings.get("retry_count"), Some(Setting::Int(3))));

        let result2 =
            load_config_section_with_paths("database.pool", &paths, FilePermissionCheck::Enabled);
        assert!(result2.is_ok());
        let section2 = result2.unwrap();
        assert!(section2.is_some());

        let settings2 = section2.unwrap();
        assert!(matches!(settings2.get("max_size"), Some(Setting::Int(10))));
        assert!(matches!(settings2.get("min_size"), Some(Setting::Int(2))));
    }

    #[test]
    fn test_load_deeply_nested_section() {
        let temp_dir = TempDir::new().unwrap();
        let paths = make_paths(&temp_dir);
        write_config(
            &temp_dir,
            "config.toml",
            r#"
[app.server.tls]
enabled = true
cert_path = "/etc/certs/server.crt"
"#,
        );

        let result =
            load_config_section_with_paths("app.server.tls", &paths, FilePermissionCheck::Enabled);
        assert!(result.is_ok());
        let section = result.unwrap();
        assert!(section.is_some());

        let settings = section.unwrap();
        assert!(
            matches!(settings.get("enabled"), Some(Setting::Bool(true))),
            "Expected Setting::Bool(true) for TOML boolean, got {:?}",
            settings.get("enabled")
        );
    }

    #[test]
    fn test_load_nonexistent_nested_section() {
        let temp_dir = TempDir::new().unwrap();
        let paths = make_paths(&temp_dir);
        write_config(
            &temp_dir,
            "config.toml",
            r#"
[database.connection]
timeout = 30
"#,
        );

        let result =
            load_config_section_with_paths("database.pool", &paths, FilePermissionCheck::Enabled);
        assert!(result.is_ok());
        assert!(result.unwrap().is_none());

        let result2 = load_config_section_with_paths(
            "other.connection",
            &paths,
            FilePermissionCheck::Enabled,
        );
        assert!(result2.is_ok());
        assert!(result2.unwrap().is_none());
    }

    #[test]
    fn test_cannot_load_nested_connections_section() {
        let temp_dir = TempDir::new().unwrap();
        let paths = make_paths(&temp_dir);
        write_config(
            &temp_dir,
            "config.toml",
            r#"
[connections.testconn]
account = "myaccount"
"#,
        );

        let result = load_config_section_with_paths(
            "connections.testconn",
            &paths,
            FilePermissionCheck::Enabled,
        );
        assert!(result.is_ok());
        assert!(result.unwrap().is_none());
    }

    #[test]
    fn test_connections_toml_does_not_affect_other_sections() {
        let temp_dir = TempDir::new().unwrap();
        let paths = make_paths(&temp_dir);
        write_config(
            &temp_dir,
            "config.toml",
            r#"
[log]
level = "info"

[connections.testconn]
account = "config_account"
"#,
        );
        write_config(
            &temp_dir,
            "connections.toml",
            r#"
[testconn]
account = "connections_account"

[log]
level = "debug"
"#,
        );

        let result = load_config_section_with_paths("log", &paths, FilePermissionCheck::Enabled);
        assert!(result.is_ok());
        let log_section = result.unwrap();
        assert!(log_section.is_some());

        let settings = log_section.unwrap();
        if let Some(Setting::String(level)) = settings.get("level") {
            assert_eq!(level, "info");
        } else {
            panic!("Expected level setting");
        }
    }

    #[test]
    fn test_merged_toml_connections_toml_replaces_config_toml_connections() {
        let temp_dir = TempDir::new().unwrap();
        let paths = make_paths(&temp_dir);
        write_config(
            &temp_dir,
            "config.toml",
            r#"
default_connection_name = "default"

[connections.default]
database = "db_for_test"
schema = "test_public"

[connections.full]
account = "dev_account"

[log]
level = "debug"
"#,
        );
        write_config(
            &temp_dir,
            "connections.toml",
            r#"
[default]
database = "overridden_database"
"#,
        );

        let merged =
            load_all_config_merged_toml_with_paths(&paths, FilePermissionCheck::Enabled).unwrap();
        let connections = merged["connections"]
            .as_table()
            .expect("connections must be a table");

        // Only the connections.toml connection should survive.
        assert!(
            connections.contains_key("default"),
            "connections.toml connection must be present"
        );
        assert!(
            !connections.contains_key("full"),
            "config.toml-only connection must be removed"
        );
        assert_eq!(
            connections["default"]["database"].as_str(),
            Some("overridden_database")
        );
        // config.toml settings for the same connection are NOT merged.
        assert!(
            !connections["default"]
                .as_table()
                .unwrap()
                .contains_key(param_names::SCHEMA.as_str()),
            "config.toml settings must not leak into connections.toml connection"
        );

        // Non-connection sections from config.toml are preserved.
        assert_eq!(merged["log"]["level"].as_str(), Some("debug"));
    }

    #[test]
    fn test_merged_toml_keeps_root_level_values() {
        let temp_dir = TempDir::new().unwrap();
        let paths = make_paths(&temp_dir);
        write_config(
            &temp_dir,
            "config.toml",
            r#"
default_connection_name = "default"

[connections.myconn]
account = "acct"
"#,
        );

        let merged =
            load_all_config_merged_toml_with_paths(&paths, FilePermissionCheck::Enabled).unwrap();

        // Root-level scalars are top-level keys.
        assert_eq!(merged["default_connection_name"].as_str(), Some("default"));
    }

    #[test]
    fn test_merged_toml_empty_connections_toml_keeps_config_connections() {
        let temp_dir = TempDir::new().unwrap();
        let paths = make_paths(&temp_dir);
        write_config(
            &temp_dir,
            "config.toml",
            r#"
[connections.myconn]
account = "acct"
"#,
        );
        write_config(&temp_dir, "connections.toml", "");

        let merged =
            load_all_config_merged_toml_with_paths(&paths, FilePermissionCheck::Enabled).unwrap();
        assert!(
            merged["connections"]
                .as_table()
                .unwrap()
                .contains_key("myconn"),
            "config.toml connections should remain when connections.toml is empty"
        );
    }

    #[test]
    fn test_merged_toml_nonexistent_connections_toml_keeps_config_connections() {
        let temp_dir = TempDir::new().unwrap();
        let paths = ConfigPaths {
            config_file: Some(temp_dir.path().join("config.toml")),
            connections_file: Some(temp_dir.path().join("connections.toml")),
        };
        write_config(
            &temp_dir,
            "config.toml",
            r#"
[connections.myconn]
account = "acct"
"#,
        );
        // connections.toml does not exist on disk

        let merged =
            load_all_config_merged_toml_with_paths(&paths, FilePermissionCheck::Enabled).unwrap();
        assert!(
            merged["connections"]
                .as_table()
                .unwrap()
                .contains_key("myconn"),
            "config.toml connections should remain when connections.toml does not exist"
        );
    }

    // --- resolve_default_connection_name tests ---

    #[test]
    fn default_connection_name_env_override_wins() {
        let temp_dir = TempDir::new().unwrap();
        let paths = make_paths(&temp_dir);
        write_config(
            &temp_dir,
            "config.toml",
            r#"default_connection_name = "from_file""#,
        );

        let name = resolve_default_connection_name(
            &paths,
            Some("from_env".to_owned()),
            FilePermissionCheck::Enabled,
        )
        .unwrap();
        assert_eq!(name, "from_env");
    }

    #[test]
    fn default_connection_name_falls_back_to_config_toml() {
        let temp_dir = TempDir::new().unwrap();
        let paths = make_paths(&temp_dir);
        write_config(
            &temp_dir,
            "config.toml",
            r#"default_connection_name = "from_file""#,
        );

        let name =
            resolve_default_connection_name(&paths, None, FilePermissionCheck::Enabled).unwrap();
        assert_eq!(name, "from_file");
    }

    #[test]
    fn default_connection_name_falls_back_to_literal_default() {
        let temp_dir = TempDir::new().unwrap();
        let paths = make_paths(&temp_dir);
        // No config.toml written

        let name =
            resolve_default_connection_name(&paths, None, FilePermissionCheck::Enabled).unwrap();
        assert_eq!(name, "default");
    }

    #[test]
    fn empty_env_override_is_ignored() {
        // Deliberately diverges from the legacy Python driver, which would
        // look up a profile named "" and emit "Default connection with name ''
        // cannot be found".  Treating an empty value as absent is intentional:
        // an empty env var is almost certainly a misconfiguration, and falling
        // through to the next resolution step (config.toml → "default") is
        // more helpful than an inscrutable "profile '' not found" error.
        let temp_dir = TempDir::new().unwrap();
        let paths = make_paths(&temp_dir);
        write_config(
            &temp_dir,
            "config.toml",
            r#"default_connection_name = "from_file""#,
        );

        let name = resolve_default_connection_name(
            &paths,
            Some(String::new()),
            FilePermissionCheck::Enabled,
        )
        .unwrap();
        assert_eq!(name, "from_file");
    }

    /// Serialises env-mutating tests within this module to avoid data races.
    ///
    /// `std::env::set_var` / `remove_var` are global, so concurrent tests that
    /// both touch `SNOWFLAKE_DEFAULT_CONNECTION_NAME` can interfere.  The mutex
    /// does not protect against *other* parallel tests outside this module that
    /// happen to read the same env var, but it makes the within-module tests
    /// deterministic when run with the default multi-thread executor.
    static ENV_MUTEX: std::sync::Mutex<()> = std::sync::Mutex::new(());

    #[test]
    fn get_default_connection_name_with_paths_reads_env_var() {
        // Exercises the `std::env::var` read in the public wrapper (not just
        // the inner helper).  Guards against regressions where the wrapper
        // is refactored and the env-read path becomes dead code.
        let temp_dir = TempDir::new().unwrap();
        let paths = make_paths(&temp_dir);
        write_config(
            &temp_dir,
            "config.toml",
            r#"default_connection_name = "from_file""#,
        );

        let _lock = ENV_MUTEX.lock().unwrap();
        // SAFETY: test-only; serialised by ENV_MUTEX.
        unsafe { std::env::set_var(env_vars::SNOWFLAKE_DEFAULT_CONNECTION_NAME, "from_env_var") };
        let result = get_default_connection_name_with_paths(&paths, FilePermissionCheck::Enabled);
        // SAFETY: test-only; serialised by ENV_MUTEX.
        unsafe { std::env::remove_var(env_vars::SNOWFLAKE_DEFAULT_CONNECTION_NAME) };
        drop(_lock);

        assert_eq!(result.unwrap(), "from_env_var");
    }

    #[test]
    fn test_toml_alias_resolves_to_canonical_name() {
        // Regression: `private_key_file_pwd` (legacy alias) written in connections.toml
        // must be stored under the canonical name `private_key_password` so that
        // downstream ParamStore lookups succeed.  Before the fix, verbatim key insertion
        // meant the passphrase was never found and OpenSSL prompted interactively.
        let temp_dir = TempDir::new().unwrap();
        let paths = make_paths(&temp_dir);
        write_config(
            &temp_dir,
            "connections.toml",
            r#"
[test]
account = "myaccount"
user = "myuser"
private_key_file = "/path/to/key.p8"
private_key_file_pwd = "supersecret"
"#,
        );

        let result =
            load_connection_config_with_paths("test", &paths, FilePermissionCheck::Enabled);
        assert!(result.is_ok(), "load failed: {:?}", result.err());

        let settings = result.unwrap();
        // The alias `private_key_file_pwd` must be stored under the canonical name.
        assert!(
            settings.contains_key(param_names::PRIVATE_KEY_PASSWORD.as_str()),
            "canonical key `private_key_password` must be present; got keys: {:?}",
            settings.keys().collect::<Vec<_>>()
        );
        assert!(
            !settings.contains_key("private_key_file_pwd"),
            "alias key `private_key_file_pwd` must not be stored verbatim"
        );
        assert!(
            matches!(settings.get(param_names::PRIVATE_KEY_PASSWORD.as_str()), Some(Setting::String(s)) if s == "supersecret")
        );
    }

    #[test]
    fn test_toml_passcode_in_password_resolves_to_canonical_name() {
        // Regression: the canonical name is camelCase (`passcodeInPassword`), so the
        // legacy Python kwarg spelling `passcode_in_password` only canonicalizes via
        // its `Python`-scoped alias — the TOML loader resolves under that flavor.
        // Without the alias the key was stored verbatim and MFA-in-password was
        // silently dropped for `connections.toml` profiles.
        let temp_dir = TempDir::new().unwrap();
        let paths = make_paths(&temp_dir);
        write_config(
            &temp_dir,
            "connections.toml",
            r#"
[test]
account = "myaccount"
user = "myuser"
passcode_in_password = true
"#,
        );

        let settings =
            load_connection_config_with_paths("test", &paths, FilePermissionCheck::Enabled)
                .expect("load must succeed");
        assert!(
            !settings.contains_key("passcode_in_password"),
            "alias key `passcode_in_password` must not be stored verbatim; got keys: {:?}",
            settings.keys().collect::<Vec<_>>()
        );
        assert!(matches!(
            settings.get(param_names::PASSCODE_IN_PASSWORD.as_str()),
            Some(Setting::Bool(true))
        ));
    }

    #[test]
    fn test_toml_canonical_keys_pass_through_unchanged() {
        // Canonical keys written directly in connections.toml must not be mangled
        // by the alias-resolution step (regression guard for the resolve() call).
        let temp_dir = TempDir::new().unwrap();
        let paths = make_paths(&temp_dir);
        write_config(
            &temp_dir,
            "connections.toml",
            r#"
[test]
account = "myaccount"
user = "myuser"
private_key_file = "/path/to/key.p8"
private_key_password = "supersecret"
"#,
        );

        let result =
            load_connection_config_with_paths("test", &paths, FilePermissionCheck::Enabled);
        assert!(result.is_ok(), "load failed: {:?}", result.err());

        let settings = result.unwrap();
        assert!(
            matches!(settings.get(param_names::PRIVATE_KEY_PASSWORD.as_str()), Some(Setting::String(s)) if s == "supersecret"),
            "canonical key `private_key_password` must be preserved as-is"
        );
        assert!(
            matches!(settings.get(param_names::ACCOUNT.as_str()), Some(Setting::String(s)) if s == "myaccount"),
            "other canonical keys must be preserved unchanged"
        );
    }

    #[test]
    fn test_toml_value_to_setting_string_list() {
        let strings = toml::Value::Array(vec![
            toml::Value::String("Number".to_owned()),
            toml::Value::String("Date".to_owned()),
        ]);
        assert!(matches!(
            toml_value_to_setting(&strings),
            Some(Setting::StringList(ref items)) if items == &["Number", "Date"]
        ));

        let empty = toml::Value::Array(vec![]);
        assert!(matches!(
            toml_value_to_setting(&empty),
            Some(Setting::StringList(ref items)) if items.is_empty()
        ));

        let mixed = toml::Value::Array(vec![
            toml::Value::String("Number".to_owned()),
            toml::Value::Integer(1),
        ]);
        assert!(toml_value_to_setting(&mixed).is_none());
    }
}
