use std::fs;
use std::path::Path;

use snafu::OptionExt;

use crate::config::param_names::{self, TOKEN, TOKEN_FILE_PATH};
use crate::config::path_resolver::expand_tilde;
use crate::config::settings::Settings;
use crate::config::toml_loader::{FilePermissionCheck, check_file_permissions};
use crate::config::{ConfigError, InvalidParameterValueSnafu, MissingEitherParameterSnafu};
use crate::sensitive::SensitiveString;

/// Whether `token` or `token_file_path` is set to a non-empty value.
pub(super) fn has_bearer_token(settings: &dyn Settings) -> bool {
    settings
        .get_string(TOKEN)
        .is_some_and(|value| !value.is_empty())
        || settings
            .get_string(TOKEN_FILE_PATH)
            .is_some_and(|value| !value.is_empty())
}

/// Resolve an optional bearer token from `token` / `token_file_path`.
///
/// When `token_file_path` is set, the file is read and used even if `token` is
/// also present — matching legacy snowflake-connector-python. A leading `~`
/// or `~/` in that path expands to the home directory.
pub(super) fn read_optional_bearer_token(
    settings: &dyn Settings,
) -> Result<Option<SensitiveString>, ConfigError> {
    read_optional_bearer_token_with_home(settings, dirs::home_dir().as_deref())
}

fn read_optional_bearer_token_with_home(
    settings: &dyn Settings,
    home_dir: Option<&Path>,
) -> Result<Option<SensitiveString>, ConfigError> {
    if let Some(path) = settings
        .get_string(TOKEN_FILE_PATH)
        .filter(|value| !value.is_empty())
    {
        return Ok(Some(read_token_file(&path, settings, home_dir)?));
    }

    Ok(settings
        .get_string(TOKEN)
        .filter(|value| !value.is_empty())
        .map(SensitiveString::from))
}

/// Resolve a required bearer token from `token` / `token_file_path`.
pub(super) fn read_required_bearer_token(
    settings: &dyn Settings,
) -> Result<SensitiveString, ConfigError> {
    read_optional_bearer_token(settings)?.context(MissingEitherParameterSnafu {
        parameter: TOKEN.to_string(),
        alternative: TOKEN_FILE_PATH.to_string(),
    })
}

pub(super) fn read_required_header_bearer_token(
    settings: &dyn Settings,
) -> Result<SensitiveString, ConfigError> {
    let token = read_required_bearer_token(settings)?;
    if reqwest::header::HeaderValue::try_from(token.reveal().as_str()).is_err() {
        return InvalidParameterValueSnafu {
            parameter: TOKEN.to_string(),
            value: "****".to_string(),
            explanation: "must be a valid HTTP header value".to_string(),
        }
        .fail();
    }
    Ok(token)
}

