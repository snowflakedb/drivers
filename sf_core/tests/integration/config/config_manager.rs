use sf_core::apis::database_driver_v1::Setting;
use sf_core::config::config_manager::{
    load_all_config_merged_toml_with_paths, load_config_section_with_paths,
};
use sf_core::config::param_store::ParamStore;
use sf_core::config::path_resolver::ConfigPaths;
use sf_core::config::resolver;
use sf_core::config::toml_loader::FilePermissionCheck;
use sf_core::config::{ParamKey, param_names};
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

fn make_explicit(pairs: &[(ParamKey, &str)]) -> ParamStore {
    let mut store = ParamStore::new();
    for (k, v) in pairs {
        store.insert(*k, Setting::String(v.to_string()));
    }
    store
}

#[test]
fn connection_load_from_config_basic() {
    // Given A connections.toml file with test_connection defined
    let temp_dir = TempDir::new().unwrap();
    let paths = make_paths(&temp_dir);
    write_config(
        &temp_dir,
        "connections.toml",
        r#"
[testconn]
account = "myaccount"
user = "myuser"
warehouse = "mywarehouse"
"#,
    );

    // When sf_core loads the connection config
    let explicit = make_explicit(&[(param_names::CONNECTION_NAME, "testconn")]);
    let resolved = resolver::resolve_with_paths(&explicit, &paths, false).unwrap();

    // Then The connection settings should be loaded
    assert_eq!(
        resolved.get(param_names::ACCOUNT),
        Some(&Setting::String("myaccount".into()))
    );
    assert_eq!(
        resolved.get(param_names::USER),
        Some(&Setting::String("myuser".into()))
    );
    assert_eq!(
        resolved.get(param_names::WAREHOUSE),
        Some(&Setting::String("mywarehouse".into()))
    );
}

#[test]
fn explicit_setting_overrides_config() {
    // Given A connections.toml with connection having account setting
    let temp_dir = TempDir::new().unwrap();
    let paths = make_paths(&temp_dir);
    write_config(
        &temp_dir,
        "connections.toml",
        r#"
[testconn]
account = "config_account"
user = "config_user"
"#,
    );

    // And An explicit account setting on the connection
    let explicit = make_explicit(&[
        (param_names::CONNECTION_NAME, "testconn"),
        (param_names::ACCOUNT, "explicit_account"),
    ]);

    // When sf_core loads the connection config
    let result = resolver::resolve_with_paths(&explicit, &paths, false);

    // Then The explicit setting should take precedence
    assert!(result.is_ok());
    let resolved = result.unwrap();
    if let Some(Setting::String(account)) = resolved.get(param_names::ACCOUNT) {
        assert_eq!(account, "explicit_account");
    } else {
        panic!("Expected account setting");
    }
}

#[test]
fn connection_not_found_in_config() {
    // Given No configuration files exist
    let temp_dir = TempDir::new().unwrap();
    let paths = make_paths(&temp_dir);

    // When sf_core loads connection named nonexistent
    let explicit = make_explicit(&[(param_names::CONNECTION_NAME, "nonexistent")]);
    let result = resolver::resolve_with_paths(&explicit, &paths, false);

    // Then ConnectionNotFound error should be returned
    assert!(result.is_err());
    assert!(result.unwrap_err().to_string().contains("not found"));
}

#[test]
fn config_precedence() {
    // Given A config.toml with connection account set to config_account
    let temp_dir = TempDir::new().unwrap();
    let paths = make_paths(&temp_dir);
    write_config(
        &temp_dir,
        "config.toml",
        r#"
[connections.testconn]
account = "config_account"
user = "config_user"
database = "config_db"
"#,
    );

    // And A connections.toml with same connection account set to connections_account
    write_config(
        &temp_dir,
        "connections.toml",
        r#"
[testconn]
account = "connections_account"
warehouse = "connections_wh"
"#,
    );

    // When sf_core loads the connection config
    let explicit = make_explicit(&[(param_names::CONNECTION_NAME, "testconn")]);
    let result = resolver::resolve_with_paths(&explicit, &paths, false);

    // Then connections.toml values should override config.toml
    assert!(result.is_ok());
    let resolved = result.unwrap();
    if let Some(Setting::String(account)) = resolved.get(param_names::ACCOUNT) {
        assert_eq!(account, "connections_account");
    } else {
        panic!("Expected account setting");
    }
}

