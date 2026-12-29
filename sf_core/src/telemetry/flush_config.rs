use crate::config::param_registry::{
    DEFAULT_TELEMETRY_FLUSH_INTERVAL_MS, DEFAULT_TELEMETRY_FLUSH_SIZE,
    MAX_TELEMETRY_FLUSH_INTERVAL_MS, MAX_TELEMETRY_FLUSH_SIZE, MIN_TELEMETRY_FLUSH_INTERVAL_MS,
    param_names,
};
use crate::config::settings::{Setting, Settings};
use crate::config::{ConfigError, InvalidParameterValueSnafu};
use sf_params_spec::ParamKey;
use std::time::Duration;

/// When a connection's buffered telemetry is sent: once `size` records are buffered, and every
/// `interval` while the connection stays open.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TelemetryFlushConfig {
    pub size: usize,
    pub interval: Duration,
}

impl Default for TelemetryFlushConfig {
    fn default() -> Self {
        Self {
            size: DEFAULT_TELEMETRY_FLUSH_SIZE as usize,
            interval: Duration::from_millis(DEFAULT_TELEMETRY_FLUSH_INTERVAL_MS as u64),
        }
    }
}

impl TelemetryFlushConfig {
    pub fn from_params(settings: &dyn Settings) -> Result<Self, ConfigError> {
        Ok(Self {
            size: Self::size_from_params(settings)?,
            interval: Self::interval_from_params(settings)?,
        })
    }

    pub(crate) fn size_from_params(settings: &dyn Settings) -> Result<usize, ConfigError> {
        let size = bounded_int(
            settings,
            param_names::TELEMETRY_FLUSH_SIZE,
            1,
            MAX_TELEMETRY_FLUSH_SIZE,
        )?
        .unwrap_or(DEFAULT_TELEMETRY_FLUSH_SIZE);
        Ok(size as usize)
    }

    pub(crate) fn interval_from_params(settings: &dyn Settings) -> Result<Duration, ConfigError> {
        let interval_ms = bounded_int(
            settings,
            param_names::TELEMETRY_FLUSH_INTERVAL_MS,
            MIN_TELEMETRY_FLUSH_INTERVAL_MS,
            MAX_TELEMETRY_FLUSH_INTERVAL_MS,
        )?
        .unwrap_or(DEFAULT_TELEMETRY_FLUSH_INTERVAL_MS);
        Ok(Duration::from_millis(interval_ms as u64))
    }
}

fn bounded_int(
    settings: &dyn Settings,
    parameter: ParamKey,
    min: i64,
    max: i64,
) -> Result<Option<i64>, ConfigError> {
    let Some(setting) = settings.get(parameter) else {
        return Ok(None);
    };
    let parsed = match &setting {
        Setting::Int(value) => Some(*value),
        Setting::String(value) => value.trim().parse::<i64>().ok(),
        _ => None,
    };
    match parsed {
        Some(value) if (min..=max).contains(&value) => Ok(Some(value)),
        _ => InvalidParameterValueSnafu {
            parameter,
            value: setting.to_wire_string(),
            explanation: format!("must be an integer from {min} to {max}"),
        }
        .fail(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::param_store::ParamStore;

    fn settings(entries: &[(ParamKey, Setting)]) -> ParamStore {
        let mut store = ParamStore::default();
        for (key, value) in entries {
            store.insert(*key, value.clone());
        }
        store
    }

    #[test]
    fn unset_keys_use_the_defaults() {
        let config = TelemetryFlushConfig::from_params(&settings(&[])).unwrap();

        assert_eq!(config, TelemetryFlushConfig::default());
        assert_eq!(config.size, 100);
        assert_eq!(config.interval, Duration::from_secs(60));
    }

    #[test]
    fn accepts_integers_and_integer_text_inside_the_bounds() {
        let config = TelemetryFlushConfig::from_params(&settings(&[
            (
                ParamKey::new("telemetry_flush_size"),
                Setting::String(" 50 ".into()),
            ),
            (
                ParamKey::new("telemetry_flush_interval_ms"),
                Setting::Int(30_000),
            ),
        ]))
        .unwrap();

        assert_eq!(config.size, 50);
        assert_eq!(config.interval, Duration::from_secs(30));
    }

    #[test]
    fn accepts_both_ends_of_each_range() {
        for (size, interval) in [(1, 1_000), (10_000, 86_400_000)] {
            let config = TelemetryFlushConfig::from_params(&settings(&[
                (ParamKey::new("telemetry_flush_size"), Setting::Int(size)),
                (
                    ParamKey::new("telemetry_flush_interval_ms"),
                    Setting::Int(interval),
                ),
            ]))
            .unwrap();

            assert_eq!(config.size as i64, size);
            assert_eq!(config.interval, Duration::from_millis(interval as u64));
        }
    }

    #[test]
    fn rejects_size_outside_the_range_or_not_an_integer() {
        for value in [
            Setting::Int(0),
            Setting::Int(-5),
            Setting::Int(10_001),
            Setting::String("abc".into()),
            Setting::String("1.5".into()),
            Setting::Bool(true),
        ] {
            let error = TelemetryFlushConfig::from_params(&settings(&[(
                ParamKey::new("telemetry_flush_size"),
                value.clone(),
            )]))
            .unwrap_err();

            assert_eq!(
                error.to_string(),
                format!(
                    "Invalid value '{}' for parameter 'telemetry_flush_size' - must be an integer from 1 to 10000",
                    value.to_wire_string()
                )
            );
        }
    }

    #[test]
    fn rejects_interval_outside_the_range_or_not_an_integer() {
        for value in [
            Setting::Int(999),
            Setting::Int(0),
            Setting::Int(86_400_001),
            Setting::String("soon".into()),
            Setting::Bool(true),
        ] {
            let error = TelemetryFlushConfig::from_params(&settings(&[(
                ParamKey::new("telemetry_flush_interval_ms"),
                value.clone(),
            )]))
            .unwrap_err();

            assert_eq!(
                error.to_string(),
                format!(
                    "Invalid value '{}' for parameter 'telemetry_flush_interval_ms' - must be an integer from 1000 to 86400000",
                    value.to_wire_string()
                )
            );
        }
    }
}
