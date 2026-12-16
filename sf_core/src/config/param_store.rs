use super::param_registry::{LogicalType, ParamKey, registry};
use super::settings::{Setting, Settings};
use crate::logging::sanitize_config_url_for_log;
use crate::sensitive::SensitiveString;
use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::fmt;

#[derive(Clone)]
pub struct ParamStore {
    inner: HashMap<String, Setting>,
}

/// How a setting's value may appear in `Debug` output; `None` hides it.
/// Hidden: sensitive parameters, and keys the registry does not know, which
/// may hold credentials too.
fn debug_visibility(key: &str) -> Option<LogicalType> {
    let registry = registry();
    if let Some(def) = registry.resolve(key) {
        return (!def.sensitive).then_some(def.logical_type);
    }
    // A store has no wrapper context, so a wrapper-scoped spelling can name
    // more than one parameter: show the value only if every one allows it.
    let mut named = registry
        .all_params()
        .iter()
        .filter(|def| {
            def.canonical_name.eq_ignore_ascii_case(key)
                || def
                    .aliases
                    .iter()
                    .any(|alias| alias.name.eq_ignore_ascii_case(key))
        })
        .peekable();
    let logical_type = named.peek()?.logical_type;
    named
        .all(|def| !def.sensitive && def.logical_type == logical_type)
        .then_some(logical_type)
}

impl fmt::Debug for ParamStore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut map = f.debug_map();
        for (key, value) in &self.inner {
            match (debug_visibility(key), value) {
                (Some(LogicalType::Url), Setting::String(url)) => {
                    map.entry(key, &sanitize_config_url_for_log(url));
                }
                (Some(LogicalType::Unspecified), _) => {
                    map.entry(key, value);
                }
                _ => {
                    map.entry(key, &"****");
                }
            }
        }
        map.finish()
    }
}

impl ParamStore {
    pub fn new() -> Self {
        Self {
            inner: HashMap::new(),
        }
    }

    pub(crate) fn iter(&self) -> impl Iterator<Item = (&String, &Setting)> {
        self.inner.iter()
    }

    pub fn get(&self, key: ParamKey) -> Option<&Setting> {
        self.inner.get(key.as_str())
    }

    /// Lookup by canonical parameter name (any `&str`), for dynamic keys from wrappers.
    pub fn get_any(&self, canonical_key: impl AsRef<str>) -> Option<&Setting> {
        self.inner.get(canonical_key.as_ref())
    }

    /// Extract a string value for `key`, returning `None` if absent or not a string.
    pub fn get_string(&self, key: ParamKey) -> Option<String> {
        match self.get(key)? {
            Setting::String(s) => Some(s.clone()),
            _ => None,
        }
    }

    /// Extract an integer value for `key`.
    ///
    /// Returns `Some` for `Setting::Int` directly. Also accepts
    /// `Setting::String` by attempting a decimal parse, for backward
    /// compatibility with TOML files and connection strings where numeric
    /// values may arrive as quoted strings (e.g. `port = "443"`).
    /// Returns `None` if the key is absent, the value is a non-numeric
    /// string, or the value is any other non-integer type.
    pub fn get_int(&self, key: ParamKey) -> Option<i64> {
        match self.get(key)? {
            Setting::Int(i) => Some(*i),
            Setting::String(s) => s.parse::<i64>().ok(),
            _ => None,
        }
    }

    /// Extract a floating-point value for `key`.
    ///
    /// Returns `Some` for `Setting::Double` directly. Also accepts
    /// `Setting::Int` (widened to `f64`) and `Setting::String` via a decimal
    /// parse, mirroring [`get_int`](Self::get_int)'s tolerance for numeric
    /// values that arrive as quoted strings from TOML files or connection
    /// strings. Returns `None` if the key is absent, the string is
    /// non-numeric, or the value is any other type.
    pub fn get_double(&self, key: ParamKey) -> Option<f64> {
        match self.get(key)? {
            Setting::Double(d) => Some(*d),
            Setting::Int(i) => Some(*i as f64),
            Setting::String(s) => s.parse::<f64>().ok(),
            _ => None,
        }
    }

