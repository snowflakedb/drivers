use std::borrow::Cow;

use arrow::array::GenericByteArray;
use arrow::datatypes::Utf8Type;
use chrono::{Datelike, NaiveDate, NaiveDateTime, NaiveTime, Timelike};
use odbc_sys as sql;
use snafu::{OptionExt, ResultExt};

use crate::api::CDataType;
use crate::api::ParameterBinding;
use crate::conversion::binary::hex_encode_lowercase;
use crate::conversion::error::BindingError;
use crate::conversion::error::{
    InvalidValueSnafu, NumericLiteralParsingSnafu, NumericValueOutOfRangeSnafu, ReadArrowError,
    RustParsingSnafu, UnsupportedCDataTypeSnafu, UnsupportedOdbcTypeSnafu, WriteOdbcError,
};
use crate::conversion::interval::format_interval;
use crate::conversion::param_binding::{
    buffer_data_len, format_numeric_value, read_char_str, read_numeric_struct, read_unaligned,
    read_wchar_str,
};
use crate::conversion::parsers::numeric_literal_parser::{Sign, parse_numeric_literal};
use crate::conversion::traits::Binding;
use crate::conversion::traits::{ReadODBC, SnowflakeLogicalType, WriteWire};
use crate::conversion::warning::{Warning, Warnings};
use crate::conversion::{ReadArrowType, SnowflakeType, WriteODBCType};

pub(crate) struct SnowflakeVarchar {
    pub len: u32,
    pub semi_structured_type_name: Option<&'static str>,
    pub map_to_long_varchar: Option<u32>,
    pub wide: bool,
}

impl SnowflakeVarchar {
    pub(crate) fn type_name(&self) -> &'static str {
        self.semi_structured_type_name.unwrap_or("VARCHAR")
    }
}

impl SnowflakeType for SnowflakeVarchar {
    type Representation<'a> = Cow<'a, str>;
}

impl ReadArrowType<GenericByteArray<Utf8Type>> for SnowflakeVarchar {
    fn read_arrow_type<'a>(
        &self,
        array: &'a GenericByteArray<Utf8Type>,
        row_idx: usize,
    ) -> Result<Self::Representation<'a>, ReadArrowError> {
        // The `Utf8` → `&str` decode lives in the front-end-agnostic `sf_types`
        // crate so ODBC, the Node.js bridge, and Python share one reader; `?`
        // translates its error into this crate's `ReadArrowError` via the `From`
        // impl in `error.rs`. Only the ODBC-specific pieces stay here: the
        // string/numeric/date/interval bind coercions in `write_odbc_type` and
        // the `Cow` the rest of the conversion machinery expects.
        let v = sf_types::ReadArrowType::read_arrow_type(&sf_types::SnowflakeText, array, row_idx)?;
        Ok(Cow::Borrowed(v))
    }
}

macro_rules! parse_i_number {
    ($value:expr, $type:ty) => {{
        let value = parse_numeric_literal($value).context(NumericLiteralParsingSnafu {})?;
        let normalized_value = value.normalize().context(NumericLiteralParsingSnafu {})?;
        let whole_part = normalized_value.whole_part_with_sign();
        let value = whole_part.parse::<$type>().map_err(|_| {
            RustParsingSnafu {
                reason: format!(
                    "Failed to parse whole part of numeric literal: {}",
                    whole_part
                ),
            }
            .build()
        })?;
        let warnings: Warnings = if normalized_value.has_fractional_part() {
            vec![Warning::NumericValueTruncated]
        } else {
            vec![]
        };
        (value, warnings)
    }};
}

macro_rules! parse_u_number {
    ($value:expr, $type:ty) => {{
        let value = parse_numeric_literal($value).context(NumericLiteralParsingSnafu {})?;
        let normalized_value = value.normalize().context(NumericLiteralParsingSnafu {})?;
        let whole_part = normalized_value.whole_part_with_sign();
        let value = whole_part.parse::<$type>().map_err(|_| {
            RustParsingSnafu {
                reason: format!(
                    "Failed to parse whole part of numeric literal: {}",
                    whole_part
                ),
            }
            .build()
        })?;
        let warnings: Warnings = if normalized_value.has_fractional_part() {
            vec![Warning::NumericValueTruncated]
        } else {
            vec![]
        };
        (value, warnings)
    }};
}

