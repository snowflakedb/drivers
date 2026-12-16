//! Snowflake parameter-binding JSON construction from typed Rust values.
//!
//! This module builds the `bindings` JSON object Snowflake's query API expects
//! for server-side parameter binding, directly from a typed [`ParamValue`]
//! enum. The wire-text encodings are modelled on ODBC's `WriteWire` converters
//! but implemented independently.
//!
//! ## Why every value is a JSON string
//!
//! Every Snowflake bind value travels on the wire as text: the JSON envelope
//! is `{"type": "<logical type>", "value": "<wire text>"}` and the server
//! parses `value` according to `type`. Emitting a bare JSON number or boolean
//! would change the parse path and is rejected by the server, so non-NULL
//! values are always [`serde_json::Value::String`]; NULL cells are JSON
//! `null`.
//!
//! ## Output shape
//!
//! Keys are 1-indexed strings (`"1"` is the first bind variable):
//!
//! - Single parameter set: `{"1": {"type": "FIXED", "value": "123"}, ...}`
//! - Array binding:        `{"1": {"type": "FIXED", "value": ["1", null, "3"]}, ...}`
//!
//! For an array binding the per-parameter `type` is derived from the first
//! non-NULL value in the column; a column that is entirely NULL is tagged
//! `ANY`.
//!
//! ## Differences from the ODBC converters
//!
//! - `TIMESTAMP_NTZ` treats the wall-clock fields as UTC and sends epoch
//!   nanoseconds tagged `TIMESTAMP_NTZ`, as [documented][bindings] and used by
//!   the Python and Go connectors. ODBC instead sends a `TEXT` wall-clock
//!   literal for legacy compatibility.
//! - `TIMESTAMP_LTZ` sends the instant as epoch nanoseconds tagged
//!   `TIMESTAMP_LTZ`, also as [documented][bindings] and used by Python and Go.
//!   ODBC sends a `TEXT` wall-clock literal whose interpretation depends on the
//!   session `TIMEZONE` and `TIMESTAMP_INPUT_FORMAT`. Callers who want that
//!   interpretation can pass a wall-clock literal as [`ParamValue::Text`].
//! - `TIMESTAMP_TZ` uses ODBC's two-token format but is not limited to ODBC's
//!   `i64` nanosecond window (1677–2262). All three timestamp variants support
//!   Snowflake's recommended years, 1582–9999.
//! - `TIME` and the timestamp variants explicitly reject chrono leap seconds;
//!   the ODBC wire writers do not perform this check.
//! - `FIXED` integers and decimals are limited to 38 digits and decimal scales
//!   to 37. ODBC's wire writers don't enforce these limits and its decimal
//!   converter can pass through caller-supplied text.
//!
//! [bindings]: https://docs.snowflake.com/en/developer-guide/sql-api/submitting-requests#label-sql-api-bind-variables
//!
//! ## Interval values
//!
//! Unlike the ODBC converters, which can format interval components, the
//! builder takes pre-formatted literals and sends them verbatim. See
//! [`ParamValue::IntervalYearMonth`] and [`ParamValue::IntervalDayTime`] for
//! ODBC-compatible forms and examples.

use chrono::{DateTime, NaiveDate, NaiveDateTime, NaiveTime, Timelike, Utc};
use serde_json::Value;
use snafu::{Location, ResultExt, Snafu, ensure};
use std::collections::BTreeMap;

use crate::rest::snowflake::query_request::BindParameter;

/// The Unix epoch (1970-01-01), used as the origin for `DATE` encoding.
///
/// Built with a `const` match rather than `.unwrap()` so the compiler proves
/// the date is valid; `from_ymd_opt(1970, 1, 1)` can never be `None`, so the
/// `unreachable!` arm is dead. Mirrors the `UNIX_EPOCH` constant in the ODBC
/// `date` converter.
const UNIX_EPOCH: NaiveDate = match NaiveDate::from_ymd_opt(1970, 1, 1) {
    Some(date) => date,
    None => unreachable!(),
};

const NANOS_PER_SECOND: u32 = 1_000_000_000;

/// Bias added to a `TIMESTAMP_TZ` offset before it is written to the wire.
///
/// The server expects the second token of a `TIMESTAMP_TZ` value as
/// `offset_minutes + 1440` (= 24 * 60). The bias keeps the token non-negative
/// for every legal timezone offset and matches the legacy ODBC / Python
/// connectors.
const TZ_OFFSET_BIAS_MINUTES: i32 = 1440;

/// Maximum magnitude, in minutes, of a legal `TIMESTAMP_TZ` offset.
///
/// The driver accepts offsets within +/-1439 minutes (past the +/-14:00 the
/// SQL spec requires), matching the ODBC converter. Validating against this
/// bound also guarantees `offset_minutes + TZ_OFFSET_BIAS_MINUTES` cannot
/// overflow `i32` for arbitrary caller input to `ParamValue::TimestampTz`.
const MAX_TZ_OFFSET_MINUTES: i32 = 1439;