#[cfg(unix)]
#[test]
fn insecure_permissions_rejected() {
    use std::os::unix::fs::PermissionsExt;

    // Given A connections.toml file with insecure permissions
    let temp_dir = TempDir::new().unwrap();
    let paths = make_paths(&temp_dir);

    let connections_file = temp_dir.path().join("connections.toml");
    let content = r#"
[testconn]
account = "myaccount"
"#;
    fs::write(&connections_file, content).unwrap();

    // Set insecure permissions (writable by others)
    fs::set_permissions(&connections_file, fs::Permissions::from_mode(0o666)).unwrap();

    // When sf_core loads the connection config
    let explicit = make_explicit(&[(param_names::CONNECTION_NAME, "testconn")]);
    let result = resolver::resolve_with_paths(&explicit, &paths, false);

    // Then An insecure permissions error should be returned
    assert!(result.is_err());
    assert!(result.unwrap_err().to_string().contains("Insecure"));
}

#[test]
fn multiple_data_types() {
    // Given A connections.toml with string, integer, float, and boolean values
    let temp_dir = TempDir::new().unwrap();
    let paths = make_paths(&temp_dir);
    write_config(
        &temp_dir,
        "connections.toml",
        r#"
[testconn]
account = "myaccount"
port = 443
timeout = 30.5
validate_certs = true
"#,
    );

    // When sf_core loads the connection config
    let explicit = make_explicit(&[(param_names::CONNECTION_NAME, "testconn")]);
    let result = resolver::resolve_with_paths(&explicit, &paths, false);

    // Then Each value should be parsed to the correct Setting type
    assert!(result.is_ok());
}

#[test]
fn empty_config_files() {
    // Given Empty config.toml and connections.toml files
    let temp_dir = TempDir::new().unwrap();
    let paths = make_paths(&temp_dir);
    write_config(&temp_dir, "connections.toml", "");
    write_config(&temp_dir, "config.toml", "");

    // When sf_core loads connection named testconn
    let explicit = make_explicit(&[(param_names::CONNECTION_NAME, "testconn")]);
    let result = resolver::resolve_with_paths(&explicit, &paths, false);

    // Then ConnectionNotFound error should be returned
    assert!(result.is_err());
}

/// Typed TOML values stay native (int/bool/double) rather than being
/// stringified. Uses login_timeout=1, validate_default_parameters=true,
/// retry_backoff_factor=2.2.
#[test]
fn toml_preserves_typed_values_matching_old_drivers_stringified_inputs() {
    // Given A connections.toml with int/bool/double values
    let temp_dir = TempDir::new().unwrap();
    let paths = make_paths(&temp_dir);
    write_config(
        &temp_dir,
        "connections.toml",
        r#"
[testconn]
account = "myaccount"
login_timeout = 1
validate_default_parameters = true
retry_backoff_factor = 2.2
"#,
    );

    // When sf_core loads the connection config
    let explicit = make_explicit(&[(param_names::CONNECTION_NAME, "testconn")]);
    let resolved = resolver::resolve_with_paths(&explicit, &paths, false).unwrap();

    // Then values stay natively typed rather than being stringified
    assert_eq!(
        resolved.get(param_names::LOGIN_TIMEOUT),
        Some(&Setting::Int(1))
    );
    assert_eq!(
        resolved.get(param_names::VALIDATE_DEFAULT_PARAMETERS),
        Some(&Setting::Bool(true))
    );
    assert_eq!(
        resolved.get(param_names::RETRY_BACKOFF_FACTOR),
        Some(&Setting::Double(2.2))
    );
}

/// Host/User/Password/Private_key_file/Private_key_file_pwd from one TOML
/// profile all resolve to the canonical parameter names.
#[test]
fn toml_resolves_all_python_style_aliases_together() {
    // Given A connections.toml using Python-connector-style TOML keys
    let temp_dir = TempDir::new().unwrap();
    let paths = make_paths(&temp_dir);
    write_config(
        &temp_dir,
        "connections.toml",
        r#"
[testconn]
Host = "myaccount.snowflakecomputing.com"
User = "myuser"
Password = "mypassword"
Private_key_file = "/path/to/key.p8"
Private_key_file_pwd = "keypass"
"#,
    );

    // When sf_core loads the connection config
    let explicit = make_explicit(&[(param_names::CONNECTION_NAME, "testconn")]);
    let resolved = resolver::resolve_with_paths(&explicit, &paths, false).unwrap();

    // Then every alias resolves to the canonical parameter name
    assert_eq!(
        resolved.get(param_names::HOST),
        Some(&Setting::String("myaccount.snowflakecomputing.com".into()))
    );
    assert_eq!(
        resolved.get(param_names::USER),
        Some(&Setting::String("myuser".into()))
    );
    assert_eq!(
        resolved.get(param_names::PASSWORD),
        Some(&Setting::String("mypassword".into()))
    );
    assert_eq!(
        resolved.get(param_names::PRIVATE_KEY_FILE),
        Some(&Setting::String("/path/to/key.p8".into()))
    );
    assert_eq!(
        resolved.get(param_names::PRIVATE_KEY_PASSWORD),
        Some(&Setting::String("keypass".into()))
    );
}