    /// Extract a string value for `key` and wrap it in [`SensitiveString`],
    /// returning `None` if absent or not a string. Use for credential fields
    /// that must never appear in debug output.
    pub fn get_sensitive_string(&self, key: ParamKey) -> Option<SensitiveString> {
        match self.get(key)? {
            Setting::String(s) => Some(SensitiveString::from(s.clone())),
            _ => None,
        }
    }

    /// Extract a boolean value for `key`.
    ///
    /// Coercion (native `Bool`, `"true"`/`"1"`/`"on"` / `"false"`/`"0"`/`"off"`
    /// strings, non-zero `Int`) is shared with `TlsConfig::from_settings` via
    /// [`Setting::coerce_bool`]. Unrecognised strings return `None` so the
    /// caller falls through to its default rather than degrading to `false`.
    pub fn get_bool(&self, key: ParamKey) -> Option<bool> {
        self.get(key).and_then(Setting::coerce_bool)
    }

    /// Create a `ParamStore` pre-populated with all registry defaults.
    ///
    /// Use this in tests that call `ConnectionConfig::build()` directly,
    /// bypassing `resolver::resolve`. This ensures every param that has a
    /// registry default behaves as if `resolve` had been called, so the
    /// production code path, which assumes defaults are present, does not
    /// need defensive `.unwrap_or(literal)` fallbacks.
    ///
    /// **Do not** use this for a live connection's merged seed + file layers as if it were
    /// the only store:
    /// pre-populating defaults there would override TOML file settings in
    /// `resolver::resolve_with_paths` because explicit settings are applied
    /// last (Layer 1) and would overwrite file settings (Layer 3/2).
    #[cfg(test)]
    #[allow(dead_code)]
    pub(crate) fn with_registry_defaults() -> Self {
        let mut store = Self::new();
        for param in super::param_registry::registry().all_params() {
            if let Some(default) = param.default {
                store.insert(param.canonical_name.to_owned(), default.into());
            }
        }
        store
    }

    /// Insert or overwrite a setting by its canonical string key.
    pub fn insert(&mut self, key: String, value: Setting) {
        self.inner.insert(key, value);
    }

    /// Copy all entries from `other` into `self`, overwriting any existing
    /// values for the same key. Used by `resolver::resolve_with_paths` to
    /// apply each successive config layer onto the merged result.
    pub(crate) fn extend_from(&mut self, other: &ParamStore) {
        for (k, v) in &other.inner {
            self.inner.insert(k.clone(), v.clone());
        }
    }

    /// Copy entries from `other`, replacing keys case-insensitively.
    ///
    /// Registered settings are already canonicalized, but arbitrary session
    /// parameters retain their caller-provided casing until login. Layered
    /// programmatic options still need deterministic precedence for those keys.
    pub(crate) fn extend_from_case_insensitive(&mut self, other: &ParamStore) {
        let mut replacements: HashMap<String, (&String, &Setting)> =
            HashMap::with_capacity(other.inner.len());
        for (key, value) in &other.inner {
            match replacements.entry(key.to_ascii_lowercase()) {
                Entry::Vacant(entry) => {
                    entry.insert((key, value));
                }
                Entry::Occupied(mut entry) if key < entry.get().0 => {
                    // A ParamStore can contain unknown parameters that differ
                    // only by case. Prefer the lexicographically first spelling
                    // so the result does not depend on HashMap iteration order.
                    entry.insert((key, value));
                }
                Entry::Occupied(_) => {}
            }
        }

        self.inner
            .retain(|existing, _| !replacements.contains_key(&existing.to_ascii_lowercase()));
        for (_, (key, value)) in replacements {
            self.inner.insert(key.clone(), value.clone());
        }
    }

    /// Iterate over all canonical key names. Used by `validate_settings` to
    /// check for unknown parameters.
    pub(crate) fn keys(&self) -> impl Iterator<Item = &String> {
        self.inner.keys()
    }
}