/// Largest magnitude a `FIXED` bind may have: `NUMBER` holds at most 38
/// digits.
const MAX_FIXED_MAGNITUDE: u128 = 10u128.pow(38) - 1;

/// Largest scale Snowflake accepts for `NUMBER(p, s)`.
const MAX_FIXED_SCALE: u8 = 37;

/// A typed parameter value to bind. Each variant maps to a Snowflake logical
/// type and a canonical wire-text encoding.
///
/// `TIME` and timestamp variants return [`BindingError::LeapSecond`] for
/// chrono leap seconds instead of sending a different time.
#[derive(Debug, Clone, PartialEq)]
pub enum ParamValue {
    /// SQL `NULL`: `{"type": "ANY", "value": null}` (or a `null` array element).
    Null,
    /// Integer (`FIXED`); encoded as decimal digits. At most 38 digits.
    Fixed(i128),
    /// Scaled decimal (`FIXED`), equal to `unscaled / 10^scale`; encoded as a
    /// plain decimal string with exactly `scale` fractional digits
    /// (`unscaled: 12345, scale: 2` is `"123.45"`). `unscaled` holds at most
    /// 38 digits and `scale` is at most 37.
    Decimal {
        /// The value multiplied by `10^scale`.
        unscaled: i128,
        /// Number of digits after the decimal point.
        scale: u8,
    },
    /// Floating point (`REAL`); non-finite values encode as `NaN`, `Infinity`,
    /// or `-Infinity`.
    Real(f64),
    /// Boolean (`BOOLEAN`); encoded as `"true"` / `"false"`.
    Boolean(bool),
    /// UTF-8 text (`TEXT`), passed through verbatim.
    Text(String),
    /// Binary (`BINARY`); encoded as lowercase hex, two chars per byte.
    Binary(Vec<u8>),
    /// Calendar date (`DATE`); encoded as milliseconds since 1970-01-01.
    Date(NaiveDate),
    /// Wall-clock time (`TIME`); encoded as nanoseconds since midnight.
    Time(NaiveTime),
    /// Wall-clock timestamp (`TIMESTAMP_NTZ`); encoded as nanoseconds since
    /// the Unix epoch, reading the wall-clock fields as UTC. This is the
    /// documented binding used by the Python and Go connectors, intentionally
    /// distinct from ODBC's `TEXT` wall-clock literal.
    TimestampNtz(NaiveDateTime),
    /// An instant (`TIMESTAMP_LTZ`); encoded as nanoseconds since the Unix
    /// epoch. Independent of the session `TIMEZONE` and
    /// `TIMESTAMP_INPUT_FORMAT`; intentionally differs from the ODBC
    /// converter, which sends a `TEXT` wall-clock literal.
    TimestampLtz(DateTime<Utc>),
    /// Timestamp with timezone (`TIMESTAMP_TZ`); encoded as two space-separated
    /// tokens `"<epoch_nanos> <offset_minutes + 1440>"`.
    TimestampTz {
        /// The instant, in UTC.
        utc: NaiveDateTime,
        /// Original UTC offset in minutes (e.g. `330` for `+05:30`).
        offset_minutes: i32,
    },
    /// Year-month interval (`INTERVAL_YEAR_MONTH`), supplied as a
    /// **pre-formatted literal string** and sent to the server verbatim — the
    /// builder does not assemble it from components.
    ///
    /// ODBC-compatible forms (`<sign>` is empty or `-`, and `(2)` marks a
    /// field zero-padded to two digits):
    ///
    /// ```text
    /// <sign><years>                // YEAR          e.g. "5",   "-3"
    /// <sign><months>               // MONTH         e.g. "11",  "-6"
    /// <sign><years>-<months(2)>    // YEAR_TO_MONTH  e.g. "5-06", "-3-11"
    /// ```
    IntervalYearMonth(String),
    /// Day-time interval (`INTERVAL_DAY_TIME`), supplied as a **pre-formatted
    /// literal string** and sent to the server verbatim — the builder does not
    /// assemble it from components.
    ///
    /// In these ODBC-compatible forms, `<sign>` is empty or `-`, interior time
    /// fields are zero-padded to two digits, and seconds carry a six-digit
    /// microsecond fraction. The builder does not enforce the field widths.
    ///
    /// ```text
    /// <sign><days>                                        // DAY              "5"
    /// <sign><hours>                                       // HOUR             "12"
    /// <sign><minutes>                                     // MINUTE           "30"
    /// <sign><seconds>.<micros(6)>                         // SECOND           "45.123456"
    /// <sign><days> <hours(2)>                             // DAY_TO_HOUR      "5 12"
    /// <sign><days> <hours(2)>:<minutes(2)>                // DAY_TO_MINUTE    "5 12:30"
    /// <sign><days> <hours(2)>:<minutes(2)>:<secs(2)>.<micros(6)> // DAY_TO_SECOND "5 12:30:45.123456"
    /// <sign><hours>:<minutes(2)>                          // HOUR_TO_MINUTE   "12:30"
    /// <sign><hours>:<minutes(2)>:<secs(2)>.<micros(6)>    // HOUR_TO_SECOND   "12:30:45.123456"
    /// <sign><minutes>:<secs(2)>.<micros(6)>               // MINUTE_TO_SECOND "30:45.123456"
    /// ```
    IntervalDayTime(String),
}