fn read_token_file(
    token_file_path: &str,
    settings: &dyn Settings,
    home_dir: Option<&Path>,
) -> Result<SensitiveString, ConfigError> {
    let permission_check = if settings
        .get_bool(param_names::UNSAFE_SKIP_CONFIG_FILE_PERMISSIONS_CHECK)
        == Some(true)
    {
        FilePermissionCheck::UnsafeDisabled
    } else {
        FilePermissionCheck::Enabled
    };

    let path = expand_tilde(token_file_path, home_dir);
    // Same order as `private_key_file` / `load_toml_file`: only permission-check
    // files that exist so a missing path surfaces a token-file read error.
    if path.try_exists().unwrap_or(false) {
        check_file_permissions(&path, permission_check)?;
    }

    let contents = fs::read_to_string(&path).map_err(|err| {
        InvalidParameterValueSnafu {
            parameter: String::from(TOKEN_FILE_PATH),
            value: token_file_path.to_string(),
            explanation: format!("Could not read token file: {err}"),
        }
        .build()
    })?;

    // Token files almost always end with a newline (`echo token > file`).
    let trimmed = contents.trim();
    if trimmed.is_empty() {
        return InvalidParameterValueSnafu {
            parameter: String::from(TOKEN_FILE_PATH),
            value: token_file_path.to_string(),
            explanation: "Token file is empty".to_string(),
        }
        .fail();
    }

    Ok(SensitiveString::from(trimmed.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::ParamKey;
    use crate::config::param_store::ParamStore;
    use crate::config::settings::Setting;
    use std::io::Write;

    fn settings_with(pairs: &[(ParamKey, Setting)]) -> ParamStore {
        let mut store = ParamStore::with_registry_defaults();
        for (key, value) in pairs {
            store.insert(*key, value.clone());
        }
        store
    }

    fn write_token_file(contents: &str) -> tempfile::NamedTempFile {
        let mut file = tempfile::NamedTempFile::new().expect("temp token file");
        file.write_all(contents.as_bytes()).expect("write token");
        file.flush().expect("flush token");
        file
    }

    #[test]
    fn has_bearer_token_from_inline_token() {
        let settings = settings_with(&[(param_names::TOKEN, Setting::String("abc".into()))]);
        assert!(has_bearer_token(&settings));
    }

    #[test]
    fn has_bearer_token_from_file_path() {
        let settings = settings_with(&[(
            param_names::TOKEN_FILE_PATH,
            Setting::String("/tmp/t".into()),
        )]);
        assert!(has_bearer_token(&settings));
    }

    #[test]
    fn has_bearer_token_false_when_both_empty() {
        let settings = settings_with(&[]);
        assert!(!has_bearer_token(&settings));
    }

    #[test]
    fn read_optional_uses_inline_token() {
        let settings = settings_with(&[(param_names::TOKEN, Setting::String("inline-tok".into()))]);
        assert_eq!(
            read_optional_bearer_token(&settings)
                .unwrap()
                .unwrap()
                .reveal(),
            "inline-tok"
        );
    }

    #[test]
    fn read_optional_uses_file_and_trims_whitespace() {
        let file = write_token_file("file-tok\n");
        let settings = settings_with(&[(
            param_names::TOKEN_FILE_PATH,
            Setting::String(file.path().to_str().unwrap().into()),
        )]);
        assert_eq!(
            read_optional_bearer_token(&settings)
                .unwrap()
                .unwrap()
                .reveal(),
            "file-tok"
        );
    }

    #[test]
    fn read_optional_file_wins_over_inline_token() {
        let file = write_token_file("from-file");
        let settings = settings_with(&[
            (param_names::TOKEN, Setting::String("from-inline".into())),
            (
                param_names::TOKEN_FILE_PATH,
                Setting::String(file.path().to_str().unwrap().into()),
            ),
        ]);
        assert_eq!(
            read_optional_bearer_token(&settings)
                .unwrap()
                .unwrap()
                .reveal(),
            "from-file"
        );
    }

    #[test]
    fn read_optional_missing_file_returns_read_error() {
        let settings = settings_with(&[(
            param_names::TOKEN_FILE_PATH,
            Setting::String("/nonexistent/definitely_missing.token".into()),
        )]);
        let err = read_optional_bearer_token(&settings).unwrap_err();
        assert!(
            matches!(
                err,
                ConfigError::InvalidParameterValue { ref explanation, .. }
                    if explanation.contains("Could not read token file")
            ),
            "expected token-file read error, got: {err}"
        );
    }

    #[test]
    fn read_optional_empty_file_returns_error() {
        let file = write_token_file("  \n");
        let settings = settings_with(&[(
            param_names::TOKEN_FILE_PATH,
            Setting::String(file.path().to_str().unwrap().into()),
        )]);
        let err = read_optional_bearer_token(&settings).unwrap_err();
        assert!(
            matches!(
                err,
                ConfigError::InvalidParameterValue { ref explanation, .. }
                    if explanation.contains("Token file is empty")
            ),
            "expected empty-file error, got: {err}"
        );
    }

    #[test]
    fn read_required_missing_returns_missing_parameter() {
        let settings = settings_with(&[]);
        let err = read_required_bearer_token(&settings).unwrap_err();
        assert!(
            matches!(
                err,
                ConfigError::MissingEitherParameter { ref parameter, ref alternative, .. }
                    if parameter == TOKEN.as_str() && alternative == TOKEN_FILE_PATH.as_str()
            ),
            "expected MissingEitherParameter naming both token sources, got: {err}"
        );
        assert_eq!(
            err.to_string(),
            "Missing required parameter: token or token_file_path"
        );
    }

    #[test]
    fn read_required_header_token_rejects_control_characters_without_exposing_token() {
        let settings =
            settings_with(&[(param_names::TOKEN, Setting::String("secret\nvalue".into()))]);
        let err = read_required_header_bearer_token(&settings).unwrap_err();
        assert!(matches!(
            err,
            ConfigError::InvalidParameterValue {
                ref parameter,
                ref value,
                ..
            } if parameter == TOKEN.as_str() && value == "****"
        ));
        assert!(!err.to_string().contains("secret"));
    }

    #[test]
    fn read_optional_expands_leading_tilde_in_token_file_path() {
        let home = tempfile::TempDir::new().expect("temp home");
        let token_dir = home.path().join(".snowflake");
        std::fs::create_dir_all(&token_dir).expect("token dir");
        let token_path = token_dir.join("pat.token");
        std::fs::write(&token_path, "tilde-tok\n").expect("write token");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&token_path, std::fs::Permissions::from_mode(0o600))
                .expect("restrict token file mode");
        }

        let settings = settings_with(&[(
            param_names::TOKEN_FILE_PATH,
            Setting::String("~/.snowflake/pat.token".into()),
        )]);
        assert_eq!(
            read_optional_bearer_token_with_home(&settings, Some(home.path()))
                .expect("expanded token file")
                .expect("token present")
                .reveal(),
            "tilde-tok"
        );
    }
}