/// ODBC-scoped TOML keys (SERVER/UID/PWD) are not recognized from TOML and
/// stay verbatim. DATABASE/SCHEMA resolve case-insensitively from their
/// canonical names.
#[test]
fn toml_odbc_scoped_keys_are_not_resolved_in_toml_context() {
    // Given A connections.toml using ODBC-scoped DSN-style TOML keys
    let temp_dir = TempDir::new().unwrap();
    let paths = make_paths(&temp_dir);
    write_config(
        &temp_dir,
        "connections.toml",
        r#"
[testconn]
SERVER = "myaccount.snowflakecomputing.com"
UID = "myuser"
PWD = "mypassword"
DATABASE = "mydb"
SCHEMA = "myschema"
"#,
    );

    // When sf_core loads the connection config
    let explicit = make_explicit(&[(param_names::CONNECTION_NAME, "testconn")]);
    let resolved = resolver::resolve_with_paths(&explicit, &paths, false).unwrap();

    // Then ODBC-scoped aliases (SERVER/UID/PWD) are not recognized from TOML:
    // the TOML loader uses Wrapper::Python scope, so ODBC-only aliases stay
    // verbatim and are never mapped to the canonical host/user/password keys.
    assert_eq!(resolved.get(param_names::HOST), None);
    assert_eq!(resolved.get(param_names::USER), None);
    assert_eq!(resolved.get(param_names::PASSWORD), None);

    // Then canonical names (DATABASE/SCHEMA) resolve case-insensitively
    assert_eq!(
        resolved.get(param_names::DATABASE),
        Some(&Setting::String("mydb".into()))
    );
    assert_eq!(
        resolved.get(param_names::SCHEMA),
        Some(&Setting::String("myschema".into()))
    );
}

// Tests for non-connection sections

#[test]
fn load_log_section() {
    // Given A config.toml with a log section
    let temp_dir = TempDir::new().unwrap();
    let paths = make_paths(&temp_dir);
    write_config(
        &temp_dir,
        "config.toml",
        r#"
[log]
level = "debug"
path = "/var/log/snowflake.log"

[connections.testconn]
account = "myaccount"
"#,
    );

    // When sf_core loads the log section
    let result = load_config_section_with_paths("log", &paths, FilePermissionCheck::Enabled);
    assert!(result.is_ok());

    // Then The log settings should be returned
    let log_section = result.unwrap();
    assert!(log_section.is_some());

    let settings = log_section.unwrap();
    assert!(matches!(settings.get("level"), Some(Setting::String(_))));
    assert!(matches!(settings.get("path"), Some(Setting::String(_))));
}

#[test]
fn load_multiple_sections() {
    // Given A config.toml with log, proxy, and retry sections
    let temp_dir = TempDir::new().unwrap();
    let paths = make_paths(&temp_dir);
    write_config(
        &temp_dir,
        "config.toml",
        r#"
[log]
level = "info"

[proxy]
host = "proxy.example.com"
port = 8080

[retry]
max_attempts = 5

[connections.testconn]
account = "myaccount"
"#,
    );

    // When sf_core loads all config sections
    let merged =
        load_all_config_merged_toml_with_paths(&paths, FilePermissionCheck::Enabled).unwrap();
    let sections = merged.as_table().expect("root must be a table");

    // Then all sections should be returned, with nesting preserved, and
    // connections nested under a single `connections` table.
    assert_eq!(sections.len(), 4); // log, proxy, retry, connections
    assert!(sections.contains_key("log"));
    assert!(sections.contains_key("proxy"));
    assert!(sections.contains_key("retry"));
    assert!(sections.contains_key("connections"));
    assert_eq!(
        merged["connections"]["testconn"]["account"].as_str(),
        Some("myaccount")
    );
}