/// Errors produced while building the bindings JSON object.
#[derive(Debug, Snafu, error_trace::ErrorTrace)]
pub enum BindingError {
    #[snafu(display("FIXED value has more than 38 digits"))]
    FixedPrecisionExceeded {
        #[snafu(implicit)]
        location: Location,
    },
    #[snafu(display("FIXED scale exceeds the maximum of 37"))]
    FixedScaleOutOfRange {
        #[snafu(implicit)]
        location: Location,
    },
    #[snafu(display("Snowflake temporal bindings do not support leap seconds"))]
    LeapSecond {
        #[snafu(implicit)]
        location: Location,
    },
    // `index` stays zero-based for callers indexing their own columns; the
    // message names the bind variable as it is numbered in SQL and on the wire.
    #[snafu(display(
        "bind variable {} mixes multiple logical types ({first} and {second})",
        index + 1
    ))]
    MixedColumnTypes {
        index: usize,
        first: &'static str,
        second: &'static str,
        #[snafu(implicit)]
        location: Location,
    },
    #[snafu(display(
        "bind variable {} has {actual} values, expected {expected}",
        index + 1
    ))]
    MismatchedColumnLengths {
        index: usize,
        expected: usize,
        actual: usize,
        #[snafu(implicit)]
        location: Location,
    },
    #[snafu(display("TIMESTAMP_TZ offset is outside the legal range of +/-1439 minutes"))]
    TimestampTzOffsetOutOfRange {
        #[snafu(implicit)]
        location: Location,
    },
    #[snafu(display("failed to serialize bindings to JSON"))]
    Serialization {
        source: serde_json::Error,
        #[snafu(implicit)]
        location: Location,
    },
}

/// Build the bindings JSON for a single parameter set (one row).
///
/// `params[i]` is bind variable `i + 1`. Each parameter emits
/// `{"type": <logical type>, "value": <string-or-null>}`; a [`ParamValue::Null`]
/// emits `{"type": "ANY", "value": null}`.
pub fn to_json_single(params: &[ParamValue]) -> Result<String, BindingError> {
    let mut bindings = BTreeMap::new();

    for (index, param) in params.iter().enumerate() {
        let (logical_type, wire) = encode(param)?;
        let value = wire.map_or(Value::Null, Value::String);

        bindings.insert((index + 1).to_string(), bind_parameter(logical_type, value));
    }

    serde_json::to_string(&bindings).context(SerializationSnafu)
}

/// The wire envelope for one bind variable: `{"type": ..., "value": ...}`.
fn bind_parameter(logical_type: &str, value: Value) -> BindParameter {
    BindParameter {
        type_: logical_type.to_string(),
        value,
        format: None,
        schema: None,
    }
}

/// Build the bindings JSON for an array binding (multiple rows).
///
/// `columns[i]` is the list of values for bind variable `i + 1` across all
/// rows, so every column must have the same length. Each parameter emits
/// `{"type": <logical type>, "value": [<string-or-null>, ...]}`.
///
/// The per-parameter `type` is taken from the first non-NULL value in the
/// column; a column that is entirely NULL is tagged `ANY`. NULL cells never
/// participate in type derivation, so an `ANY` (NULL) value does not count as a
/// distinct logical type when detecting mixed columns.
pub fn to_json_arrays(columns: &[Vec<ParamValue>]) -> Result<String, BindingError> {
    let mut bindings = BTreeMap::new();

    // The first column establishes the row count; every other column must
    // match it so the emitted value arrays stay aligned per bind variable.
    // An empty `columns` slice produces an empty object; a length-0 column is
    // only valid when every column is length 0.
    let expected = columns.first().map_or(0, |column| column.len());

    // Checked for every column before any cell is encoded, so a ragged batch
    // fails without first formatting the columns ahead of the short one.
    if let Some((index, column)) = columns
        .iter()
        .enumerate()
        .find(|(_, column)| column.len() != expected)
    {
        return MismatchedColumnLengthsSnafu {
            index,
            expected,
            actual: column.len(),
        }
        .fail();
    }

    for (index, column) in columns.iter().enumerate() {
        // The wire format carries one `type` per bind variable, not per cell.
        // "ANY" doubles as the "not yet determined" sentinel: no non-NULL
        // value ever encodes to "ANY", so the first non-NULL value always
        // replaces it with a real logical type.
        let mut logical_type = "ANY";
        let mut values: Vec<Value> = Vec::with_capacity(column.len());

        for param in column {
            let (cell_type, wire) = encode(param)?;
            match wire {
                Some(text) => {
                    if logical_type == "ANY" {
                        logical_type = cell_type;
                    } else if logical_type != cell_type {
                        return MixedColumnTypesSnafu {
                            index,
                            first: logical_type,
                            second: cell_type,
                        }
                        .fail();
                    }
                    values.push(Value::String(text));
                }
                None => values.push(Value::Null),
            }
        }

        bindings.insert(
            (index + 1).to_string(),
            bind_parameter(logical_type, Value::Array(values)),
        );
    }

    serde_json::to_string(&bindings).context(SerializationSnafu)
}