macro_rules! write_i_number {
    ($value:expr, $type:ty, $binding:expr) => {{
        let (value, warnings) = parse_i_number!($value, $type);
        $binding.write_fixed(value);
        Ok(warnings)
    }};
}

macro_rules! write_u_number {
    ($value:expr, $type:ty, $binding:expr) => {{
        let (value, warnings) = parse_u_number!($value, $type);
        $binding.write_fixed(value);
        Ok(warnings)
    }};
}

macro_rules! parse_float {
    ($value:expr, $type:ty) => {{
        if $value.trim().to_lowercase() == "nan" {
            <$type>::NAN
        } else if $value.trim().to_lowercase() == "inf" {
            <$type>::INFINITY
        } else if $value.trim().to_lowercase() == "-inf" {
            <$type>::NEG_INFINITY
        } else {
            let value = parse_numeric_literal($value).context(NumericLiteralParsingSnafu {})?;
            let normalized_value = value.normalize().context(NumericLiteralParsingSnafu {})?;
            let float_value_str = normalized_value.float_with_sign();
            let float_value = float_value_str.parse::<$type>().map_err(|e| {
                RustParsingSnafu {
                    reason: e.to_string(),
                }
                .build()
            })?;
            if float_value.is_infinite() {
                return NumericValueOutOfRangeSnafu {
                    reason: format!("Overflow float value({:?}): nan or inf", float_value_str),
                }
                .fail();
            }
            float_value
        }
    }};
}

macro_rules! write_float {
    ($value:expr, $type:ty, $binding:expr) => {{
        let value = parse_float!($value, $type);
        $binding.write_fixed(value);
        Ok(vec![])
    }};
}

/// Validates that a date string is in strict YYYY-MM-DD format.
/// Returns false for formats like "24-01-15" (2-digit year) or "2024-1-5" (single-digit month/day).
fn is_valid_date_format(s: &str) -> bool {
    // Must be exactly 10 characters: YYYY-MM-DD
    if s.len() != 10 {
        return false;
    }
    let bytes = s.as_bytes();
    // Check format: DDDD-DD-DD where D is digit
    bytes[0].is_ascii_digit()
        && bytes[1].is_ascii_digit()
        && bytes[2].is_ascii_digit()
        && bytes[3].is_ascii_digit()
        && bytes[4] == b'-'
        && bytes[5].is_ascii_digit()
        && bytes[6].is_ascii_digit()
        && bytes[7] == b'-'
        && bytes[8].is_ascii_digit()
        && bytes[9].is_ascii_digit()
}

/// Validates that a time string is in strict HH:MM:SS format.
/// Returns false for formats like "9:5:3" (single-digit components).
fn is_valid_time_format(s: &str) -> bool {
    // Must be exactly 8 characters: HH:MM:SS
    if s.len() != 8 {
        return false;
    }
    let bytes = s.as_bytes();
    // Check format: DD:DD:DD where D is digit
    bytes[0].is_ascii_digit()
        && bytes[1].is_ascii_digit()
        && bytes[2] == b':'
        && bytes[3].is_ascii_digit()
        && bytes[4].is_ascii_digit()
        && bytes[5] == b':'
        && bytes[6].is_ascii_digit()
        && bytes[7].is_ascii_digit()
}

impl WriteODBCType for SnowflakeVarchar {
    fn sql_type(&self) -> sql::SqlDataType {
        if self
            .map_to_long_varchar
            .is_some_and(|threshold| self.len > threshold)
        {
            sql::SqlDataType::EXT_LONG_VARCHAR
        } else {
            sql::SqlDataType::VARCHAR
        }
    }

    fn column_size(&self) -> sql::ULen {
        self.len as sql::ULen
    }

    fn decimal_digits(&self) -> sql::SmallInt {
        0
    }