#[test]
fn connections_toml_does_not_override_log_section() {
    // Given A config.toml with log section and a connections.toml with log section
    let temp_dir = TempDir::new().unwrap();
    let paths = make_paths(&temp_dir);
    write_config(
        &temp_dir,
        "config.toml",
        r#"
[log]
level = "info"
file = "config_log.txt"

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
file = "connections_log.txt"
"#,
    );

    // When sf_core loads the log config section
    let result = load_config_section_with_paths("log", &paths, FilePermissionCheck::Enabled);
    assert!(result.is_ok());

    // Then The config.toml log values should be used
    let log_section = result.unwrap();
    assert!(log_section.is_some());

    let settings = log_section.unwrap();
    if let Some(Setting::String(level)) = settings.get("level") {
        assert_eq!(level, "info");
    } else {
        panic!("Expected level setting");
    }

    if let Some(Setting::String(file)) = settings.get("file") {
        assert_eq!(file, "config_log.txt");
    } else {
        panic!("Expected file setting");
    }
}

#[test]
fn load_nonexistent_section() {
    // Given A config.toml with a log section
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

    // When sf_core loads a nonexistent section
    let result =
        load_config_section_with_paths("nonexistent_section", &paths, FilePermissionCheck::Enabled);
    assert!(result.is_ok());

    // Then None should be returned
    let section = result.unwrap();
    assert!(section.is_none());
}

#[test]
fn cannot_load_connections_via_load_config_section() {
    // Given A config.toml with connections section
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

    // When sf_core loads section connections
    let result =
        load_config_section_with_paths("connections", &paths, FilePermissionCheck::Enabled);

    // Then None should be returned
    assert!(result.is_ok());
    assert!(result.unwrap().is_none());
}

#[test]
fn load_nested_config_section() {
    // Given A config.toml with nested sections like database.connection
    let temp_dir = TempDir::new().unwrap();
    let paths = make_paths(&temp_dir);
    write_config(
        &temp_dir,
        "config.toml",
        r#"
[database.connection]
timeout = 30
max_retries = 5

[database.pool]
max_size = 20
min_size = 5

[app.logging.file]
path = "/var/log/app.log"
max_size = 10485760
"#,
    );

    // When sf_core loads a nested section by dotted path
    let result =
        load_config_section_with_paths("database.connection", &paths, FilePermissionCheck::Enabled);
    assert!(result.is_ok());
    let section = result.unwrap();
    assert!(section.is_some());

    // Then The nested section settings should be returned
    let settings = section.unwrap();
    assert!(matches!(settings.get("timeout"), Some(Setting::Int(30))));
    assert!(matches!(settings.get("max_retries"), Some(Setting::Int(5))));

    // Also verify other nested sections
    let result =
        load_config_section_with_paths("database.pool", &paths, FilePermissionCheck::Enabled);
    assert!(result.is_ok());
    let section = result.unwrap();
    assert!(section.is_some());

    let settings = section.unwrap();
    assert!(matches!(settings.get("max_size"), Some(Setting::Int(20))));

    let result =
        load_config_section_with_paths("app.logging.file", &paths, FilePermissionCheck::Enabled);
    assert!(result.is_ok());
    let section = result.unwrap();
    assert!(section.is_some());

    let settings = section.unwrap();
    if let Some(Setting::String(path)) = settings.get("path") {
        assert_eq!(path, "/var/log/app.log");
    } else {
        panic!("Expected path setting");
    }
}

#[test]
fn nested_connections_blocked() {
    // Given A config.toml with connections.dev and connections.prod
    let temp_dir = TempDir::new().unwrap();
    let paths = make_paths(&temp_dir);
    write_config(
        &temp_dir,
        "config.toml",
        r#"
[connections.dev]
account = "dev_account"

[connections.prod]
account = "prod_account"
"#,
    );

    // When sf_core loads section connections.dev
    let result =
        load_config_section_with_paths("connections.dev", &paths, FilePermissionCheck::Enabled);

    // Then None should be returned
    assert!(result.is_ok());
    assert!(result.unwrap().is_none());

    let result =
        load_config_section_with_paths("connections.prod", &paths, FilePermissionCheck::Enabled);
    assert!(result.is_ok());
    assert!(result.unwrap().is_none());
}

#[test]
fn nonexistent_nested_section() {
    // Given A config.toml with database.connection section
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

    // When sf_core loads section database.pool
    let result =
        load_config_section_with_paths("database.pool", &paths, FilePermissionCheck::Enabled);

    // Then None should be returned
    assert!(result.is_ok());
    assert!(result.unwrap().is_none());

    let result = load_config_section_with_paths(
        "database.connection.invalid",
        &paths,
        FilePermissionCheck::Enabled,
    );
    assert!(result.is_ok());
    assert!(result.unwrap().is_none());
}