/// Encode a single value into its `(logical type, wire text)` pair.
///
/// Returns `None` for the wire text when the value is [`ParamValue::Null`]
/// (which the callers render as JSON `null`); every other variant returns
/// `Some(text)` where `text` is placed verbatim into a JSON string (serde
/// applies the JSON escaping).
fn encode(value: &ParamValue) -> Result<(&'static str, Option<String>), BindingError> {
    Ok(match value {
        ParamValue::Null => ("ANY", None),
        ParamValue::Fixed(v) => ("FIXED", Some(encode_fixed(*v, 0)?)),
        ParamValue::Decimal { unscaled, scale } => {
            ("FIXED", Some(encode_fixed(*unscaled, *scale)?))
        }
        ParamValue::Real(v) => ("REAL", Some(encode_real(*v))),
        ParamValue::Boolean(v) => ("BOOLEAN", Some(v.to_string())),
        ParamValue::Text(v) => ("TEXT", Some(v.clone())),
        ParamValue::Binary(v) => ("BINARY", Some(encode_binary(v))),
        ParamValue::Date(v) => ("DATE", Some(encode_date(*v))),
        ParamValue::Time(v) => ("TIME", Some(encode_time(v)?)),
        ParamValue::TimestampNtz(v) => (
            "TIMESTAMP_NTZ",
            Some(epoch_nanos(&v.and_utc())?.to_string()),
        ),
        ParamValue::TimestampLtz(v) => ("TIMESTAMP_LTZ", Some(epoch_nanos(v)?.to_string())),
        ParamValue::TimestampTz {
            utc,
            offset_minutes,
        } => ("TIMESTAMP_TZ", Some(encode_tz(utc, *offset_minutes)?)),
        ParamValue::IntervalYearMonth(v) => ("INTERVAL_YEAR_MONTH", Some(v.clone())),
        ParamValue::IntervalDayTime(v) => ("INTERVAL_DAY_TIME", Some(v.clone())),
    })
}

/// Encode `unscaled / 10^scale` as a plain decimal string for the `FIXED`
/// wire type, with exactly `scale` fractional digits.
///
/// Rejects values `NUMBER` cannot hold (more than 38 digits, or a scale above
/// 37) so the caller gets a specific error instead of a server-side bind
/// failure.
fn encode_fixed(unscaled: i128, scale: u8) -> Result<String, BindingError> {
    let magnitude = unscaled.unsigned_abs();
    ensure!(
        magnitude <= MAX_FIXED_MAGNITUDE,
        FixedPrecisionExceededSnafu
    );
    ensure!(scale <= MAX_FIXED_SCALE, FixedScaleOutOfRangeSnafu);
    if scale == 0 {
        return Ok(unscaled.to_string());
    }

    let divisor = 10u128.pow(u32::from(scale));
    let integer = magnitude / divisor;
    let fraction = magnitude % divisor;
    let width = usize::from(scale);
    let sign = if unscaled < 0 { "-" } else { "" };
    Ok(format!("{sign}{integer}.{fraction:0width$}"))
}

/// Encode an `f64` for the `REAL` wire type.
///
/// The JSON bind parser requires the full words `Infinity` / `-Infinity`
/// (Rust's `Display` emits `inf` / `-inf`, which the server rejects). `NaN`
/// already matches Rust's output and finite values pass through unchanged.
fn encode_real(value: f64) -> String {
    if value.is_nan() {
        "NaN".to_string()
    } else if value == f64::INFINITY {
        "Infinity".to_string()
    } else if value == f64::NEG_INFINITY {
        "-Infinity".to_string()
    } else {
        value.to_string()
    }
}