    fn write_odbc_type(
        &self,
        snowflake_value: Self::Representation<'_>,
        binding: &Binding,
        get_data_offset: &mut Option<usize>,
    ) -> Result<Warnings, WriteOdbcError> {
        if self.semi_structured_type_name.is_some() {
            match binding.target_type {
                CDataType::Char | CDataType::WChar | CDataType::Binary => {}
                _ => {
                    return UnsupportedOdbcTypeSnafu {
                        target_type: binding.target_type,
                    }
                    .fail();
                }
            }
        }
        let snowflake_value: &str = &snowflake_value;
        match binding.target_type {
            CDataType::Char => Ok(binding.write_char_string(snowflake_value, get_data_offset)),
            CDataType::WChar => Ok(binding.write_wchar_string(snowflake_value, get_data_offset)),
            CDataType::SBigInt => write_i_number!(snowflake_value, i64, binding),
            CDataType::UBigInt => write_u_number!(snowflake_value, u64, binding),
            CDataType::Long | CDataType::SLong => write_i_number!(snowflake_value, i32, binding),
            CDataType::ULong => write_u_number!(snowflake_value, u32, binding),
            CDataType::Short | CDataType::SShort => write_i_number!(snowflake_value, i16, binding),
            CDataType::UShort => write_u_number!(snowflake_value, u16, binding),
            CDataType::TinyInt | CDataType::STinyInt => {
                write_i_number!(snowflake_value, i8, binding)
            }
            CDataType::UTinyInt => write_u_number!(snowflake_value, u8, binding),
            CDataType::Double => write_float!(snowflake_value, f64, binding),
            CDataType::Float => write_float!(snowflake_value, f32, binding),
            CDataType::Bit => {
                let (value, warnings) = parse_u_number!(snowflake_value, u8);
                match value {
                    0 | 1 => {
                        binding.write_fixed(value);
                        Ok(warnings)
                    }
                    _ => NumericValueOutOfRangeSnafu {
                        reason: "Trying to convert non-binary integer to BIT".to_string(),
                    }
                    .fail(),
                }
            }
            CDataType::Date | CDataType::TypeDate => {
                // Strict format validation: YYYY-MM-DD (exactly 10 chars)
                let value = snowflake_value.trim();
                if !is_valid_date_format(value) {
                    return InvalidValueSnafu {
                        reason: "Date must be in YYYY-MM-DD format".to_string(),
                    }
                    .fail();
                }
                let date = NaiveDate::parse_from_str(value, "%Y-%m-%d").map_err(|e| {
                    InvalidValueSnafu {
                        reason: e.to_string(),
                    }
                    .build()
                })?;
                let date = sql::Date {
                    year: Datelike::year(&date) as i16,
                    month: Datelike::month(&date) as u16,
                    day: Datelike::day(&date) as u16,
                };
                binding.write_fixed(date);
                Ok(vec![])
            }
            CDataType::Time | CDataType::TypeTime => {
                // Strict format validation: HH:MM:SS (exactly 8 chars)
                let value = snowflake_value.trim();
                if !is_valid_time_format(value) {
                    return InvalidValueSnafu {
                        reason: "Time must be in HH:MM:SS format".to_string(),
                    }
                    .fail();
                }
                let time = NaiveTime::parse_from_str(value, "%H:%M:%S").map_err(|e| {
                    InvalidValueSnafu {
                        reason: e.to_string(),
                    }
                    .build()
                })?;
                let time = sql::Time {
                    hour: Timelike::hour(&time) as u16,
                    minute: Timelike::minute(&time) as u16,
                    second: Timelike::second(&time) as u16,
                };
                binding.write_fixed(time);
                Ok(vec![])
            }
            CDataType::TimeStamp | CDataType::TypeTimestamp => {
                // Try parsing as full timestamp first, then as date-only with midnight default,
                // then as time-only with today's date
                let value = snowflake_value.trim();
                let timestamp = if let Ok(ts) =
                    NaiveDateTime::parse_from_str(value, "%Y-%m-%d %H:%M:%S")
                {
                    ts
                } else if is_valid_date_format(value) {
                    // Date-only string: default time to midnight
                    let date = NaiveDate::parse_from_str(value, "%Y-%m-%d").map_err(|e| {
                        InvalidValueSnafu {
                            reason: e.to_string(),
                        }
                        .build()
                    })?;
                    date.and_hms_opt(0, 0, 0)
                        .with_context(|| InvalidValueSnafu {
                            reason: "Failed to create midnight timestamp".to_string(),
                        })?
                } else if is_valid_time_format(value) {
                    // Time-only string: default date to today
                    let time = NaiveTime::parse_from_str(value, "%H:%M:%S").map_err(|e| {
                        InvalidValueSnafu {
                            reason: e.to_string(),
                        }
                        .build()
                    })?;
                    let today = chrono::Local::now().date_naive();
                    today.and_time(time)
                } else {
                    return InvalidValueSnafu {
                        reason: "Timestamp must be in YYYY-MM-DD HH:MM:SS, YYYY-MM-DD, or HH:MM:SS format".to_string(),
                    }.fail();
                };
                let timestamp = sql::Timestamp {
                    year: Datelike::year(&timestamp) as i16,
                    month: Datelike::month(&timestamp) as u16,
                    day: Datelike::day(&timestamp) as u16,
                    hour: Timelike::hour(&timestamp) as u16,
                    minute: Timelike::minute(&timestamp) as u16,
                    second: Timelike::second(&timestamp) as u16,
                    fraction: 0,
                };
                binding.write_fixed(timestamp);
                Ok(vec![])
            }
            CDataType::Numeric => {
                let value = parse_numeric_literal(snowflake_value)
                    .context(NumericLiteralParsingSnafu {})?;
                let normalized_value = value.normalize().context(NumericLiteralParsingSnafu {})?;
                let target_precision = binding.precision.filter(|&p| p != 0).unwrap_or(38);
                let precision = u8::try_from(target_precision).ok().with_context(|| {
                    NumericValueOutOfRangeSnafu {
                        reason: format!(
                            "SQL_DESC_PRECISION {target_precision} is out of range for SQL_C_NUMERIC"
                        ),
                    }
                })?;
                let target_scale = binding.scale.unwrap_or(0);
                let scale = i8::try_from(target_scale).ok();
                let (scale, (value, truncated)) = scale
                    .and_then(|scale| Some((scale, normalized_value.unscaled_magnitude(scale)?)))
                    .with_context(|| NumericValueOutOfRangeSnafu {
                        reason: format!(
                            "Value out of range for SQL_C_NUMERIC with scale {target_scale}"
                        ),
                    })?;
                let warnings: Warnings = if truncated {
                    vec![Warning::NumericValueTruncated]
                } else {
                    vec![]
                };
                let sign = if normalized_value.sign == Sign::Positive {
                    1
                } else {
                    0
                };
                let numeric = sql::Numeric {
                    precision,
                    scale,
                    sign,
                    val: value.to_le_bytes(),
                };
                binding.write_fixed(numeric);
                Ok(warnings)
            }
            CDataType::Binary => {
                Ok(binding.write_binary(snowflake_value.as_bytes(), get_data_offset))
            }
            // SQL_C_INTERVAL_* fetch (per ODBC Appendix D, "Character to
            // Interval"). Snowflake VARCHAR holds the interval literal
            // text; the parser is target-aware so the input shape must
            // match the qualifier (truncation of trailing fields is
            // surfaced as 01S07 in the helper).
            CDataType::IntervalYear
            | CDataType::IntervalMonth
            | CDataType::IntervalDay
            | CDataType::IntervalHour
            | CDataType::IntervalMinute
            | CDataType::IntervalSecond
            | CDataType::IntervalYearToMonth
            | CDataType::IntervalDayToHour
            | CDataType::IntervalDayToMinute
            | CDataType::IntervalDayToSecond
            | CDataType::IntervalHourToMinute
            | CDataType::IntervalHourToSecond
            | CDataType::IntervalMinuteToSecond => {
                crate::conversion::interval_str::varchar_to_interval(
                    snowflake_value,
                    binding.target_type,
                    binding,
                )
            }
            _ => UnsupportedOdbcTypeSnafu {
                target_type: binding.target_type,
            }
            .fail(),
        }
    }
}

