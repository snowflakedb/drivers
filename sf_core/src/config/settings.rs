use std::collections::HashMap;

use super::param_registry::{DefaultValue, ParamKey};

#[derive(Clone, Debug, PartialEq)]
pub enum Setting {
    String(String),
    Bytes(Vec<u8>),
    Int(i64),
    Double(f64),
    Bool(bool),
    StringList(Vec<String>),
}

/// Materialize a registry [`DefaultValue`] (the `sf_core`-independent IR from
/// [`sf_params_spec`]) into a runtime [`Setting`]. This is the single boundary
/// where the borrowed, `'static` default data becomes an owned `Setting`.
impl From<DefaultValue> for Setting {
    fn from(value: DefaultValue) -> Self {
        match value {
            DefaultValue::String(s) => Setting::String(s.to_owned()),
            DefaultValue::Bytes(b) => Setting::Bytes(b.to_vec()),
            DefaultValue::Int(i) => Setting::Int(i),
            DefaultValue::Double(d) => Setting::Double(d),
            DefaultValue::Bool(b) => Setting::Bool(b),
        }
    }
}

impl Setting {
    pub(crate) fn as_string(&self) -> Option<&String> {
        if let Setting::String(value) = self {
            Some(value)
        } else {
            None
        }
    }

    pub(crate) fn as_int(&self) -> Option<&i64> {
        if let Setting::Int(value) = self {
            Some(value)
        } else {
            None
        }
    }

    pub(crate) fn as_double(&self) -> Option<&f64> {
        if let Setting::Double(value) = self {
            Some(value)
        } else {
            None
        }
    }

    pub(crate) fn as_bytes(&self) -> Option<&Vec<u8>> {
        if let Setting::Bytes(value) = self {
            Some(value)
        } else {
            None
        }
    }

    pub(crate) fn as_string_list(&self) -> Option<&[String]> {
        if let Setting::StringList(value) = self {
            Some(value)
        } else {
            None
        }
    }

    fn as_bool(&self) -> Option<&bool> {
        if let Setting::Bool(value) = self {
            Some(value)
        } else {
            None
        }
    }

    /// Shared bool coercion for `ParamStore::get_bool` and
    /// `TlsConfig::from_settings`, so both TLS-config paths agree. Returns
    /// `None` for unrecognised strings/types so callers keep their own default.
    pub(crate) fn coerce_bool(&self) -> Option<bool> {
        match self {
            Setting::Bool(b) => Some(*b),
            Setting::String(s) => crate::utils::parse_setting_bool_token(s),
            Setting::Int(i) => Some(*i != 0),
            _ => None,
        }
    }

    /// Renders the value as a string for the deprecated string-typed wire
    /// fields, which stay populated until every wrapper reads `ConfigSetting`.
    pub(crate) fn to_wire_string(&self) -> String {
        match self {
            Setting::String(s) => s.clone(),
            Setting::Bytes(b) => String::from_utf8_lossy(b).into_owned(),
            Setting::Int(i) => i.to_string(),
            Setting::Double(d) => d.to_string(),
            Setting::Bool(b) => b.to_string(),
            Setting::StringList(items) => items.join(","),
        }
    }

    /// Maps a server-supplied JSON session-parameter value to a typed
    /// `Setting`, keeping the JSON discriminant rather than collapsing it to a
    /// display string. Whole numbers become `Setting::Int`; fractional numbers
    /// become `Setting::Double`. `Null` and unsupported JSON types
    /// (arrays/objects) return `None`, and callers skip those parameters.
    pub fn from_session_parameter_json(value: &serde_json::Value) -> Option<Setting> {
        match value {
            serde_json::Value::String(s) => Some(Setting::String(s.clone())),
            serde_json::Value::Bool(b) => Some(Setting::Bool(*b)),
            serde_json::Value::Number(n) => match n.as_i64() {
                Some(i) => Some(Setting::Int(i)),
                None => n.as_f64().map(Setting::Double),
            },
            _ => None,
        }
    }
}

pub trait Settings {
    fn get(&self, key: ParamKey) -> Option<Setting>;
    fn get_string(&self, key: ParamKey) -> Option<String> {
        let setting = self.get(key)?;
        setting.as_string().cloned()
    }
    fn get_int(&self, key: ParamKey) -> Option<i64> {
        let setting = self.get(key)?;
        setting.as_int().cloned()
    }
    /// Get a value as u64, trying integer first, then parsing string.
    fn get_u64(&self, key: ParamKey) -> Option<u64> {
        self.get_int(key)
            .and_then(|v| u64::try_from(v).ok())
            .or_else(|| self.get_string(key).and_then(|s| s.parse::<u64>().ok()))
    }

    fn get_double(&self, key: ParamKey) -> Option<f64> {
        let setting = self.get(key)?;
        setting.as_double().cloned()
    }
    fn get_bytes(&self, key: ParamKey) -> Option<Vec<u8>> {
        let setting = self.get(key)?;
        setting.as_bytes().cloned()
    }
    fn get_bool(&self, key: ParamKey) -> Option<bool> {
        let setting = self.get(key)?;
        setting.as_bool().copied()
    }
    /// Read a bool, coercing string (`"true"`/`"false"`/`"1"`/`"0"`/`"on"`/`"off"`)
    /// and int representations via [`Setting::coerce_bool`], falling back to
    /// `default` when the key is absent or unparseable.
    ///
    /// Unlike [`get_bool`](Settings::get_bool), which only matches a native
    /// `Setting::Bool`, this is the right accessor on `&dyn Settings`/`&str`
    /// paths where the value may arrive as a string or int — matching the
    /// coercion `resolve_options` applies and `ParamStore::get_bool` performs.
    fn get_bool_or(&self, key: ParamKey, default: bool) -> bool {
        self.get(key)
            .and_then(|s| s.coerce_bool())
            .unwrap_or(default)
    }
    fn set(&mut self, key: ParamKey, value: Setting);
    fn set_string(&mut self, key: ParamKey, value: String) {
        self.set(key, Setting::String(value));
    }
    fn set_int(&mut self, key: ParamKey, value: i64) {
        self.set(key, Setting::Int(value));
    }
    fn set_double(&mut self, key: ParamKey, value: f64) {
        self.set(key, Setting::Double(value));
    }
    fn set_bytes(&mut self, key: ParamKey, value: Vec<u8>) {
        self.set(key, Setting::Bytes(value));
    }
    fn set_bool(&mut self, key: ParamKey, value: bool) {
        self.set(key, Setting::Bool(value));
    }
}

impl Settings for HashMap<String, Setting> {
    fn get(&self, key: ParamKey) -> Option<Setting> {
        self.get(key.as_str()).cloned()
    }

    fn set(&mut self, key: ParamKey, value: Setting) {
        self.insert(key.into(), value);
    }
}