/// Encode bytes as lowercase hex, two chars per byte (matching the ODBC
/// `BINARY` converter's `hex_encode_lowercase`).
fn encode_binary(bytes: &[u8]) -> String {
    hex::encode(bytes)
}

/// Encode a `NaiveDate` as milliseconds since the Unix epoch. Whole days are
/// widened to milliseconds, matching the ODBC `DATE` converter.
fn encode_date(date: NaiveDate) -> String {
    let millis = (date - UNIX_EPOCH).num_days() * 86_400_000;
    millis.to_string()
}

/// Encode a `NaiveTime` as nanoseconds since midnight.
fn encode_time(time: &NaiveTime) -> Result<String, BindingError> {
    let nanos = checked_subsec_nanos(time.nanosecond())?;
    let total_nanos = u64::from(time.num_seconds_from_midnight()) * u64::from(NANOS_PER_SECOND)
        + u64::from(nanos);
    Ok(total_nanos.to_string())
}

/// Nanoseconds since the Unix epoch. `i64` only spans 1677..2262, while
/// Snowflake timestamps reach year 9999.
fn epoch_nanos(dt: &DateTime<Utc>) -> Result<i128, BindingError> {
    let nanos = checked_subsec_nanos(dt.timestamp_subsec_nanos())?;
    Ok(i128::from(dt.timestamp()) * i128::from(NANOS_PER_SECOND) + i128::from(nanos))
}

fn checked_subsec_nanos(nanos: u32) -> Result<u32, BindingError> {
    // Chrono represents a leap second as overflow in the sub-second field.
    ensure!(nanos < NANOS_PER_SECOND, LeapSecondSnafu);
    Ok(nanos)
}