enum VarcharCSource {
    Char,
    WChar,
    SLong,
    SShort,
    SBigInt,
    ULong,
    UShort,
    UBigInt,
    STinyInt,
    UTinyInt,
    Double,
    Float,
    Bit,
    Timestamp,
    Date,
    Time,
    Numeric,
    Binary,
    Interval,
    Guid,
}

fn varchar_c_source(c_type: CDataType) -> Option<VarcharCSource> {
    match c_type {
        CDataType::Char => Some(VarcharCSource::Char),
        CDataType::WChar => Some(VarcharCSource::WChar),
        CDataType::Long | CDataType::SLong => Some(VarcharCSource::SLong),
        CDataType::Short | CDataType::SShort => Some(VarcharCSource::SShort),
        CDataType::SBigInt => Some(VarcharCSource::SBigInt),
        CDataType::ULong => Some(VarcharCSource::ULong),
        CDataType::UShort => Some(VarcharCSource::UShort),
        CDataType::UBigInt => Some(VarcharCSource::UBigInt),
        CDataType::TinyInt | CDataType::STinyInt => Some(VarcharCSource::STinyInt),
        CDataType::UTinyInt => Some(VarcharCSource::UTinyInt),
        CDataType::Double => Some(VarcharCSource::Double),
        CDataType::Float => Some(VarcharCSource::Float),
        CDataType::Bit => Some(VarcharCSource::Bit),
        CDataType::TypeTimestamp | CDataType::TimeStamp => Some(VarcharCSource::Timestamp),
        CDataType::TypeDate | CDataType::Date => Some(VarcharCSource::Date),
        CDataType::TypeTime | CDataType::Time => Some(VarcharCSource::Time),
        CDataType::Numeric => Some(VarcharCSource::Numeric),
        CDataType::Binary => Some(VarcharCSource::Binary),
        CDataType::IntervalYear
        | CDataType::IntervalMonth
        | CDataType::IntervalDay
        | CDataType::IntervalHour
        | CDataType::IntervalMinute
        | CDataType::IntervalSecond
        | CDataType::IntervalYearToMonth
        | CDataType::IntervalDayToHour
        | CDataType::IntervalDayToMinute
        | CDataType::IntervalDayToSecond
        | CDataType::IntervalHourToMinute
        | CDataType::IntervalHourToSecond
        | CDataType::IntervalMinuteToSecond => Some(VarcharCSource::Interval),
        CDataType::Guid => Some(VarcharCSource::Guid),
        _ => None,
    }
}