impl Default for ParamStore {
    fn default() -> Self {
        Self::new()
    }
}

impl Settings for ParamStore {
    fn get(&self, key: &str) -> Option<Setting> {
        self.inner.get(key).cloned()
    }

    fn set(&mut self, key: &str, value: Setting) {
        self.inner.insert(key.to_string(), value);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::param_registry::param_names;

    const KEY: ParamKey = param_names::RETRY_BACKOFF_FACTOR;

    #[test]
    fn settings_debug_redacts_sensitive_and_unknown_values() {
        let hidden = [
            ("PaSsWoRd", "password-canary"),
            ("token", "token-canary"),
            ("private_key", "key-canary"),
            ("proxy_password", "proxy-canary"),
            ("pWd", "alias-canary"),
            ("custom_option", "unknown-canary"),
        ];
        let mut store = ParamStore::new();
        for (key, value) in hidden {
            store.insert(key.into(), Setting::String(value.into()));
        }
        store.insert(
            "WaReHoUsE".into(),
            Setting::String("visible-warehouse".into()),
        );
        store.insert("uId".into(), Setting::String("visible-user".into()));
        store.insert(
            "server_url".into(),
            Setting::String(
                "https://diag:url-password@host.example/?token=url-query#url-fragment".into(),
            ),
        );

        let debug = format!("{store:?}");
        for (key, value) in hidden {
            assert!(!debug.contains(value), "{key} value leaked");
            assert!(debug.contains(&format!("{key:?}: \"****\"")));
        }
        assert!(debug.contains("\"WaReHoUsE\": String(\"visible-warehouse\")"));
        assert!(debug.contains("\"uId\": String(\"visible-user\")"));
        assert!(debug.contains("\"server_url\": \"https://diag:****@host.example/\""));
        for secret in ["url-password", "url-query", "url-fragment"] {
            assert!(!debug.contains(secret));
        }
    }

    fn store_with(value: Setting) -> ParamStore {
        let mut s = ParamStore::new();
        s.insert(KEY.as_str().to_string(), value);
        s
    }

    #[test]
    fn get_double_coerces_numeric_forms_and_rejects_others() {
        // Native double, widened int, and decimal-string forms all succeed.
        assert_eq!(store_with(Setting::Double(1.5)).get_double(KEY), Some(1.5));
        assert_eq!(store_with(Setting::Int(3)).get_double(KEY), Some(3.0));
        assert_eq!(
            store_with(Setting::String("2.25".to_string())).get_double(KEY),
            Some(2.25)
        );
        // Non-numeric string, wrong type, and absent key return None.
        assert_eq!(
            store_with(Setting::String("abc".to_string())).get_double(KEY),
            None
        );
        assert_eq!(store_with(Setting::Bool(true)).get_double(KEY), None);
        assert_eq!(ParamStore::new().get_double(KEY), None);
    }

    #[test]
    fn case_insensitive_extend_replaces_once_and_deduplicates_overrides() {
        let mut base = ParamStore::new();
        base.insert("CUSTOM_ONE".into(), Setting::String("base-one".into()));
        base.insert("custom_two".into(), Setting::String("base-two".into()));
        base.insert("untouched".into(), Setting::Bool(true));

        let mut overrides = ParamStore::new();
        overrides.insert("custom_one".into(), Setting::String("override-one".into()));
        overrides.insert("CUSTOM_TWO".into(), Setting::String("upper".into()));
        overrides.insert("custom_two".into(), Setting::String("lower".into()));

        base.extend_from_case_insensitive(&overrides);

        assert_eq!(base.inner.len(), 3);
        assert_eq!(
            base.get_any("custom_one"),
            Some(&Setting::String("override-one".into()))
        );
        assert_eq!(
            base.get_any("CUSTOM_TWO"),
            Some(&Setting::String("upper".into()))
        );
        assert_eq!(base.get_any("custom_two"), None);
        assert_eq!(base.get_any("untouched"), Some(&Setting::Bool(true)));
    }
}