/// Encode a `TIMESTAMP_TZ` as `"<epoch_nanos> <offset_minutes + 1440>"`.
///
/// The bias ([`TZ_OFFSET_BIAS_MINUTES`]) keeps the offset token non-negative
/// for any legal offset. `offset_minutes` is caller-supplied on the public API,
/// so it is validated against [`MAX_TZ_OFFSET_MINUTES`] first: this rejects
/// nonsensical offsets and guarantees the biased sum cannot overflow `i32`.
/// Returns [`BindingError::TimestampTzOffsetOutOfRange`] for an out-of-range
/// offset.
fn encode_tz(utc: &NaiveDateTime, offset_minutes: i32) -> Result<String, BindingError> {
    ensure!(
        (-MAX_TZ_OFFSET_MINUTES..=MAX_TZ_OFFSET_MINUTES).contains(&offset_minutes),
        TimestampTzOffsetOutOfRangeSnafu
    );
    Ok(format!(
        "{} {}",
        epoch_nanos(&utc.and_utc())?,
        offset_minutes + TZ_OFFSET_BIAS_MINUTES
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(json: &str) -> Value {
        serde_json::from_str(json).expect("produced JSON must parse")
    }

    fn single(param: ParamValue) -> Value {
        parse(&to_json_single(&[param]).expect("encode single"))
    }

    #[test]
    fn fixed_encodes_as_string() {
        let v = single(ParamValue::Fixed(-42));
        assert_eq!(v["1"]["type"], "FIXED");
        assert!(v["1"]["value"].is_string(), "value must be a JSON string");
        assert_eq!(v["1"]["value"], "-42");
    }

    #[test]
    fn decimal_encodes_as_plain_decimal_string() {
        for (unscaled, scale, expected) in [
            (12345, 2, "123.45"),
            (12340, 2, "123.40"),
            (-5, 2, "-0.05"),
            (123, 5, "0.00123"),
            (0, 3, "0.000"),
            (7, 0, "7"),
            (1, 37, "0.0000000000000000000000000000000000001"),
        ] {
            let v = single(ParamValue::Decimal { unscaled, scale });
            assert_eq!(v["1"]["type"], "FIXED");
            assert_eq!(v["1"]["value"], expected);
        }
    }

    #[test]
    fn fixed_accepts_38_digits_and_rejects_39() {
        let max = 10i128.pow(38) - 1;
        assert_eq!(
            single(ParamValue::Fixed(-max))["1"]["value"],
            (-max).to_string()
        );
        assert_eq!(
            single(ParamValue::Decimal {
                unscaled: max,
                scale: 37
            })["1"]["value"],
            "9.9999999999999999999999999999999999999"
        );

        for param in [
            ParamValue::Fixed(max + 1),
            ParamValue::Fixed(i128::MIN),
            ParamValue::Decimal {
                unscaled: -max - 1,
                scale: 2,
            },
        ] {
            let err = to_json_single(&[param]).unwrap_err();
            assert!(
                matches!(err, BindingError::FixedPrecisionExceeded { .. }),
                "got {err:?}"
            );
        }
    }

    #[test]
    fn decimal_scale_above_37_is_rejected() {
        let [near_limit, far_from_limit] = [38, u8::MAX].map(|scale| {
            let err = to_json_single(&[ParamValue::Decimal { unscaled: 1, scale }]).unwrap_err();
            assert!(
                matches!(err, BindingError::FixedScaleOutOfRange { .. }),
                "got {err:?}"
            );
            format!("{err} {err:?}")
        });
        assert_eq!(
            near_limit, far_from_limit,
            "diagnostics must not expose the supplied scale"
        );
    }

    #[test]
    fn boolean_encodes_as_string() {
        let v = single(ParamValue::Boolean(true));
        assert_eq!(v["1"]["type"], "BOOLEAN");
        assert!(v["1"]["value"].is_string());
        assert_eq!(v["1"]["value"], "true");
    }

    #[test]
    fn binary_encodes_as_lowercase_hex() {
        let v = single(ParamValue::Binary(vec![0xDE, 0xAD, 0xBE, 0xEF]));
        assert_eq!(v["1"]["type"], "BINARY");
        assert_eq!(v["1"]["value"], "deadbeef");
    }

    #[test]
    fn date_epoch_is_zero() {
        let v = single(ParamValue::Date(
            NaiveDate::from_ymd_opt(1970, 1, 1).unwrap(),
        ));
        assert_eq!(v["1"]["type"], "DATE");
        assert_eq!(v["1"]["value"], "0");
    }

    #[test]
    fn date_one_day_after_epoch() {
        let v = single(ParamValue::Date(
            NaiveDate::from_ymd_opt(1970, 1, 2).unwrap(),
        ));
        assert_eq!(v["1"]["type"], "DATE");
        assert_eq!(v["1"]["value"], "86400000");
    }

    #[test]
    fn time_encodes_nanos_from_midnight() {
        let t = NaiveTime::from_hms_nano_opt(0, 0, 1, 123).unwrap();
        let v = single(ParamValue::Time(t));
        assert_eq!(v["1"]["type"], "TIME");
        assert_eq!(v["1"]["value"], "1000000123");
    }

    #[test]
    fn temporal_binds_reject_leap_seconds() {
        let dt = NaiveDate::from_ymd_opt(2016, 12, 31)
            .unwrap()
            .and_hms_nano_opt(23, 59, 59, 1_000_000_000)
            .unwrap();

        for (name, param) in [
            ("TIME", ParamValue::Time(dt.time())),
            ("TIMESTAMP_NTZ", ParamValue::TimestampNtz(dt)),
            ("TIMESTAMP_LTZ", ParamValue::TimestampLtz(dt.and_utc())),
            (
                "TIMESTAMP_TZ",
                ParamValue::TimestampTz {
                    utc: dt,
                    offset_minutes: 0,
                },
            ),
        ] {
            let err = to_json_single(&[param]).expect_err(name);
            assert!(
                matches!(err, BindingError::LeapSecond { .. }),
                "got {err:?}"
            );
        }
    }

    #[test]
    fn binding_errors_omit_invalid_values() {
        let leap_second = NaiveTime::from_hms_nano_opt(23, 59, 59, 1_500_000_000).unwrap();
        let utc = UNIX_EPOCH.and_hms_opt(0, 0, 0).unwrap();
        for (param, raw) in [
            (ParamValue::Fixed(i128::MIN), i128::MIN.to_string()),
            (ParamValue::Time(leap_second), leap_second.to_string()),
            (
                ParamValue::TimestampTz {
                    utc,
                    offset_minutes: i32::MAX,
                },
                i32::MAX.to_string(),
            ),
        ] {
            let err = to_json_single(&[param]).unwrap_err();
            assert!(!format!("{err} {err:?}").contains(&raw));
        }
    }

    #[test]
    fn timestamp_tz_encodes_epoch_and_biased_offset() {
        let utc = NaiveDate::from_ymd_opt(1970, 1, 1)
            .unwrap()
            .and_hms_opt(0, 0, 0)
            .unwrap();
        let v = single(ParamValue::TimestampTz {
            utc,
            offset_minutes: 330,
        });
        assert_eq!(v["1"]["type"], "TIMESTAMP_TZ");
        assert_eq!(v["1"]["value"], "0 1770");
    }

    #[test]
    fn timestamp_tz_offset_out_of_range_is_rejected() {
        let utc = NaiveDate::from_ymd_opt(2024, 1, 1)
            .unwrap()
            .and_hms_opt(0, 0, 0)
            .unwrap();
        // i32::MAX would overflow `offset_minutes + 1440`; the builder must
        // return an error rather than panic (debug) or wrap (release).
        let err = to_json_single(&[ParamValue::TimestampTz {
            utc,
            offset_minutes: i32::MAX,
        }])
        .expect_err("out-of-range offset must be rejected");
        assert!(matches!(
            err,
            BindingError::TimestampTzOffsetOutOfRange { .. }
        ));
    }

    #[test]
    fn timestamp_tz_offset_boundaries_are_accepted() {
        let utc = NaiveDate::from_ymd_opt(1970, 1, 1)
            .unwrap()
            .and_hms_opt(0, 0, 0)
            .unwrap();
        for (offset_minutes, biased) in [(MAX_TZ_OFFSET_MINUTES, 2879), (-MAX_TZ_OFFSET_MINUTES, 1)]
        {
            let v = single(ParamValue::TimestampTz {
                utc,
                offset_minutes,
            });
            assert_eq!(v["1"]["type"], "TIMESTAMP_TZ");
            assert_eq!(v["1"]["value"], Value::String(format!("0 {biased}")));
        }
    }

    #[test]
    fn interval_year_month_is_verbatim() {
        let v = single(ParamValue::IntervalYearMonth("5-06".to_string()));
        assert_eq!(v["1"]["type"], "INTERVAL_YEAR_MONTH");
        assert_eq!(v["1"]["value"], "5-06");
    }

    #[test]
    fn interval_day_time_is_verbatim() {
        let v = single(ParamValue::IntervalDayTime("1 02:03:04.500000".to_string()));
        assert_eq!(v["1"]["type"], "INTERVAL_DAY_TIME");
        assert_eq!(v["1"]["value"], "1 02:03:04.500000");
    }

    #[test]
    fn real_special_and_finite_values() {
        assert_eq!(single(ParamValue::Real(f64::NAN))["1"]["value"], "NaN");
        assert_eq!(
            single(ParamValue::Real(f64::INFINITY))["1"]["value"],
            "Infinity"
        );
        assert_eq!(
            single(ParamValue::Real(f64::NEG_INFINITY))["1"]["value"],
            "-Infinity"
        );

        let finite = single(ParamValue::Real(1.5));
        assert_eq!(finite["1"]["type"], "REAL");
        assert!(finite["1"]["value"].is_string());
        assert_eq!(finite["1"]["value"], "1.5");
    }

    #[test]
    fn null_single_is_any_null() {
        let v = single(ParamValue::Null);
        assert_eq!(v["1"]["type"], "ANY");
        assert!(v["1"]["value"].is_null());
    }

    #[test]
    fn text_requiring_escaping_round_trips() {
        let raw = "a\"b\nc\t\u{1F600} café";
        let v = single(ParamValue::Text(raw.to_string()));
        assert_eq!(v["1"]["type"], "TEXT");
        assert_eq!(v["1"]["value"].as_str().unwrap(), raw);
    }

    #[test]
    fn ltz_encodes_instant_as_epoch_nanos() {
        let instant = NaiveDate::from_ymd_opt(2024, 1, 2)
            .unwrap()
            .and_hms_nano_opt(3, 4, 5, 123_456_000)
            .unwrap()
            .and_utc();
        let v = single(ParamValue::TimestampLtz(instant));
        assert_eq!(v["1"]["type"], "TIMESTAMP_LTZ");
        assert_eq!(v["1"]["value"], "1704164645123456000");
    }

    #[test]
    fn timestamps_cover_snowflakes_recommended_year_range() {
        let max = NaiveDate::from_ymd_opt(9999, 12, 31)
            .unwrap()
            .and_hms_nano_opt(23, 59, 59, 999_999_999)
            .unwrap();
        // The sub-second part is positive even before the Unix epoch.
        let early = NaiveDate::from_ymd_opt(1582, 1, 1)
            .unwrap()
            .and_hms_nano_opt(0, 0, 0, 1)
            .unwrap();
        let epoch = UNIX_EPOCH.and_hms_opt(0, 0, 0).unwrap();

        for (dt, nanos) in [
            (early, "-12244089599999999999"),
            (epoch, "0"),
            (max, "253402300799999999999"),
        ] {
            let ntz = single(ParamValue::TimestampNtz(dt));
            assert_eq!(ntz["1"]["type"], "TIMESTAMP_NTZ");
            assert_eq!(ntz["1"]["value"], nanos);

            let ltz = single(ParamValue::TimestampLtz(dt.and_utc()));
            assert_eq!(ltz["1"]["value"], nanos);

            let tz = single(ParamValue::TimestampTz {
                utc: dt,
                offset_minutes: -60,
            });
            assert_eq!(tz["1"]["value"], format!("{nanos} 1380"));
        }
    }

    #[test]
    fn arrays_two_columns_three_rows_with_null() {
        let columns = vec![
            vec![
                ParamValue::Fixed(1),
                ParamValue::Null,
                ParamValue::Decimal {
                    unscaled: 345,
                    scale: 2,
                },
            ],
            vec![
                ParamValue::Text("a".to_string()),
                ParamValue::Text("b".to_string()),
                ParamValue::Null,
            ],
        ];
        let v = parse(&to_json_arrays(&columns).expect("encode arrays"));

        assert_eq!(v["1"]["type"], "FIXED");
        assert_eq!(v["1"]["value"], serde_json::json!(["1", null, "3.45"]));

        assert_eq!(v["2"]["type"], "TEXT");
        assert_eq!(v["2"]["value"], serde_json::json!(["a", "b", null]));
    }

    #[test]
    fn arrays_all_null_column_is_any() {
        let columns = vec![vec![ParamValue::Null, ParamValue::Null]];
        let v = parse(&to_json_arrays(&columns).expect("encode arrays"));
        assert_eq!(v["1"]["type"], "ANY");
        assert_eq!(v["1"]["value"], serde_json::json!([null, null]));
    }

    #[test]
    fn arrays_mixed_types_error() {
        let columns = vec![vec![
            ParamValue::Fixed(1),
            ParamValue::Text("x".to_string()),
        ]];
        let err = to_json_arrays(&columns).unwrap_err();
        assert!(
            matches!(
                err,
                BindingError::MixedColumnTypes {
                    index: 0,
                    first: "FIXED",
                    second: "TEXT",
                    ..
                }
            ),
            "got {err:?}"
        );
    }

    #[test]
    fn arrays_mismatched_lengths_error() {
        let columns = vec![
            vec![ParamValue::Fixed(1), ParamValue::Fixed(2)],
            vec![ParamValue::Fixed(3)],
        ];
        let err = to_json_arrays(&columns).unwrap_err();
        assert!(
            matches!(
                err,
                BindingError::MismatchedColumnLengths {
                    index: 1,
                    expected: 2,
                    actual: 1,
                    ..
                }
            ),
            "got {err:?}"
        );
    }

    #[test]
    fn arrays_report_a_ragged_batch_before_encoding_any_cell() {
        // The first column holds a cell that cannot be encoded; the length
        // check must win, and name the bind variable as numbered on the wire.
        let columns = vec![
            vec![ParamValue::Fixed(i128::MAX), ParamValue::Fixed(2)],
            vec![ParamValue::Fixed(3)],
        ];
        let err = to_json_arrays(&columns).unwrap_err();
        assert_eq!(err.to_string(), "bind variable 2 has 1 values, expected 2");
    }

    #[test]
    fn arrays_leading_null_does_not_fix_type_to_any() {
        let columns = vec![vec![
            ParamValue::Null,
            ParamValue::Fixed(7),
            ParamValue::Null,
        ]];
        let v = parse(&to_json_arrays(&columns).expect("encode arrays"));
        assert_eq!(v["1"]["type"], "FIXED");
        assert_eq!(v["1"]["value"], serde_json::json!([null, "7", null]));
    }

    #[test]
    fn empty_params_and_columns_emit_empty_object() {
        assert_eq!(to_json_single(&[]).unwrap(), "{}");
        assert_eq!(to_json_arrays(&[]).unwrap(), "{}");
    }

    #[test]
    fn arrays_all_zero_length_columns_are_allowed() {
        let columns = vec![Vec::new(), Vec::new()];
        let v = parse(&to_json_arrays(&columns).expect("encode arrays"));
        assert_eq!(v["1"]["type"], "ANY");
        assert_eq!(v["1"]["value"], serde_json::json!([]));
        assert_eq!(v["2"]["type"], "ANY");
        assert_eq!(v["2"]["value"], serde_json::json!([]));
    }

    #[test]
    fn serialized_envelope_is_exact() {
        assert_eq!(
            to_json_single(&[ParamValue::Fixed(1), ParamValue::Null]).unwrap(),
            r#"{"1":{"type":"FIXED","value":"1"},"2":{"type":"ANY","value":null}}"#
        );
        assert_eq!(
            to_json_arrays(&[
                vec![ParamValue::Text("a".to_string()), ParamValue::Null],
                vec![ParamValue::Null, ParamValue::Null],
            ])
            .unwrap(),
            r#"{"1":{"type":"TEXT","value":["a",null]},"2":{"type":"ANY","value":[null,null]}}"#
        );
    }

    #[test]
    fn keys_are_one_indexed() {
        let json =
            to_json_single(&[ParamValue::Fixed(10), ParamValue::Text("x".to_string())]).unwrap();
        let v = parse(&json);
        assert_eq!(v["1"]["value"], "10");
        assert_eq!(v["2"]["value"], "x");
        assert!(v.get("0").is_none(), "keys must start at 1, not 0");
    }
}