impl ReadODBC for SnowflakeVarchar {
    fn accepts_c_type(&self, c_type: CDataType) -> bool {
        varchar_c_source(c_type).is_some()
    }

    fn read_odbc<'a>(
        &self,
        binding: &'a ParameterBinding,
    ) -> Result<Self::Representation<'a>, BindingError> {
        let s = match varchar_c_source(binding.value_type) {
            None => {
                return UnsupportedCDataTypeSnafu {
                    c_type: binding.value_type,
                }
                .fail();
            }
            Some(VarcharCSource::Char) => read_char_str(binding)?,
            Some(VarcharCSource::WChar) => read_wchar_str(binding)?,
            Some(VarcharCSource::SLong) => read_unaligned::<i32>(binding).to_string(),
            Some(VarcharCSource::SShort) => read_unaligned::<i16>(binding).to_string(),
            Some(VarcharCSource::SBigInt) => read_unaligned::<i64>(binding).to_string(),
            Some(VarcharCSource::ULong) => read_unaligned::<u32>(binding).to_string(),
            Some(VarcharCSource::UShort) => read_unaligned::<u16>(binding).to_string(),
            Some(VarcharCSource::UBigInt) => read_unaligned::<u64>(binding).to_string(),
            Some(VarcharCSource::STinyInt) => read_unaligned::<i8>(binding).to_string(),
            Some(VarcharCSource::UTinyInt) => read_unaligned::<u8>(binding).to_string(),
            Some(VarcharCSource::Double) => {
                let v = read_unaligned::<f64>(binding);
                if v == 0.0 {
                    0.0_f64.to_string()
                } else {
                    v.to_string()
                }
            }
            Some(VarcharCSource::Float) => {
                let v = read_unaligned::<f32>(binding);
                if v == 0.0 {
                    0.0_f32.to_string()
                } else {
                    v.to_string()
                }
            }
            Some(VarcharCSource::Bit) => {
                if read_unaligned::<u8>(binding) != 0 {
                    "1".to_string()
                } else {
                    "0".to_string()
                }
            }
            Some(VarcharCSource::Timestamp) => {
                let ts = read_unaligned::<sql::Timestamp>(binding);
                if ts.fraction == 0 {
                    format!(
                        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
                        ts.year, ts.month, ts.day, ts.hour, ts.minute, ts.second
                    )
                } else {
                    format!(
                        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}.{:09}",
                        ts.year, ts.month, ts.day, ts.hour, ts.minute, ts.second, ts.fraction
                    )
                }
            }
            Some(VarcharCSource::Date) => {
                let d = read_unaligned::<sql::Date>(binding);
                format!("{:04}-{:02}-{:02}", d.year, d.month, d.day)
            }
            Some(VarcharCSource::Time) => {
                let t = read_unaligned::<sql::Time>(binding);
                format!("{:02}:{:02}:{:02}", t.hour, t.minute, t.second)
            }
            Some(VarcharCSource::Numeric) => {
                let (mantissa, scale) = read_numeric_struct(binding)?;
                format_numeric_value(mantissa, scale)
            }
            Some(VarcharCSource::Binary) => {
                let len = buffer_data_len(binding);
                let bytes = unsafe {
                    std::slice::from_raw_parts(binding.parameter_value_ptr as *const u8, len)
                };
                hex_encode_lowercase(bytes)
            }
            Some(VarcharCSource::Interval) => format_interval(binding),
            Some(VarcharCSource::Guid) => {
                let g = read_unaligned::<sql::Guid>(binding);
                format!(
                    "{:08X}-{:04X}-{:04X}-{:02X}{:02X}-{:02X}{:02X}{:02X}{:02X}{:02X}{:02X}",
                    g.d1,
                    g.d2,
                    g.d3,
                    g.d4[0],
                    g.d4[1],
                    g.d4[2],
                    g.d4[3],
                    g.d4[4],
                    g.d4[5],
                    g.d4[6],
                    g.d4[7],
                )
            }
        };
        Ok(Cow::Owned(s))
    }
}

impl WriteWire for SnowflakeVarchar {
    fn write_wire(&self, value: Self::Representation<'_>) -> Result<String, BindingError> {
        Ok(value.into_owned())
    }

    fn sf_type(&self) -> SnowflakeLogicalType {
        SnowflakeLogicalType::Text
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::conversion::test_utils::helpers::binding_for_value;

    fn fetch_numeric(
        text: &str,
        precision: Option<i16>,
        scale: Option<i16>,
    ) -> Result<(i128, i8, u8, usize), WriteOdbcError> {
        let varchar = SnowflakeVarchar {
            len: 100,
            semi_structured_type_name: None,
            map_to_long_varchar: None,
            wide: false,
        };
        let mut value = sql::Numeric {
            precision: 0,
            scale: 0,
            sign: 0,
            val: [0; 16],
        };
        let mut str_len: sql::Len = 0;
        let mut binding = binding_for_value(CDataType::Numeric, &mut value, &mut str_len);
        binding.precision = precision;
        binding.scale = scale;
        let warnings = varchar.write_odbc_type(text.into(), &binding, &mut None)?;
        let magnitude = i128::from_le_bytes(value.val);
        let signed = if value.sign == 1 {
            magnitude
        } else {
            -magnitude
        };
        Ok((signed, value.scale, value.precision, warnings.len()))
    }

    #[test]
    fn text_to_numeric_uses_descriptor_precision_and_scale() {
        assert_eq!(fetch_numeric("12.34", None, None).unwrap(), (12, 0, 38, 1));
        assert_eq!(
            fetch_numeric("12.34", Some(0), Some(0)).unwrap(),
            (12, 0, 38, 1)
        );
        assert_eq!(
            fetch_numeric("12.34", Some(10), Some(2)).unwrap(),
            (1234, 2, 10, 0)
        );
        assert_eq!(
            fetch_numeric("-1234", Some(10), Some(2)).unwrap(),
            (-123400, 2, 10, 0)
        );
        assert_eq!(
            fetch_numeric("1.239", Some(10), Some(2)).unwrap(),
            (123, 2, 10, 1)
        );
        assert_eq!(
            fetch_numeric("1200", Some(10), Some(-2)).unwrap(),
            (12, -2, 10, 0)
        );
    }

    #[test]
    fn text_to_numeric_rejects_precision_that_does_not_fit() {
        for precision in [256, 300, i16::MAX, -1] {
            assert!(
                matches!(
                    fetch_numeric("12.34", Some(precision), Some(2)),
                    Err(WriteOdbcError::NumericValueOutOfRange { .. })
                ),
                "precision {precision}"
            );
        }
        assert_eq!(
            fetch_numeric("12.34", Some(255), Some(2)).unwrap(),
            (1234, 2, 255, 0)
        );
    }

    #[test]
    fn text_to_numeric_rejects_scale_that_does_not_fit() {
        for (text, scale) in [("1e210", -200), ("0", 128), ("5", 38), ("5", i16::MAX)] {
            assert!(
                matches!(
                    fetch_numeric(text, None, Some(scale)),
                    Err(WriteOdbcError::NumericValueOutOfRange { .. })
                ),
                "{text} with scale {scale}"
            );
        }
    }
}
