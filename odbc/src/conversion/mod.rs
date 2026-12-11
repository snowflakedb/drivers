// mod readers;
pub mod error;
pub(crate) mod param_binding;
mod parsers;
mod traits;
pub mod warning;

mod batch;
mod binary;
#[cfg(test)]
mod binary_tests;
mod boolean;
#[cfg(test)]
mod boolean_tests;
#[cfg(test)]
mod converter_tests;
mod date;
mod decfloat;
#[cfg(test)]
mod decfloat_tests;
mod default_c_type;
pub(crate) use default_c_type::resolve_default_c_type;
#[cfg(test)]
mod getdata_probe_tests;
mod int_fmt;
mod interval;
mod interval_result;
#[cfg(test)]
mod interval_result_tests;
mod interval_str;
#[cfg(test)]
mod interval_str_tests;
#[cfg(test)]
mod interval_tests;
mod nullable;
mod number;
#[cfg(test)]
mod number_tests;
mod numeric_helpers;
mod real;
#[cfg(test)]
mod real_tests;
#[cfg(test)]
mod semi_structured_tests;
#[cfg(test)]
mod test_utils;
mod time;
#[cfg(test)]
mod time_tests;
pub(crate) mod timestamp;
#[cfg(test)]
mod timestamp_tests;
mod varchar;
mod vector;
#[cfg(test)]
mod vector_tests;

use arrow::array::{Array, PrimitiveArray};
use arrow::datatypes::{
    DataType, Date32Type, Decimal128Type, Field, Float64Type, Int8Type, Int16Type, Int32Type,
    Int64Type,
};
use snafu::ResultExt;
pub use traits::{
    Binding, BindingStrides, LengthOrNull, ReadArrowType, SnowflakeType, WriteODBCType,
};

pub use error::{
    ArrowArrayDowncastSnafu, ConversionError, FieldMetadataParsingSnafu, MissingFieldMetadataSnafu,
};
pub use number::{NumericSettings, SF_DEFAULT_VARCHAR_MAX_LEN, TzOffsetFormatCache};

use crate::api::CDataType;
#[cfg(not(windows))]
use crate::api::encoding::is_ascii_locale;
use crate::api::{SQL_SF_OBJECT, SQL_SF_TIMESTAMP_LTZ, SQL_SF_TIMESTAMP_NTZ, SQL_SF_TIMESTAMP_TZ};
use crate::conversion::error::{
    IncompatibleFieldMetadataSnafu, ReadArrowValueSnafu, UnsupportedArrowDataTypeSnafu,
    WriteOdbcValueSnafu,
};
use crate::conversion::warning::Warnings;

/// Maximum bytes per character for the narrow (ANSI) ODBC API, matching old
/// driver behavior:
/// - Windows: 1 (Windows-1252 single-byte)
/// - Unix: 4 (UTF-8 worst-case)
fn narrow_char_byte_width() -> odbc_sys::Len {
    #[cfg(windows)]
    {
        1
    }
    #[cfg(not(windows))]
    {
        if is_ascii_locale() { 1 } else { 4 }
    }
}

/// Catalog TEXT `BUFFER_LENGTH` / `CHAR_OCTET_LENGTH` and the catalog
/// wide-character `SQL_DESC_OCTET_LENGTH` use this rather than
/// `narrow_char_byte_width()`.
pub(crate) const CATALOG_TEXT_MAX_BYTES_PER_CHAR: i32 = 4;

/// Catalog schemas set this key on an unsigned SMALLINT column. Query result
/// fields do not carry it.
pub(crate) const CATALOG_UNSIGNED_METADATA_KEY: &str = "sfOdbcUnsigned";

/// Per-column converter from Arrow values to ODBC buffers.
///
/// `'static` so it can be cached per column per `RecordBatch`. Two entry
/// points: `convert_arrow_value` for single-cell `SQLGetData`, and
/// `convert_arrow_range` for `SQLFetch` segments (overridden to amortise the
/// Arrow downcast across the whole segment).
///
/// This is the type-erased handle stored in the per-batch cache as
/// `Box<dyn ColumnConverter>`. The single concrete implementation is
/// `Converter<ArrowArrayType, T>`, monomorphised once per Arrow/Snowflake
/// type pair.
pub trait ColumnConverter {
    fn convert_arrow_value(
        &self,
        array: &dyn Array,
        row_idx: usize,
        binding: &Binding,
        get_data_offset: &mut Option<usize>,
    ) -> Result<Warnings, ConversionError>;

    /// Convert each row in `arrow_row_range` into `outputs[i]`, skipping
    /// rows that already hold `Err` (preserving row-major "first error
    /// aborts the row" semantics). The per-row `Binding` is materialised
    /// inline via `BindingStrides::for_row`. Default impl is per-cell via
    /// [`per_cell_convert_range`]; `Converter<A, T>` overrides it to
    /// downcast once per segment.
    fn convert_arrow_range(
        &self,
        array: &dyn Array,
        arrow_row_range: std::ops::Range<usize>,
        base_binding: &Binding,
        out_row_start: usize,
        strides: BindingStrides,
        outputs: &mut [Result<Warnings, ConversionError>],
    ) {
        per_cell_convert_range(
            self,
            array,
            arrow_row_range,
            base_binding,
            out_row_start,
            strides,
            outputs,
        );
    }
}

/// Shared per-row loop used by both the default `convert_arrow_range`
/// impl and the downcast-failure fallback in `Converter`. Extracted so
/// the row-skip / first-error semantics live in exactly one place.
fn per_cell_convert_range(
    converter: &(impl ColumnConverter + ?Sized),
    array: &dyn Array,
    arrow_row_range: std::ops::Range<usize>,
    base_binding: &Binding,
    out_row_start: usize,
    strides: BindingStrides,
    outputs: &mut [Result<Warnings, ConversionError>],
) {
    for (i, batch_idx) in arrow_row_range.enumerate() {
        if outputs[i].is_err() {
            continue;
        }
        let binding = match strides.for_row(base_binding, out_row_start + i) {
            Ok(b) => b,
            Err(e) => {
                outputs[i] = Err(e);
                continue;
            }
        };
        match converter.convert_arrow_value(array, batch_idx, &binding, &mut None) {
            Ok(w) => {
                // Warnings are rare; gating the `outputs[i]` index + extend on the
                // empty-warning check is worth ~3% on NUMBER fetches. Kept as a
                // nested `if` (not a `&& let` chain) per review preference — the
                // clippy collapse suggestion would reintroduce the let-chain.
                #[allow(clippy::collapsible_if)]
                if !w.is_empty() {
                    if let Ok(existing) = &mut outputs[i] {
                        existing.extend(w);
                    }
                }
            }
            Err(e) => {
                outputs[i] = Err(e);
            }
        }
    }
}

/// Concrete column converter, parameterised over a single Arrow array type
/// `ArrowArrayType` and a single Snowflake logical type `T`. Each
/// `(ArrowArrayType, T)` pair monomorphises into a distinct concrete type;
/// the per-batch cache stores them as `Box<dyn ColumnConverter>`.
struct Converter<ArrowArrayType, T> {
    snowflake_type: T,
    // `fn() -> ArrowArrayType` so the marker imposes no auto-trait bounds.
    _phantom: std::marker::PhantomData<fn() -> ArrowArrayType>,
}

impl<
    ArrowArrayType: Array + 'static,
    T: SnowflakeType + WriteODBCType + ReadArrowType<ArrowArrayType>,
> ColumnConverter for Converter<ArrowArrayType, T>
{
    fn convert_arrow_value(
        &self,
        array: &dyn Array,
        row_idx: usize,
        binding: &Binding,
        get_data_offset: &mut Option<usize>,
    ) -> Result<Warnings, ConversionError> {
        let arrow_array = array.as_any().downcast_ref::<ArrowArrayType>().ok_or(
            ArrowArrayDowncastSnafu {
                expected_type: std::any::type_name::<ArrowArrayType>().to_string(),
            }
            .build(),
        )?;
        let value = self
            .snowflake_type
            .read_arrow_type(arrow_array, row_idx)
            .context(ReadArrowValueSnafu)?;
        self.snowflake_type.validate_value(&value)?;
        self.snowflake_type
            .write_odbc_type(value, binding, get_data_offset)
            .context(WriteOdbcValueSnafu)
    }

    /// Downcasts `array` once for the whole segment, then iterates rows
    /// through statically-dispatched `read_arrow_type`/`write_odbc_type`
    /// — no per-cell vtable, closure, or `Any` cost. Falls back to the
    /// per-cell default impl on downcast failure so each row reports the
    /// original error.
    fn convert_arrow_range(
        &self,
        array: &dyn Array,
        arrow_row_range: std::ops::Range<usize>,
        base_binding: &Binding,
        out_row_start: usize,
        strides: BindingStrides,
        outputs: &mut [Result<Warnings, ConversionError>],
    ) {
        let Some(arrow_array) = array.as_any().downcast_ref::<ArrowArrayType>() else {
            per_cell_convert_range(
                self,
                array,
                arrow_row_range,
                base_binding,
                out_row_start,
                strides,
                outputs,
            );
            return;
        };

        // Incremental striding: materialize the first row's binding once
        // (handling `bind_offset` and the pathological stride-overflow case),
        // then advance the pointers by a constant per-row stride each cell via
        // `Binding::stepped`, instead of recomputing `row_idx * stride` through
        // three overflow-checked `advance_ptr` calls in `for_row` on every
        // cell. If the very first row already overflows we fall back to the
        // per-cell path so overflow is still reported per row, exactly as
        // before.
        let mut binding = match strides.for_row(base_binding, out_row_start) {
            Ok(b) => b,
            Err(_) => {
                per_cell_convert_range(
                    self,
                    array,
                    arrow_row_range,
                    base_binding,
                    out_row_start,
                    strides,
                    outputs,
                );
                return;
            }
        };
        let (value_stride, indicator_stride) =
            strides.row_step(base_binding.target_type, base_binding.buffer_length);

        for (i, batch_idx) in arrow_row_range.enumerate() {
            if i > 0 {
                binding = binding.stepped(value_stride, indicator_stride);
            }
            if outputs[i].is_err() {
                continue;
            }
            let result = self
                .snowflake_type
                .read_arrow_type(arrow_array, batch_idx)
                .context(ReadArrowValueSnafu)
                .and_then(|value| {
                    self.snowflake_type.validate_value(&value)?;
                    self.snowflake_type
                        .write_odbc_type(value, &binding, &mut None)
                        .context(WriteOdbcValueSnafu)
                });
            match result {
                Ok(w) => {
                    // Warnings are rare; gating the `outputs[i]` index + extend on
                    // the empty-warning check is worth ~3% on NUMBER fetches. Kept
                    // as a nested `if` (not a `&& let` chain) per review preference
                    // — the clippy collapse suggestion would reintroduce it.
                    #[allow(clippy::collapsible_if)]
                    if !w.is_empty() {
                        if let Ok(existing) = &mut outputs[i] {
                            existing.extend(w);
                        }
                    }
                }
                Err(e) => {
                    outputs[i] = Err(e);
                }
            }
        }
    }
}

macro_rules! make_converter {
    ($arrow_array_type:ty, $snowflake_type:expr, $nullable:expr) => {{
        if $nullable {
            Ok(Box::new(Converter::<$arrow_array_type, _> {
                snowflake_type: nullable::Nullable {
                    value: $snowflake_type,
                },
                _phantom: std::marker::PhantomData,
            }) as Box<dyn ColumnConverter>)
        } else {
            Ok(Box::new(Converter::<$arrow_array_type, _> {
                snowflake_type: $snowflake_type,
                _phantom: std::marker::PhantomData,
            }) as Box<dyn ColumnConverter>)
        }
    }};
}

macro_rules! make_primitive_data_converter {
    ($arrow_type:ty, $snowflake_type:expr, $nullable:expr) => {{
        make_converter!(
            arrow::array::PrimitiveArray<$arrow_type>,
            $snowflake_type,
            $nullable
        )
    }};
}

/// Wrap a type's generic converter so the hot `SQL_C_CHAR` range path is served
/// by the batched [`batch::convert_char_range`] loop via the supplied
/// [`CharKernel`](batch::CharKernel), with every other target — and the
/// single-cell `SQLGetData` path — delegated to the generic per-cell converter
/// unchanged (see [`batch::CharBatchConverter`]).
///
/// `$kernel` is evaluated **before** the inner converter is built, so it may
/// borrow scalar fields of `$snowflake_type` (e.g. `scale`) that
/// `make_converter!` then moves.
macro_rules! char_batch_converter {
    ($arrow_array_type:ty, $kernel:expr, $snowflake_type:expr, $nullable:expr) => {{
        let kernel = $kernel;
        let inner = make_converter!($arrow_array_type, $snowflake_type, $nullable)?;
        Ok(Box::new(batch::CharBatchConverter {
            inner,
            kernel,
            nullable: $nullable,
        }) as Box<dyn ColumnConverter>)
    }};
}

/// `make_timestamp_converter!` for the two zoneless timestamp families
/// (`TIMESTAMP_NTZ`, `TIMESTAMP_LTZ`), routing both the flat `Int64`-encoded
/// and the struct-encoded (the layout Snowflake actually sends) forms through
/// the batched `SQL_C_CHAR` kernel — see [`timestamp::TimestampCharKernel`]
/// and [`timestamp::TimestampStructCharKernel`]. `TIMESTAMP_TZ` is
/// intentionally not routed here — see the `TimestampTz` arm.
macro_rules! timestamp_char_batch_converter {
    ($snowflake_type:expr, $field:expr, $nullable:expr) => {
        match $field.data_type() {
            DataType::Struct(_) => char_batch_converter!(
                arrow::array::StructArray,
                timestamp::TimestampStructCharKernel,
                $snowflake_type,
                $nullable
            ),
            _ => char_batch_converter!(
                PrimitiveArray<Int64Type>,
                timestamp::TimestampCharKernel {
                    scale: $snowflake_type.scale,
                },
                $snowflake_type,
                $nullable
            ),
        }
    };
}

/// `TIMESTAMP_TZ` counterpart of [`timestamp_char_batch_converter!`], with the
/// branches inverted: it is the **struct-encoded** form that carries the offset
/// column and is the only layout Snowflake sends in practice, so *that* is what
/// the batched `SQL_C_CHAR` kernel reads (see [`timestamp::TimestampTzCharKernel`]).
/// The flat `Int64` branch — which TZ never actually arrives as — keeps the
/// unchanged per-cell converter. The kernel is evaluated before `make_converter!`
/// moves `$snowflake_type`, so it may copy the `scale` and (`Copy`)
/// `tz_offset_format` fields out first.
macro_rules! timestamp_tz_char_batch_converter {
    ($snowflake_type:expr, $field:expr, $nullable:expr) => {
        match $field.data_type() {
            DataType::Struct(_) => char_batch_converter!(
                arrow::array::StructArray,
                timestamp::TimestampTzCharKernel {
                    scale: $snowflake_type.scale,
                    tz_offset_format: $snowflake_type.tz_offset_format,
                },
                $snowflake_type,
                $nullable
            ),
            dt => IncompatibleFieldMetadataSnafu {
                logical_type: "TIMESTAMP_TZ".to_string(),
                data_type: dt.clone(),
            }
            .fail(),
        }
    };
}

fn get_field_metadata(field: &Field, key: &str) -> Result<u32, ConversionError> {
    let metadata = field.metadata().get(key).ok_or(
        MissingFieldMetadataSnafu {
            key: key.to_string(),
            field_name: field.name().to_string(),
        }
        .build(),
    )?;
    let parsed = metadata.parse::<u32>().map_err(|e| {
        FieldMetadataParsingSnafu {
            field_name: field.name().to_string(),
            key: key.to_string(),
            reason: e.to_string(),
        }
        .build()
    })?;
    Ok(parsed)
}

fn timestamp_scale(field: &Field) -> Result<u32, ConversionError> {
    match get_field_metadata(field, "scale") {
        Ok(scale) if scale > 9 => {
            tracing::warn!(
                field_name = field.name().as_str(),
                scale,
                "Timestamp scale exceeds maximum of 9, capping to 9"
            );
            Ok(9)
        }
        Ok(scale) => Ok(scale),
        Err(ConversionError::MissingFieldMetadata { .. }) => {
            tracing::warn!(
                field_name = field.name().as_str(),
                "Missing 'scale' metadata for timestamp field, defaulting to 9"
            );
            Ok(9)
        }
        Err(e) => Err(e),
    }
}

fn text_len_from_field(
    field: &Field,
    numeric_settings: &NumericSettings,
) -> Result<u32, ConversionError> {
    match get_field_metadata(field, "charLength") {
        Ok(len) => Ok(numeric_settings.apply_default_varchar_size(len)),
        Err(ConversionError::MissingFieldMetadata { .. }) => Ok(u32::try_from(
            numeric_settings.effective_default_varchar_size(),
        )
        .unwrap_or(u32::MAX)),
        Err(e) => Err(e),
    }
}

/// Parsed Snowflake type from an Arrow field's metadata.
enum SnowflakeFieldType {
    Varchar(varchar::SnowflakeVarchar),
    Number(number::SnowflakeNumber),
    Date(date::SnowflakeDate),
    Time(time::SnowflakeTime),
    TimestampNtz(timestamp::SnowflakeTimestampNtz),
    TimestampLtz(timestamp::SnowflakeTimestampLtz),
    TimestampTz(timestamp::SnowflakeTimestampTz),
    Boolean(boolean::SnowflakeBoolean),
    Binary(binary::SnowflakeBinary),
    Real(real::SnowflakeReal),
    Decfloat(decfloat::SnowflakeDecfloat),
    Vector(vector::SnowflakeVector),
    IntervalYearMonth(interval_result::IntervalYearMonthReader),
    IntervalDayTime(interval_result::IntervalDayTimeReader),
}

struct SqlIntegerIrd {
    display_size: odbc_sys::Len,
    octet_length: odbc_sys::Len,
    type_name: &'static str,
    local_type_name: &'static str,
}

fn sql_integer_ird(sql_type: number::NumericSqlType, is_unsigned: bool) -> Option<SqlIntegerIrd> {
    match sql_type {
        number::NumericSqlType::SmallInt => Some(SqlIntegerIrd {
            display_size: if is_unsigned { 5 } else { 6 },
            octet_length: 2,
            type_name: "SMALLINT",
            local_type_name: if is_unsigned {
                "USMALLINT"
            } else {
                "SSMALLINT"
            },
        }),
        number::NumericSqlType::Integer => Some(SqlIntegerIrd {
            display_size: 11,
            octet_length: 4,
            type_name: "INTEGER",
            local_type_name: "SINTEGER",
        }),
        number::NumericSqlType::Decimal
        | number::NumericSqlType::BigInt
        | number::NumericSqlType::VarChar => None,
    }
}

fn field_is_catalog_unsigned(field: &Field) -> bool {
    field
        .metadata()
        .get(CATALOG_UNSIGNED_METADATA_KEY)
        .is_some_and(|value| value == "true")
}

fn field_is_catalog_wide_char(field: &Field) -> bool {
    concise_sql_type_override(field)
        .is_some_and(|code| code.0 == WVARCHAR_CONCISE_SQL_TYPE || code.0 == WCHAR_CONCISE_SQL_TYPE)
}

impl SnowflakeFieldType {
    fn from_field(
        field: &Field,
        numeric_settings: &NumericSettings,
    ) -> Result<Self, ConversionError> {
        let logical_type = field
            .metadata()
            .get("logicalType")
            .map(|s| s.as_str())
            .unwrap_or("");
        match logical_type {
            "TEXT" => {
                let len = text_len_from_field(field, numeric_settings)?;
                Ok(Self::Varchar(varchar::SnowflakeVarchar {
                    len,
                    semi_structured_type_name: None,
                    map_to_long_varchar: numeric_settings.map_to_long_varchar,
                    wide: field_is_catalog_wide_char(field),
                }))
            }
            "FIXED" => {
                let scale = get_field_metadata(field, "scale")?;
                let precision = get_field_metadata(field, "precision")?;
                let sql_type = concise_sql_type_override(field)
                    .and_then(number::NumericSqlType::from_concise_sql_type)
                    .unwrap_or_else(|| {
                        number::NumericSqlType::from_scale_and_precision(
                            scale,
                            precision,
                            numeric_settings,
                        )
                    });
                Ok(Self::Number(number::SnowflakeNumber {
                    scale,
                    precision,
                    sql_type,
                    is_unsigned: sql_type == number::NumericSqlType::SmallInt
                        && field_is_catalog_unsigned(field),
                }))
            }
            "DATE" => Ok(Self::Date(date::SnowflakeDate)),
            "TIME" => {
                let scale = get_field_metadata(field, "scale")?;
                Ok(Self::Time(time::SnowflakeTime { scale }))
            }
            "TIMESTAMP_NTZ" => Ok(Self::TimestampNtz(timestamp::SnowflakeTimestampNtz {
                scale: timestamp_scale(field)?,
            })),
            "TIMESTAMP_LTZ" => Ok(Self::TimestampLtz(timestamp::SnowflakeTimestampLtz {
                scale: timestamp_scale(field)?,
            })),
            "TIMESTAMP_TZ" => Ok(Self::TimestampTz(timestamp::SnowflakeTimestampTz {
                scale: timestamp_scale(field)?,
                tz_offset_format: numeric_settings.tz_offset_format(),
            })),
            "BOOLEAN" => Ok(Self::Boolean(boolean::SnowflakeBoolean)),
            "BINARY" => {
                let len = match get_field_metadata(field, "byteLength") {
                    Ok(len) => numeric_settings.apply_default_binary_size(len),
                    Err(ConversionError::MissingFieldMetadata { .. }) => {
                        u32::try_from(numeric_settings.effective_default_binary_size())
                            .unwrap_or(u32::MAX)
                    }
                    Err(e) => return Err(e),
                };
                Ok(Self::Binary(binary::SnowflakeBinary { len }))
            }
            "REAL" => Ok(Self::Real(real::SnowflakeReal)),
            "DECFLOAT" => {
                let precision = get_field_metadata(field, "precision")?;
                Ok(Self::Decfloat(decfloat::SnowflakeDecfloat { precision }))
            }
            "INTERVAL_YEAR_MONTH" => Ok(Self::IntervalYearMonth(
                interval_result::IntervalYearMonthReader,
            )),
            "INTERVAL_DAY_TIME" => {
                let subtype = get_field_metadata(field, "scale")?;
                Ok(Self::IntervalDayTime(
                    interval_result::IntervalDayTimeReader {
                        fraction_scale: sf_output_format::day_time_fraction_scale(subtype),
                    },
                ))
            }
            "OBJECT" | "ARRAY" | "VARIANT" => {
                let len = match get_field_metadata(field, "charLength") {
                    Ok(len) => len,
                    Err(ConversionError::MissingFieldMetadata { .. }) => {
                        numeric_settings.max_varchar_size.min(u32::MAX as u64) as u32
                    }
                    Err(e) => return Err(e),
                };
                let semi_structured_type_name = Some(match logical_type {
                    "OBJECT" => "STRUCT",
                    "ARRAY" => "ARRAY",
                    "VARIANT" => "VARIANT",
                    _ => unreachable!(),
                });
                Ok(Self::Varchar(varchar::SnowflakeVarchar {
                    len,
                    semi_structured_type_name,
                    map_to_long_varchar: numeric_settings.map_to_long_varchar,
                    wide: false,
                }))
            }
            "VECTOR" => {
                match field.data_type() {
                    DataType::FixedSizeList(child_field, _) => match child_field.data_type() {
                        DataType::Int32 | DataType::Float32 => {}
                        dt => {
                            return IncompatibleFieldMetadataSnafu {
                                logical_type: format!("VECTOR with unsupported child type {dt:?}"),
                                data_type: field.data_type().clone(),
                            }
                            .fail();
                        }
                    },
                    dt => {
                        return IncompatibleFieldMetadataSnafu {
                            logical_type: "VECTOR".to_string(),
                            data_type: dt.clone(),
                        }
                        .fail();
                    }
                }
                let column_size = match get_field_metadata(field, "charLength") {
                    Ok(len) => len,
                    Err(ConversionError::MissingFieldMetadata { .. }) => {
                        numeric_settings.max_varchar_size.min(u32::MAX as u64) as u32
                    }
                    Err(e) => return Err(e),
                };
                Ok(Self::Vector(vector::SnowflakeVector { column_size }))
            }
            // Missing logicalType is corrupt metadata.
            "" => IncompatibleFieldMetadataSnafu {
                logical_type: String::new(),
                data_type: field.data_type().clone(),
            }
            .fail(),
            // Snowflake logical types that are not first-class ODBC types are
            // treated as VARCHAR.
            _ => {
                let len = match get_field_metadata(field, "charLength") {
                    Ok(len) => len,
                    Err(ConversionError::MissingFieldMetadata { .. }) => {
                        u32::try_from(numeric_settings.max_varchar_size).unwrap_or(u32::MAX)
                    }
                    Err(e) => return Err(e),
                };
                Ok(Self::Varchar(varchar::SnowflakeVarchar {
                    len,
                    semi_structured_type_name: None,
                    map_to_long_varchar: numeric_settings.map_to_long_varchar,
                    wide: false,
                }))
            }
        }
    }

    fn sql_type(&self) -> odbc_sys::SqlDataType {
        match self {
            Self::Varchar(t) => t.sql_type(),
            Self::Number(t) => t.sql_type(),
            Self::Date(t) => t.sql_type(),
            Self::Time(t) => t.sql_type(),
            Self::TimestampNtz(t) => t.sql_type(),
            Self::TimestampLtz(t) => t.sql_type(),
            Self::TimestampTz(t) => t.sql_type(),
            Self::Boolean(t) => t.sql_type(),
            Self::Binary(t) => t.sql_type(),
            Self::Real(t) => t.sql_type(),
            Self::Decfloat(t) => t.sql_type(),
            Self::Vector(t) => t.sql_type(),
            Self::IntervalYearMonth(t) => t.sql_type(),
            Self::IntervalDayTime(t) => t.sql_type(),
        }
    }

    fn vendor_sql_data_type(&self) -> Option<odbc_sys::SqlDataType> {
        match self {
            Self::TimestampLtz(_) => Some(SQL_SF_TIMESTAMP_LTZ),
            Self::TimestampTz(_) => Some(SQL_SF_TIMESTAMP_TZ),
            Self::TimestampNtz(_) => Some(SQL_SF_TIMESTAMP_NTZ),
            _ => None,
        }
    }

    fn column_size(&self) -> odbc_sys::ULen {
        match self {
            Self::Varchar(t) => t.column_size(),
            Self::Number(t) => t.column_size(),
            Self::Date(t) => t.column_size(),
            Self::Time(t) => t.column_size(),
            Self::TimestampNtz(t) => t.column_size(),
            Self::TimestampLtz(t) => t.column_size(),
            Self::TimestampTz(t) => t.column_size(),
            Self::Boolean(t) => t.column_size(),
            Self::Binary(t) => t.column_size(),
            Self::Real(t) => t.column_size(),
            Self::Decfloat(t) => t.column_size(),
            Self::Vector(t) => t.column_size(),
            Self::IntervalYearMonth(t) => t.column_size(),
            Self::IntervalDayTime(t) => t.column_size(),
        }
    }

    fn precision(&self) -> odbc_sys::ULen {
        match self {
            Self::Binary(_) | Self::Date(_) => 0,
            other => other.column_size(),
        }
    }

    fn decimal_digits(&self) -> odbc_sys::SmallInt {
        match self {
            Self::Varchar(t) => t.decimal_digits(),
            Self::Number(t) => t.decimal_digits(),
            Self::Date(t) => t.decimal_digits(),
            Self::Time(t) => t.decimal_digits(),
            Self::TimestampNtz(t) => t.decimal_digits(),
            Self::TimestampLtz(t) => t.decimal_digits(),
            Self::TimestampTz(t) => t.decimal_digits(),
            Self::Boolean(t) => t.decimal_digits(),
            Self::Binary(t) => t.decimal_digits(),
            Self::Real(t) => t.decimal_digits(),
            Self::Decfloat(t) => t.decimal_digits(),
            Self::Vector(t) => t.decimal_digits(),
            Self::IntervalYearMonth(t) => t.decimal_digits(),
            Self::IntervalDayTime(t) => t.decimal_digits(),
        }
    }

    fn type_name(&self) -> &'static str {
        match self {
            Self::Varchar(t) => t.type_name(),
            Self::Number(t) => sql_integer_ird(t.sql_type, t.is_unsigned)
                .map(|ird| ird.type_name)
                .unwrap_or("DECIMAL"),
            Self::Date(_) => "TYPE_DATE",
            Self::Time(_) => "TYPE_TIME",
            Self::TimestampNtz(_) => "TIMESTAMP_NTZ",
            Self::TimestampLtz(_) => "TIMESTAMP_LTZ",
            Self::TimestampTz(_) => "TIMESTAMP_TZ",
            Self::Boolean(_) => "BIT",
            Self::Binary(_) => "BINARY",
            Self::Real(_) => "DOUBLE",
            Self::Decfloat(_) => "NUMERIC",
            Self::Vector(_) => "VECTOR",
            Self::IntervalYearMonth(_) => "INTERVAL YEAR TO MONTH",
            Self::IntervalDayTime(_) => "INTERVAL DAY TO SECOND",
        }
    }

    fn local_type_name(&self) -> &'static str {
        match self {
            Self::Number(t) => sql_integer_ird(t.sql_type, t.is_unsigned)
                .map(|ird| ird.local_type_name)
                .unwrap_or_else(|| self.type_name()),
            _ => self.type_name(),
        }
    }

    fn display_size(&self) -> odbc_sys::Len {
        match self {
            Self::Varchar(t) => t.len as odbc_sys::Len,
            Self::Number(t) => sql_integer_ird(t.sql_type, t.is_unsigned)
                .map(|ird| ird.display_size)
                .unwrap_or(136),
            Self::Decfloat(_) => 136,
            Self::Date(_) => 10,
            Self::Time(t) => t.column_size() as odbc_sys::Len,
            Self::TimestampNtz(t) => t.column_size() as odbc_sys::Len,
            Self::TimestampLtz(t) => t.column_size() as odbc_sys::Len,
            Self::TimestampTz(t) => t.column_size() as odbc_sys::Len,
            Self::Boolean(_) => 1,
            Self::Binary(t) => 2 * t.len as odbc_sys::Len,
            Self::Real(_) => 24,
            Self::Vector(t) => t.column_size as odbc_sys::Len,
            Self::IntervalYearMonth(t) => t.column_size() as odbc_sys::Len + 1,
            Self::IntervalDayTime(t) => t.column_size() as odbc_sys::Len + 1,
        }
    }

    fn octet_length(&self) -> odbc_sys::Len {
        match self {
            Self::Varchar(t) => {
                let width = if t.wide {
                    CATALOG_TEXT_MAX_BYTES_PER_CHAR as odbc_sys::Len
                } else {
                    narrow_char_byte_width()
                };
                (t.len as odbc_sys::Len) * width
            }
            Self::Number(t) => sql_integer_ird(t.sql_type, t.is_unsigned)
                .map(|ird| ird.octet_length)
                .unwrap_or(136),
            Self::Decfloat(_) => 136,
            Self::Date(_) => 6,
            Self::Time(_) => 6,
            Self::TimestampNtz(_) => 16,
            Self::TimestampLtz(_) => 16,
            Self::TimestampTz(_) => 16,
            Self::Boolean(_) => 1,
            Self::Binary(t) => t.len as odbc_sys::Len,
            Self::Real(_) => 8,
            Self::Vector(t) => (t.column_size as odbc_sys::Len) * narrow_char_byte_width(),
            Self::IntervalYearMonth(_) | Self::IntervalDayTime(_) => {
                std::mem::size_of::<odbc_sys::IntervalStruct>() as odbc_sys::Len
            }
        }
    }

    fn num_prec_radix(&self) -> odbc_sys::Len {
        match self {
            Self::Number(_) | Self::Decfloat(_) => 10,
            Self::Real(_) => 2,
            _ => 0,
        }
    }

    fn is_unsigned(&self) -> bool {
        if let Self::Number(t) = self {
            return t.is_unsigned;
        }
        matches!(
            self,
            Self::Varchar(_)
                | Self::Boolean(_)
                | Self::Binary(_)
                | Self::Date(_)
                | Self::Time(_)
                | Self::TimestampNtz(_)
                | Self::TimestampLtz(_)
                | Self::TimestampTz(_)
                | Self::Vector(_)
        )
    }

    fn is_case_sensitive(&self) -> bool {
        matches!(self, Self::Varchar(_))
    }

    fn searchable(&self) -> odbc_sys::Len {
        match self {
            Self::Varchar(_) => 3, // SQL_SEARCHABLE
            _ => 2,                // SQL_ALL_EXCEPT_LIKE
        }
    }

    fn literal_prefix(&self) -> &'static str {
        match self {
            Self::Varchar(_)
            | Self::Date(_)
            | Self::Time(_)
            | Self::TimestampNtz(_)
            | Self::TimestampLtz(_)
            | Self::TimestampTz(_)
            | Self::IntervalYearMonth(_)
            | Self::IntervalDayTime(_) => "'",
            Self::Binary(_) => "0x",
            _ => "",
        }
    }

    fn literal_suffix(&self) -> &'static str {
        match self {
            Self::Varchar(_)
            | Self::Date(_)
            | Self::Time(_)
            | Self::TimestampNtz(_)
            | Self::TimestampLtz(_)
            | Self::TimestampTz(_)
            | Self::IntervalYearMonth(_)
            | Self::IntervalDayTime(_) => "'",
            _ => "",
        }
    }
}

/// Build a converter for a column from its Arrow `Field`.
///
/// The returned `Box<dyn ColumnConverter>` is `'static` and meant to be built
/// once per column per `RecordBatch` (the `SnowflakeFieldType::from_field`
/// work here parses field metadata and is too expensive to do per cell).
#[cfg(any(test, feature = "bench"))]
pub fn make_converter(
    field: &Field,
    numeric_settings: &NumericSettings,
) -> Result<Box<dyn ColumnConverter>, ConversionError> {
    converter_for(
        field,
        SnowflakeFieldType::from_field(field, numeric_settings)?,
    )
}

/// Builds the fetch converter for a column and resolves its `SQL_C_DEFAULT`
/// target type, parsing the field metadata once for both.
pub(crate) fn make_fetch_converter(
    field: &Field,
    target_type: CDataType,
    numeric_settings: &NumericSettings,
) -> Result<(Box<dyn ColumnConverter>, CDataType), ConversionError> {
    let field_type = SnowflakeFieldType::from_field(field, numeric_settings)?;
    let target_type = resolve_parsed_c_type(target_type, field, &field_type, numeric_settings)?;
    Ok((converter_for(field, field_type)?, target_type))
}

fn converter_for(
    field: &Field,
    field_type: SnowflakeFieldType,
) -> Result<Box<dyn ColumnConverter>, ConversionError> {
    let nullable = field.is_nullable();
    match field_type {
        SnowflakeFieldType::Varchar(snowflake_type) => {
            make_converter!(
                arrow::array::GenericByteArray<arrow::datatypes::Utf8Type>,
                snowflake_type,
                nullable
            )
        }
        SnowflakeFieldType::Number(snowflake_type) => match field.data_type() {
            DataType::Int8 => char_batch_converter!(
                PrimitiveArray<Int8Type>,
                number::NumberCharKernel::<Int8Type> {
                    scale: snowflake_type.scale,
                    _phantom: std::marker::PhantomData,
                },
                snowflake_type,
                nullable
            ),
            DataType::Int16 => char_batch_converter!(
                PrimitiveArray<Int16Type>,
                number::NumberCharKernel::<Int16Type> {
                    scale: snowflake_type.scale,
                    _phantom: std::marker::PhantomData,
                },
                snowflake_type,
                nullable
            ),
            DataType::Int32 => char_batch_converter!(
                PrimitiveArray<Int32Type>,
                number::NumberCharKernel::<Int32Type> {
                    scale: snowflake_type.scale,
                    _phantom: std::marker::PhantomData,
                },
                snowflake_type,
                nullable
            ),
            DataType::Int64 => char_batch_converter!(
                PrimitiveArray<Int64Type>,
                number::NumberCharKernel::<Int64Type> {
                    scale: snowflake_type.scale,
                    _phantom: std::marker::PhantomData,
                },
                snowflake_type,
                nullable
            ),
            DataType::Decimal128(_, _) => char_batch_converter!(
                PrimitiveArray<Decimal128Type>,
                number::NumberCharKernel::<Decimal128Type> {
                    scale: snowflake_type.scale,
                    _phantom: std::marker::PhantomData,
                },
                snowflake_type,
                nullable
            ),
            dt => UnsupportedArrowDataTypeSnafu {
                data_type: dt.clone(),
            }
            .fail(),
        },
        SnowflakeFieldType::Date(snowflake_type) => char_batch_converter!(
            PrimitiveArray<Date32Type>,
            date::DateCharKernel,
            snowflake_type,
            nullable
        ),
        SnowflakeFieldType::Time(snowflake_type) => match field.data_type() {
            DataType::Int32 => char_batch_converter!(
                PrimitiveArray<Int32Type>,
                time::TimeCharKernel::<Int32Type> {
                    scale: snowflake_type.scale,
                    _phantom: std::marker::PhantomData,
                },
                snowflake_type,
                nullable
            ),
            DataType::Int64 => char_batch_converter!(
                PrimitiveArray<Int64Type>,
                time::TimeCharKernel::<Int64Type> {
                    scale: snowflake_type.scale,
                    _phantom: std::marker::PhantomData,
                },
                snowflake_type,
                nullable
            ),
            dt => UnsupportedArrowDataTypeSnafu {
                data_type: dt.clone(),
            }
            .fail(),
        },
        SnowflakeFieldType::TimestampNtz(snowflake_type) => {
            timestamp_char_batch_converter!(snowflake_type, field, nullable)
        }
        SnowflakeFieldType::TimestampLtz(snowflake_type) => {
            timestamp_char_batch_converter!(snowflake_type, field, nullable)
        }
        SnowflakeFieldType::TimestampTz(snowflake_type) => {
            timestamp_tz_char_batch_converter!(snowflake_type, field, nullable)
        }
        SnowflakeFieldType::Boolean(snowflake_type) => {
            let inner = char_batch_converter!(
                arrow::array::BooleanArray,
                boolean::BooleanCharKernel,
                snowflake_type,
                nullable
            )?;
            Ok(Box::new(boolean::BooleanCharConverter { inner, nullable })
                as Box<dyn ColumnConverter>)
        }
        SnowflakeFieldType::Binary(snowflake_type) => char_batch_converter!(
            arrow::array::GenericByteArray<arrow::datatypes::GenericBinaryType<i32>>,
            binary::BinaryCharKernel,
            snowflake_type,
            nullable
        ),
        SnowflakeFieldType::Real(snowflake_type) => char_batch_converter!(
            PrimitiveArray<Float64Type>,
            real::RealCharKernel,
            snowflake_type,
            nullable
        ),
        SnowflakeFieldType::Decfloat(snowflake_type) => {
            make_converter!(arrow::array::StructArray, snowflake_type, nullable)
        }
        SnowflakeFieldType::Vector(snowflake_type) => {
            make_converter!(arrow::array::FixedSizeListArray, snowflake_type, nullable)
        }
        SnowflakeFieldType::IntervalYearMonth(snowflake_type) => match field.data_type() {
            DataType::Int8 => {
                make_primitive_data_converter!(Int8Type, snowflake_type, nullable)
            }
            DataType::Int16 => {
                make_primitive_data_converter!(Int16Type, snowflake_type, nullable)
            }
            DataType::Int32 => {
                make_primitive_data_converter!(Int32Type, snowflake_type, nullable)
            }
            DataType::Int64 => {
                make_primitive_data_converter!(Int64Type, snowflake_type, nullable)
            }
            DataType::Decimal128(_, _) => {
                make_primitive_data_converter!(Decimal128Type, snowflake_type, nullable)
            }
            dt => UnsupportedArrowDataTypeSnafu {
                data_type: dt.clone(),
            }
            .fail(),
        },
        SnowflakeFieldType::IntervalDayTime(snowflake_type) => match field.data_type() {
            DataType::Int8 => {
                make_primitive_data_converter!(Int8Type, snowflake_type, nullable)
            }
            DataType::Int16 => {
                make_primitive_data_converter!(Int16Type, snowflake_type, nullable)
            }
            DataType::Int32 => {
                make_primitive_data_converter!(Int32Type, snowflake_type, nullable)
            }
            DataType::Int64 => {
                make_primitive_data_converter!(Int64Type, snowflake_type, nullable)
            }
            DataType::Decimal128(_, _) => {
                make_primitive_data_converter!(Decimal128Type, snowflake_type, nullable)
            }
            dt => UnsupportedArrowDataTypeSnafu {
                data_type: dt.clone(),
            }
            .fail(),
        },
    }
}

/// The `conciseSqlType` Arrow-metadata value that tags catalog SMALLINT columns
/// as ODBC `SQL_SMALLINT`. Single source of truth for the write side
/// (`catalog::catalog_key_seq_field`) and the read side (`sql_type_from_field`)
/// so the two cannot drift apart.
pub(crate) const SMALLINT_CONCISE_SQL_TYPE: i16 = odbc_sys::SqlDataType::SMALLINT.0;

/// The `conciseSqlType` Arrow-metadata value that tags catalog string columns
/// as ODBC `SQL_WVARCHAR` (−9), matching the reference driver catalog IRD.
pub(crate) const WVARCHAR_CONCISE_SQL_TYPE: i16 = odbc_sys::SqlDataType::EXT_W_VARCHAR.0;

/// The `conciseSqlType` Arrow-metadata value that tags catalog `char(1)` columns
/// as ODBC `SQL_WCHAR` (−8), matching the reference driver `SQLStatistics`
/// `ASC_OR_DESC` IRD.
pub(crate) const WCHAR_CONCISE_SQL_TYPE: i16 = odbc_sys::SqlDataType::EXT_W_CHAR.0;

/// The `conciseSqlType` Arrow-metadata value that tags catalog INTEGER columns
/// as ODBC `SQL_INTEGER`.
pub(crate) const INTEGER_CONCISE_SQL_TYPE: i16 = odbc_sys::SqlDataType::INTEGER.0;

fn concise_sql_type_override(field: &Field) -> Option<odbc_sys::SqlDataType> {
    field
        .metadata()
        .get("conciseSqlType")
        .and_then(|v| v.parse::<i16>().ok())
        .map(odbc_sys::SqlDataType)
}

fn is_geo_type_name(name: &str) -> bool {
    name.eq_ignore_ascii_case("GEOGRAPHY") || name.eq_ignore_ascii_case("GEOMETRY")
}

fn is_geography_or_geometry(field: &Field) -> bool {
    field
        .metadata()
        .get("extTypeName")
        .is_some_and(|name| is_geo_type_name(name))
        || field
            .metadata()
            .get("logicalType")
            .is_some_and(|name| is_geo_type_name(name))
}

fn is_file_external_type(field: &Field) -> bool {
    field
        .metadata()
        .get("extTypeName")
        .is_some_and(|name| name.eq_ignore_ascii_case("FILE"))
}

fn is_geo_object_column(field: &Field) -> bool {
    if !is_geography_or_geometry(field) {
        return false;
    }
    match field.metadata().get("extTypeUnderlyingType") {
        Some(underlying) => underlying.eq_ignore_ascii_case("object"),
        None => !is_binary_column(field),
    }
}

fn is_binary_column(field: &Field) -> bool {
    matches!(
        field.data_type(),
        DataType::Binary
            | DataType::LargeBinary
            | DataType::BinaryView
            | DataType::FixedSizeBinary(_)
    ) || field
        .metadata()
        .get("logicalType")
        .is_some_and(|name| name.eq_ignore_ascii_case("BINARY"))
        || concise_sql_type_override(field)
            .is_some_and(|code| code == odbc_sys::SqlDataType::EXT_BINARY)
}

fn semi_structured_vendor_sql_type(type_name: &str) -> Option<odbc_sys::SqlDataType> {
    match type_name {
        "ARRAY" => Some(crate::api::types::SQL_SF_ARRAY),
        "STRUCT" => Some(crate::api::types::SQL_SF_OBJECT),
        "VARIANT" => Some(crate::api::types::SQL_SF_VARIANT),
        _ => None,
    }
}

/// Map a Snowflake Arrow field to the corresponding SQL data type.
pub fn sql_type_from_field(
    field: &Field,
    numeric_settings: &NumericSettings,
) -> Result<odbc_sys::SqlDataType, ConversionError> {
    if let Some(code) = sql_type_override(field, numeric_settings) {
        return Ok(code);
    }
    let field_type = SnowflakeFieldType::from_field(field, numeric_settings)?;
    Ok(parsed_sql_type(field, &field_type, numeric_settings))
}

fn sql_type_override(
    field: &Field,
    numeric_settings: &NumericSettings,
) -> Option<odbc_sys::SqlDataType> {
    if numeric_settings.use_custom_sql_data_types && is_geo_object_column(field) {
        return Some(SQL_SF_OBJECT);
    }
    // Catalog result schemas may override the concise type (e.g. WVARCHAR for
    // string catalog cols, SMALLINT/INTEGER for numeric catalog cols) while
    // keeping a physical Arrow type that is convenient to build. Query-result
    // TEXT fields never set this metadata and keep resolving to SQL_VARCHAR.
    concise_sql_type_override(field)
}

fn parsed_sql_type(
    field: &Field,
    field_type: &SnowflakeFieldType,
    numeric_settings: &NumericSettings,
) -> odbc_sys::SqlDataType {
    if numeric_settings.use_custom_sql_data_types
        && let Some(vendor) = field_type.vendor_sql_data_type()
    {
        return vendor;
    }
    if numeric_settings.use_custom_sql_data_types
        && let SnowflakeFieldType::Varchar(varchar) = field_type
        && !is_file_external_type(field)
        && let Some(type_name) = varchar.semi_structured_type_name
        && let Some(code) = semi_structured_vendor_sql_type(type_name)
    {
        return code;
    }
    field_type.sql_type()
}

/// Replaces `SQL_C_DEFAULT` with the C type it resolves to for the column;
/// any other target type is returned unchanged.
#[cfg(test)]
pub(crate) fn resolve_fetch_c_type(
    target_type: CDataType,
    field: &Field,
    numeric_settings: &NumericSettings,
) -> Result<CDataType, ConversionError> {
    if target_type != CDataType::Default {
        return Ok(target_type);
    }
    let field_type = SnowflakeFieldType::from_field(field, numeric_settings)?;
    resolve_parsed_c_type(target_type, field, &field_type, numeric_settings)
}

fn resolve_parsed_c_type(
    target_type: CDataType,
    field: &Field,
    field_type: &SnowflakeFieldType,
    numeric_settings: &NumericSettings,
) -> Result<CDataType, ConversionError> {
    if target_type != CDataType::Default {
        return Ok(target_type);
    }
    let sql_type = match field_type {
        // ODBC_TREAT_DECIMAL_AS_INT defaults to SQL_C_SBIGINT even though SQLDescribeCol reports DECIMAL.
        SnowflakeFieldType::Number(number) => number.sql_type.default_c_type_key(),
        _ => sql_type_override(field, numeric_settings)
            .unwrap_or_else(|| parsed_sql_type(field, field_type, numeric_settings)),
    };
    Ok(default_c_type::resolve_default_c_type(
        target_type,
        sql_type,
    ))
}

/// Returns the verbose SQL data type (SQL_DESC_TYPE) for a field.
/// For date/time types this returns SQL_DATETIME (9) instead of the concise type.
/// For all other types, verbose == concise.
pub fn verbose_sql_type_from_field(
    field: &Field,
    numeric_settings: &NumericSettings,
) -> Result<odbc_sys::SqlDataType, ConversionError> {
    let concise = sql_type_from_field(field, numeric_settings)?;
    Ok(match concise {
        odbc_sys::SqlDataType::DATE
        | odbc_sys::SqlDataType::TIME
        | odbc_sys::SqlDataType::TIMESTAMP => odbc_sys::SqlDataType::DATETIME,
        other => other,
    })
}

#[cfg(test)]
mod concise_sql_type_override_tests {
    use super::{
        CATALOG_UNSIGNED_METADATA_KEY, INTEGER_CONCISE_SQL_TYPE, NumericSettings,
        SMALLINT_CONCISE_SQL_TYPE, WCHAR_CONCISE_SQL_TYPE, WVARCHAR_CONCISE_SQL_TYPE,
        display_size_from_field, is_unsigned_from_field, local_type_name_from_field,
        make_converter, octet_length_from_field, resolve_fetch_c_type, sql_type_from_field,
        type_name_from_field,
    };
    use crate::api::CDataType;
    use crate::conversion::test_utils::helpers::{binding_for_char_buffer, binding_for_value};
    use arrow::array::{ArrayRef, Int16Array, Int32Array, StringArray};
    use arrow::datatypes::{DataType, Field};
    use odbc_sys as sql;
    use std::collections::HashMap;
    use std::sync::Arc;

    fn text_field_with_concise(code: i16) -> Field {
        let metadata: HashMap<String, String> = [
            ("logicalType".to_string(), "TEXT".to_string()),
            ("charLength".to_string(), "255".to_string()),
            ("conciseSqlType".to_string(), code.to_string()),
        ]
        .into();
        Field::new("col", DataType::Utf8, true).with_metadata(metadata)
    }

    fn plain_text_field() -> Field {
        let metadata: HashMap<String, String> = [
            ("logicalType".to_string(), "TEXT".to_string()),
            ("charLength".to_string(), "255".to_string()),
        ]
        .into();
        Field::new("col", DataType::Utf8, true).with_metadata(metadata)
    }

    #[test]
    fn concise_sql_type_wvarchar_override() {
        let field = text_field_with_concise(WVARCHAR_CONCISE_SQL_TYPE);
        assert_eq!(
            sql_type_from_field(&field, &NumericSettings::default()).unwrap(),
            sql::SqlDataType::EXT_W_VARCHAR
        );
    }

    #[test]
    fn concise_sql_type_wchar_override() {
        let field = text_field_with_concise(WCHAR_CONCISE_SQL_TYPE);
        assert_eq!(
            sql_type_from_field(&field, &NumericSettings::default()).unwrap(),
            sql::SqlDataType::EXT_W_CHAR
        );
    }

    #[test]
    fn concise_sql_type_integer_override() {
        let field = text_field_with_concise(INTEGER_CONCISE_SQL_TYPE);
        assert_eq!(
            sql_type_from_field(&field, &NumericSettings::default()).unwrap(),
            sql::SqlDataType::INTEGER
        );
    }

    #[test]
    fn concise_sql_type_smallint_override() {
        let field = text_field_with_concise(SMALLINT_CONCISE_SQL_TYPE);
        assert_eq!(
            sql_type_from_field(&field, &NumericSettings::default()).unwrap(),
            sql::SqlDataType::SMALLINT
        );
    }

    #[test]
    fn plain_text_without_override_stays_varchar() {
        let field = plain_text_field();
        assert_eq!(
            sql_type_from_field(&field, &NumericSettings::default()).unwrap(),
            sql::SqlDataType::VARCHAR
        );
    }

    #[test]
    fn map_to_long_varchar_does_not_override_concise_sql_type() {
        let field = text_field_with_concise(WVARCHAR_CONCISE_SQL_TYPE);
        let settings = NumericSettings {
            map_to_long_varchar: Some(0),
            ..NumericSettings::default()
        };
        assert_eq!(
            sql_type_from_field(&field, &settings).unwrap(),
            sql::SqlDataType::EXT_W_VARCHAR
        );
    }

    fn fetch_text_as_default(field: &Field, value: &str, buffer: &mut [u8]) -> sql::Len {
        let settings = NumericSettings::default();
        let converter = make_converter(field, &settings).unwrap();
        let array: ArrayRef = Arc::new(StringArray::from(vec![Some(value)]));
        let mut str_len: sql::Len = 0;
        let target_type = resolve_fetch_c_type(CDataType::Default, field, &settings).unwrap();
        let binding = binding_for_char_buffer(target_type, buffer, &mut str_len);
        converter
            .convert_arrow_value(array.as_ref(), 0, &binding, &mut None)
            .unwrap();
        str_len
    }

    #[test]
    fn catalog_wide_char_default_writes_wchar() {
        for concise in [WVARCHAR_CONCISE_SQL_TYPE, WCHAR_CONCISE_SQL_TYPE] {
            let field = text_field_with_concise(concise);
            let mut buffer = [0xFFu8; 16];
            let str_len = fetch_text_as_default(&field, "CHAR", &mut buffer);
            let expected: Vec<u8> = "CHAR\0".encode_utf16().flat_map(u16::to_ne_bytes).collect();
            assert_eq!(
                str_len,
                (4 * std::mem::size_of::<u16>()) as sql::Len,
                "concise {concise}"
            );
            assert_eq!(
                &buffer[..expected.len()],
                &expected[..],
                "concise {concise}"
            );
        }
    }

    #[test]
    fn plain_text_default_writes_char() {
        let mut buffer = [0xFFu8; 16];
        let str_len = fetch_text_as_default(&plain_text_field(), "CHAR", &mut buffer);
        assert_eq!(str_len, 4);
        assert_eq!(&buffer[..5], b"CHAR\0");
    }

    fn catalog_fixed_field(data_type: DataType, scale: u32, precision: u32, concise: i16) -> Field {
        let metadata: HashMap<String, String> = [
            ("logicalType".to_string(), "FIXED".to_string()),
            ("scale".to_string(), scale.to_string()),
            ("precision".to_string(), precision.to_string()),
            ("conciseSqlType".to_string(), concise.to_string()),
        ]
        .into();
        Field::new("col", data_type, true).with_metadata(metadata)
    }

    #[test]
    fn fixed_smallint_concise_default_writes_binary_not_char() {
        let field = catalog_fixed_field(DataType::Int16, 0, 5, SMALLINT_CONCISE_SQL_TYPE);
        let settings = NumericSettings {
            treat_decimal_as_int: true,
            ..NumericSettings::default()
        };
        let converter = make_converter(&field, &settings).unwrap();
        let array: ArrayRef = Arc::new(Int16Array::from(vec![Some(-9)]));
        let mut value: i16 = 0x7FFF;
        let mut str_len: sql::Len = 0;
        let target_type = resolve_fetch_c_type(CDataType::Default, &field, &settings).unwrap();
        let binding = binding_for_value(target_type, &mut value, &mut str_len);
        converter
            .convert_arrow_value(array.as_ref(), 0, &binding, &mut None)
            .unwrap();
        assert_eq!(value, -9);
        assert_eq!(str_len, std::mem::size_of::<i16>() as sql::Len);
    }

    #[test]
    fn fixed_integer_concise_default_writes_binary_not_char() {
        let field = catalog_fixed_field(DataType::Int32, 0, 10, INTEGER_CONCISE_SQL_TYPE);
        let settings = NumericSettings::default();
        let converter = make_converter(&field, &settings).unwrap();
        let array: ArrayRef = Arc::new(Int32Array::from(vec![Some(12)]));
        let mut value: i32 = -1;
        let mut str_len: sql::Len = 0;
        let target_type = resolve_fetch_c_type(CDataType::Default, &field, &settings).unwrap();
        let binding = binding_for_value(target_type, &mut value, &mut str_len);
        converter
            .convert_arrow_value(array.as_ref(), 0, &binding, &mut None)
            .unwrap();
        assert_eq!(value, 12);
        assert_eq!(str_len, std::mem::size_of::<i32>() as sql::Len);
    }

    fn assert_number_ird(
        field: &Field,
        settings: &NumericSettings,
        display: sql::Len,
        octet: sql::Len,
        name: &str,
        local_name: &str,
    ) {
        assert_eq!(display_size_from_field(field, settings).unwrap(), display);
        assert_eq!(octet_length_from_field(field, settings).unwrap(), octet);
        assert_eq!(type_name_from_field(field, settings).unwrap(), name);
        assert_eq!(
            local_type_name_from_field(field, settings).unwrap(),
            local_name
        );
    }

    fn plain_fixed_field(scale: u32, precision: u32) -> Field {
        let metadata: HashMap<String, String> = [
            ("logicalType".to_string(), "FIXED".to_string()),
            ("scale".to_string(), scale.to_string()),
            ("precision".to_string(), precision.to_string()),
        ]
        .into();
        Field::new("col", DataType::Int32, true).with_metadata(metadata)
    }

    #[test]
    fn fixed_smallint_concise_reports_smallint_ird() {
        let field = catalog_fixed_field(DataType::Int16, 0, 5, SMALLINT_CONCISE_SQL_TYPE);
        assert_number_ird(
            &field,
            &NumericSettings::default(),
            6,
            2,
            "SMALLINT",
            "SSMALLINT",
        );
    }

    #[test]
    fn fixed_integer_concise_reports_integer_ird() {
        let field = catalog_fixed_field(DataType::Int32, 0, 10, INTEGER_CONCISE_SQL_TYPE);
        assert_number_ird(
            &field,
            &NumericSettings::default(),
            11,
            4,
            "INTEGER",
            "SINTEGER",
        );
    }

    #[test]
    fn fixed_without_concise_keeps_number_ird() {
        let field = plain_fixed_field(0, 10);
        assert_number_ird(
            &field,
            &NumericSettings::default(),
            136,
            136,
            "DECIMAL",
            "DECIMAL",
        );
        let settings = NumericSettings {
            treat_decimal_as_int: true,
            ..NumericSettings::default()
        };
        assert_number_ird(&field, &settings, 136, 136, "DECIMAL", "DECIMAL");
        assert!(!is_unsigned_from_field(&field, &settings).unwrap());
    }

    fn with_metadata_key(field: Field, key: &str) -> Field {
        let mut metadata = field.metadata().clone();
        metadata.insert(key.to_string(), "true".to_string());
        field.with_metadata(metadata)
    }

    #[test]
    fn fixed_unsigned_smallint_reports_five_digit_display_size() {
        let field = with_metadata_key(
            catalog_fixed_field(DataType::Int16, 0, 5, SMALLINT_CONCISE_SQL_TYPE),
            CATALOG_UNSIGNED_METADATA_KEY,
        );
        let settings = NumericSettings::default();
        assert_number_ird(&field, &settings, 5, 2, "SMALLINT", "USMALLINT");
        assert!(is_unsigned_from_field(&field, &settings).unwrap());
    }

    #[test]
    fn catalog_unsigned_key_on_integer_stays_signed() {
        let field = with_metadata_key(
            catalog_fixed_field(DataType::Int32, 0, 10, INTEGER_CONCISE_SQL_TYPE),
            CATALOG_UNSIGNED_METADATA_KEY,
        );
        let settings = NumericSettings::default();
        assert_number_ird(&field, &settings, 11, 4, "INTEGER", "SINTEGER");
        assert!(!is_unsigned_from_field(&field, &settings).unwrap());
    }

    #[test]
    fn server_unsigned_key_does_not_mark_a_column_unsigned() {
        let field = with_metadata_key(
            catalog_fixed_field(DataType::Int16, 0, 5, SMALLINT_CONCISE_SQL_TYPE),
            "unsigned",
        );
        let settings = NumericSettings::default();
        assert_number_ird(&field, &settings, 6, 2, "SMALLINT", "SSMALLINT");
        assert!(!is_unsigned_from_field(&field, &settings).unwrap());
    }

    #[test]
    fn non_numeric_local_type_name_matches_type_name() {
        let settings = NumericSettings::default();
        let logical = |name: &str, data_type: DataType| {
            let metadata: HashMap<String, String> =
                [("logicalType".to_string(), name.to_string())].into();
            Field::new("col", data_type, true).with_metadata(metadata)
        };
        let fields = [
            logical("DATE", DataType::Date32),
            logical("BOOLEAN", DataType::Boolean),
            logical("REAL", DataType::Float64),
            plain_text_field(),
            text_field_with_concise(WVARCHAR_CONCISE_SQL_TYPE),
        ];
        for field in fields {
            assert_eq!(
                local_type_name_from_field(&field, &settings).unwrap(),
                type_name_from_field(&field, &settings).unwrap()
            );
        }
    }

    #[test]
    fn catalog_wide_char_octet_length_ignores_narrow_locale_width() {
        let settings = NumericSettings::default();
        let narrow_width: sql::Len = if cfg!(windows) || crate::api::encoding::is_ascii_locale() {
            1
        } else {
            4
        };
        let wvarchar = text_field_with_concise(WVARCHAR_CONCISE_SQL_TYPE);
        let wchar = text_field_with_concise(WCHAR_CONCISE_SQL_TYPE);
        assert_eq!(octet_length_from_field(&wvarchar, &settings).unwrap(), 1020);
        assert_eq!(octet_length_from_field(&wchar, &settings).unwrap(), 1020);
        assert_eq!(display_size_from_field(&wvarchar, &settings).unwrap(), 255);
        assert_eq!(
            octet_length_from_field(&plain_text_field(), &settings).unwrap(),
            255 * narrow_width
        );
    }
}

#[cfg(test)]
mod resolve_fetch_c_type_tests {
    use super::{NumericSettings, WVARCHAR_CONCISE_SQL_TYPE, resolve_fetch_c_type};
    use crate::api::CDataType;
    use arrow::datatypes::{DataType, Field};
    use std::collections::HashMap;
    use std::sync::Arc;

    fn field(data_type: DataType, metadata: &[(&str, &str)]) -> Field {
        let metadata: HashMap<String, String> = metadata
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        Field::new("col", data_type, true).with_metadata(metadata)
    }

    fn fixed(precision: &str, scale: &str) -> Field {
        field(
            DataType::Int64,
            &[
                ("logicalType", "FIXED"),
                ("precision", precision),
                ("scale", scale),
            ],
        )
    }

    #[test]
    fn resolve_fetch_c_type_keeps_explicit_target_types() {
        let resolved = resolve_fetch_c_type(
            CDataType::WChar,
            &fixed("10", "0"),
            &NumericSettings::default(),
        )
        .unwrap();
        assert_eq!(resolved, CDataType::WChar);
    }

    #[test]
    fn resolve_fetch_c_type_resolves_sql_c_default_per_column_type() {
        let decimal_as_int = NumericSettings {
            treat_decimal_as_int: true,
            ..NumericSettings::default()
        };
        let int_and_big_number_as_string = NumericSettings {
            treat_decimal_as_int: true,
            treat_big_number_as_string: true,
            ..NumericSettings::default()
        };
        let custom_types = NumericSettings {
            use_custom_sql_data_types: true,
            ..NumericSettings::default()
        };
        let long_varchar = NumericSettings {
            map_to_long_varchar: Some(8000),
            ..NumericSettings::default()
        };
        let vector_child = Arc::new(Field::new("item", DataType::Int32, false));
        let wvarchar = WVARCHAR_CONCISE_SQL_TYPE.to_string();
        let cases = [
            (
                fixed("10", "0"),
                NumericSettings::default(),
                CDataType::Char,
            ),
            (fixed("10", "2"), decimal_as_int, CDataType::Char),
            (fixed("10", "0"), decimal_as_int, CDataType::SBigInt),
            (
                fixed("18", "0"),
                int_and_big_number_as_string,
                CDataType::SBigInt,
            ),
            (
                fixed("38", "0"),
                int_and_big_number_as_string,
                CDataType::Char,
            ),
            (
                field(DataType::Float64, &[("logicalType", "REAL")]),
                NumericSettings::default(),
                CDataType::Double,
            ),
            (
                field(
                    DataType::Int64,
                    &[("logicalType", "TIMESTAMP_NTZ"), ("scale", "0")],
                ),
                custom_types,
                CDataType::TimeStamp,
            ),
            (
                field(
                    DataType::Utf8,
                    &[
                        ("logicalType", "TEXT"),
                        ("charLength", "255"),
                        ("conciseSqlType", wvarchar.as_str()),
                    ],
                ),
                NumericSettings::default(),
                CDataType::WChar,
            ),
            (
                field(DataType::Int64, &[("logicalType", "INTERVAL_YEAR_MONTH")]),
                NumericSettings::default(),
                CDataType::IntervalYearToMonth,
            ),
            (
                field(
                    DataType::Utf8,
                    &[("logicalType", "OBJECT"), ("charLength", "255")],
                ),
                custom_types,
                CDataType::Char,
            ),
            (
                field(DataType::Boolean, &[("logicalType", "BOOLEAN")]),
                NumericSettings::default(),
                CDataType::Bit,
            ),
            (
                field(
                    DataType::Binary,
                    &[("logicalType", "BINARY"), ("byteLength", "8")],
                ),
                NumericSettings::default(),
                CDataType::Binary,
            ),
            (
                field(DataType::Date32, &[("logicalType", "DATE")]),
                NumericSettings::default(),
                CDataType::Date,
            ),
            (
                field(DataType::Int64, &[("logicalType", "TIME"), ("scale", "9")]),
                NumericSettings::default(),
                CDataType::Time,
            ),
            (
                field(
                    DataType::Utf8,
                    &[("logicalType", "DECFLOAT"), ("precision", "38")],
                ),
                NumericSettings::default(),
                CDataType::Char,
            ),
            (
                field(
                    DataType::FixedSizeList(vector_child, 3),
                    &[("logicalType", "VECTOR"), ("charLength", "64")],
                ),
                NumericSettings::default(),
                CDataType::Char,
            ),
            (
                field(
                    DataType::Decimal128(38, 0),
                    &[("logicalType", "INTERVAL_DAY_TIME"), ("scale", "9")],
                ),
                NumericSettings::default(),
                CDataType::IntervalDayToSecond,
            ),
            (
                field(
                    DataType::Utf8,
                    &[("logicalType", "TEXT"), ("charLength", "16777216")],
                ),
                long_varchar,
                CDataType::Char,
            ),
            (
                field(
                    DataType::Utf8,
                    &[("logicalType", "GEOGRAPHY"), ("charLength", "255")],
                ),
                NumericSettings::default(),
                CDataType::Char,
            ),
        ];
        for (field, settings, expected) in cases {
            assert_eq!(
                resolve_fetch_c_type(CDataType::Default, &field, &settings).unwrap(),
                expected,
                "{:?}",
                field.metadata()
            );
        }
    }
}

#[cfg(test)]
mod map_to_long_varchar_sql_type_tests {
    use super::{NumericSettings, sql_type_from_field, type_name_from_field};
    use arrow::datatypes::{DataType, Field};
    use odbc_sys as sql;
    use std::collections::HashMap;

    fn text_field(char_length: &str) -> Field {
        let metadata: HashMap<String, String> = [
            ("logicalType".to_string(), "TEXT".to_string()),
            ("charLength".to_string(), char_length.to_string()),
        ]
        .into();
        Field::new("col", DataType::Utf8, true).with_metadata(metadata)
    }

    fn semi_structured_field(logical_type: &str, char_length: &str) -> Field {
        let metadata: HashMap<String, String> = [
            ("logicalType".to_string(), logical_type.to_string()),
            ("charLength".to_string(), char_length.to_string()),
        ]
        .into();
        Field::new("col", DataType::Utf8, true).with_metadata(metadata)
    }

    #[test]
    fn unset_threshold_leaves_varchar() {
        let field = text_field("16777216");
        assert_eq!(
            sql_type_from_field(&field, &NumericSettings::default()).unwrap(),
            sql::SqlDataType::VARCHAR
        );
    }

    #[test]
    fn sql_type_from_field_remaps_unbounded_text() {
        let field = text_field("16777216");
        let settings = NumericSettings {
            map_to_long_varchar: Some(8000),
            ..NumericSettings::default()
        };
        assert_eq!(
            sql_type_from_field(&field, &settings).unwrap(),
            sql::SqlDataType::EXT_LONG_VARCHAR
        );
        assert_eq!(
            sql_type_from_field(&text_field("8000"), &settings).unwrap(),
            sql::SqlDataType::VARCHAR
        );
        assert_eq!(
            sql_type_from_field(&text_field("8001"), &settings).unwrap(),
            sql::SqlDataType::EXT_LONG_VARCHAR
        );
    }

    #[test]
    fn sql_type_from_field_remaps_semi_structured() {
        let settings = NumericSettings {
            map_to_long_varchar: Some(8000),
            ..NumericSettings::default()
        };
        for logical_type in ["VARIANT", "OBJECT", "ARRAY"] {
            assert_eq!(
                sql_type_from_field(&semi_structured_field(logical_type, "16777216"), &settings)
                    .unwrap(),
                sql::SqlDataType::EXT_LONG_VARCHAR,
            );
            assert_eq!(
                sql_type_from_field(&semi_structured_field(logical_type, "8000"), &settings)
                    .unwrap(),
                sql::SqlDataType::VARCHAR,
            );
        }
    }

    #[test]
    fn type_name_from_field_preserves_semi_structured_names() {
        let settings = NumericSettings::default();
        for (logical_type, expected) in [
            ("ARRAY", "ARRAY"),
            ("OBJECT", "STRUCT"),
            ("VARIANT", "VARIANT"),
        ] {
            assert_eq!(
                type_name_from_field(&semi_structured_field(logical_type, "8000"), &settings)
                    .unwrap(),
                expected
            );
        }
    }
}

#[cfg(test)]
mod default_column_size_tests {
    use super::{NumericSettings, SF_DEFAULT_VARCHAR_MAX_LEN, column_size_from_field};
    use arrow::datatypes::{DataType, Field};
    use odbc_sys as sql;
    use std::collections::HashMap;

    fn text_field(char_length: Option<&str>) -> Field {
        let mut metadata: HashMap<String, String> =
            [("logicalType".to_string(), "TEXT".to_string())].into();
        if let Some(len) = char_length {
            metadata.insert("charLength".to_string(), len.to_string());
        }
        Field::new("col", DataType::Utf8, true).with_metadata(metadata)
    }

    fn binary_field(byte_length: Option<&str>) -> Field {
        let mut metadata: HashMap<String, String> =
            [("logicalType".to_string(), "BINARY".to_string())].into();
        if let Some(len) = byte_length {
            metadata.insert("byteLength".to_string(), len.to_string());
        }
        Field::new("col", DataType::Binary, true).with_metadata(metadata)
    }

    fn settings(default_varchar: i64, default_binary: i64) -> NumericSettings {
        NumericSettings {
            default_varchar_size: default_varchar,
            default_binary_size: default_binary,
            ..NumericSettings::default()
        }
    }

    #[test]
    fn unset_defaults_keep_session_max() {
        let ns = NumericSettings::default();
        assert_eq!(
            column_size_from_field(&text_field(Some("16777216")), &ns).unwrap(),
            SF_DEFAULT_VARCHAR_MAX_LEN as sql::ULen
        );
        assert_eq!(
            column_size_from_field(&binary_field(Some("8388608")), &ns).unwrap(),
            8_388_608
        );
    }

    #[test]
    fn clamps_max_text_and_binary() {
        let ns = settings(2000, 1000);
        assert_eq!(
            column_size_from_field(&text_field(Some("16777216")), &ns).unwrap(),
            2000
        );
        assert_eq!(
            column_size_from_field(&binary_field(Some("8388608")), &ns).unwrap(),
            1000
        );
    }

    #[test]
    fn leaves_bounded_columns_unchanged() {
        let ns = settings(2000, 1000);
        assert_eq!(
            column_size_from_field(&text_field(Some("8000")), &ns).unwrap(),
            8000
        );
        assert_eq!(
            column_size_from_field(&binary_field(Some("16")), &ns).unwrap(),
            16
        );
    }

    #[test]
    fn missing_length_uses_configured_default() {
        let ns = settings(2000, 1000);
        assert_eq!(
            column_size_from_field(&text_field(None), &ns).unwrap(),
            2000
        );
        assert_eq!(
            column_size_from_field(&binary_field(None), &ns).unwrap(),
            1000
        );
    }

    #[test]
    fn hardcoded_16mib_workaround_clamps_when_session_max_differs() {
        let ns = NumericSettings {
            max_varchar_size: 134_217_728,
            default_varchar_size: 2000,
            default_binary_size: 1000,
            ..NumericSettings::default()
        };
        assert_eq!(
            column_size_from_field(&text_field(Some("16777216")), &ns).unwrap(),
            2000
        );
        assert_eq!(
            column_size_from_field(&binary_field(Some("8388608")), &ns).unwrap(),
            1000
        );
        assert_eq!(
            column_size_from_field(&text_field(Some("134217728")), &ns).unwrap(),
            2000
        );
        assert_eq!(
            column_size_from_field(&binary_field(Some("67108864")), &ns).unwrap(),
            1000
        );
    }

    #[test]
    fn larger_than_max_default_is_a_no_op() {
        let ns = settings(20_000_000, 10_000_000);
        assert_eq!(
            column_size_from_field(&text_field(Some("16777216")), &ns).unwrap(),
            SF_DEFAULT_VARCHAR_MAX_LEN as sql::ULen
        );
        assert_eq!(
            column_size_from_field(&binary_field(Some("8388608")), &ns).unwrap(),
            8_388_608
        );
    }

    #[test]
    fn default_varchar_size_is_applied_before_map_to_long_varchar() {
        use super::sql_type_from_field;
        let ns = NumericSettings {
            map_to_long_varchar: Some(8000),
            default_varchar_size: 8000,
            ..NumericSettings::default()
        };
        assert_eq!(
            sql_type_from_field(&text_field(Some("16777216")), &ns).unwrap(),
            sql::SqlDataType::VARCHAR
        );
        assert_eq!(
            column_size_from_field(&text_field(Some("16777216")), &ns).unwrap(),
            8000
        );
        assert_eq!(
            sql_type_from_field(&text_field(Some("8001")), &ns).unwrap(),
            sql::SqlDataType::EXT_LONG_VARCHAR
        );
    }
}

#[cfg(test)]
mod unknown_logical_type_tests {
    use super::{
        NumericSettings, sql_type_from_field, type_name_from_field, verbose_sql_type_from_field,
    };
    use crate::api::types::{SQL_SF_ARRAY, SQL_SF_OBJECT, SQL_SF_VARIANT};
    use crate::conversion::error::ConversionError;
    use arrow::datatypes::{DataType, Field};
    use odbc_sys as sql;
    use std::collections::HashMap;

    fn field_with_logical_type(logical_type: &str, extra: &[(&str, &str)]) -> Field {
        let md: HashMap<String, String> = extra
            .iter()
            .copied()
            .chain(std::iter::once(("logicalType", logical_type)))
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        Field::new("col", DataType::Utf8, true).with_metadata(md)
    }

    #[test]
    fn geography_maps_to_sql_varchar() {
        let field = field_with_logical_type("GEOGRAPHY", &[]);
        assert_eq!(
            sql_type_from_field(&field, &NumericSettings::default()).unwrap(),
            sql::SqlDataType::VARCHAR
        );
    }

    #[test]
    fn geography_external_type_name_preserves_varchar_storage_type() {
        let field = field_with_logical_type("TEXT", &[("extTypeName", "GEOGRAPHY")]);
        let settings = NumericSettings::default();
        assert_eq!(
            sql_type_from_field(&field, &settings).unwrap(),
            sql::SqlDataType::VARCHAR
        );
        assert_eq!(
            type_name_from_field(&field, &settings).unwrap(),
            "GEOGRAPHY"
        );
    }

    #[test]
    fn geometry_external_type_name_preserves_binary_storage_type() {
        let md = HashMap::from([
            ("logicalType".to_string(), "BINARY".to_string()),
            ("extTypeName".to_string(), "GEOMETRY".to_string()),
        ]);
        let field = Field::new("col", DataType::Binary, true).with_metadata(md);
        let settings = NumericSettings::default();
        assert_eq!(
            sql_type_from_field(&field, &settings).unwrap(),
            sql::SqlDataType::EXT_BINARY
        );
        assert_eq!(type_name_from_field(&field, &settings).unwrap(), "GEOMETRY");
    }

    fn custom_sql_data_types() -> NumericSettings {
        NumericSettings {
            use_custom_sql_data_types: true,
            ..NumericSettings::default()
        }
    }

    #[test]
    fn custom_sql_data_types_geojson_geography_reports_2004_and_keeps_type_name() {
        let settings = custom_sql_data_types();
        for (ext_name, underlying) in [("GEOGRAPHY", "object"), ("geography", "OBJECT")] {
            let field = field_with_logical_type(
                "TEXT",
                &[
                    ("extTypeName", ext_name),
                    ("extTypeUnderlyingType", underlying),
                ],
            );
            assert_eq!(
                sql_type_from_field(&field, &settings).unwrap(),
                sql::SqlDataType(2004),
                "{ext_name}"
            );
            assert_eq!(
                verbose_sql_type_from_field(&field, &settings).unwrap(),
                sql::SqlDataType(2004),
                "{ext_name}"
            );
            assert_eq!(
                type_name_from_field(&field, &settings).unwrap(),
                "GEOGRAPHY",
                "{ext_name}"
            );
        }
    }

    #[test]
    fn custom_sql_data_types_wkt_geography_and_geometry_stay_sql_varchar() {
        let settings = custom_sql_data_types();
        for ext_name in ["GEOGRAPHY", "GEOMETRY"] {
            let field = field_with_logical_type(
                "TEXT",
                &[("extTypeName", ext_name), ("extTypeUnderlyingType", "text")],
            );
            assert_eq!(
                sql_type_from_field(&field, &settings).unwrap(),
                sql::SqlDataType::VARCHAR,
                "{ext_name}"
            );
            assert_eq!(
                verbose_sql_type_from_field(&field, &settings).unwrap(),
                sql::SqlDataType::VARCHAR,
                "{ext_name}"
            );
            assert_eq!(
                type_name_from_field(&field, &settings).unwrap(),
                ext_name,
                "{ext_name}"
            );
        }
    }

    #[test]
    fn custom_sql_data_types_ignores_underlying_object_on_non_geo_columns() {
        let settings = custom_sql_data_types();
        for ext_name in ["FILE", "UNKNOWN"] {
            let field = field_with_logical_type(
                "TEXT",
                &[
                    ("extTypeName", ext_name),
                    ("extTypeUnderlyingType", "object"),
                ],
            );
            assert_eq!(
                sql_type_from_field(&field, &settings).unwrap(),
                sql::SqlDataType::VARCHAR,
                "{ext_name}"
            );
        }
    }

    #[test]
    fn geo_underlying_object_stays_varchar_when_custom_sql_data_types_is_off() {
        let field = field_with_logical_type(
            "TEXT",
            &[
                ("extTypeName", "GEOGRAPHY"),
                ("extTypeUnderlyingType", "object"),
            ],
        );
        let settings = NumericSettings::default();
        assert_eq!(
            sql_type_from_field(&field, &settings).unwrap(),
            sql::SqlDataType::VARCHAR
        );
        assert_eq!(
            type_name_from_field(&field, &settings).unwrap(),
            "GEOGRAPHY"
        );
    }

    #[test]
    fn custom_sql_data_types_geo_without_underlying_type_falls_back_to_2004() {
        let settings = custom_sql_data_types();
        for ext_name in ["GEOGRAPHY", "GEOMETRY"] {
            let field = field_with_logical_type("TEXT", &[("extTypeName", ext_name)]);
            assert_eq!(
                sql_type_from_field(&field, &settings).unwrap(),
                sql::SqlDataType(2004),
                "{ext_name}"
            );
            assert_eq!(
                type_name_from_field(&field, &settings).unwrap(),
                ext_name,
                "{ext_name}"
            );
        }
    }

    #[test]
    fn custom_sql_data_types_binary_geometry_stays_sql_binary_and_keeps_type_name() {
        let settings = custom_sql_data_types();
        for ext_name in ["GEOMETRY", "geometry"] {
            let md = HashMap::from([
                ("logicalType".to_string(), "BINARY".to_string()),
                ("extTypeName".to_string(), ext_name.to_string()),
            ]);
            let field = Field::new("col", DataType::Binary, true).with_metadata(md);
            assert_eq!(
                sql_type_from_field(&field, &settings).unwrap(),
                sql::SqlDataType::EXT_BINARY,
                "{ext_name}"
            );
            assert_eq!(
                verbose_sql_type_from_field(&field, &settings).unwrap(),
                sql::SqlDataType::EXT_BINARY,
                "{ext_name}"
            );
            assert_eq!(
                type_name_from_field(&field, &settings).unwrap(),
                "GEOMETRY",
                "{ext_name}"
            );
        }
    }

    #[test]
    fn custom_sql_data_types_binary_geo_without_underlying_type_stays_sql_binary() {
        let settings = custom_sql_data_types();
        for ext_name in ["GEOGRAPHY", "GEOMETRY"] {
            let md = HashMap::from([
                ("logicalType".to_string(), "BINARY".to_string()),
                ("extTypeName".to_string(), ext_name.to_string()),
            ]);
            let field = Field::new("col", DataType::Binary, true).with_metadata(md);
            assert_eq!(
                sql_type_from_field(&field, &settings).unwrap(),
                sql::SqlDataType::EXT_BINARY,
                "{ext_name}"
            );
        }
    }

    #[test]
    fn custom_sql_data_types_logical_type_geography_and_geometry_report_2004() {
        let settings = custom_sql_data_types();
        for logical_type in ["GEOGRAPHY", "geometry"] {
            let field = field_with_logical_type(logical_type, &[]);
            assert_eq!(
                sql_type_from_field(&field, &settings).unwrap(),
                sql::SqlDataType(2004),
                "{logical_type}"
            );
            assert_eq!(
                verbose_sql_type_from_field(&field, &settings).unwrap(),
                sql::SqlDataType(2004),
                "{logical_type}"
            );
        }
    }

    #[test]
    fn custom_sql_data_types_keeps_geojson_geography_at_2004_and_wkb_at_sql_binary() {
        let settings = custom_sql_data_types();
        let text_md = HashMap::from([
            ("logicalType".to_string(), "TEXT".to_string()),
            ("extTypeName".to_string(), "GEOGRAPHY".to_string()),
            ("extTypeUnderlyingType".to_string(), "object".to_string()),
            (
                "conciseSqlType".to_string(),
                sql::SqlDataType::VARCHAR.0.to_string(),
            ),
        ]);
        let text_field = Field::new("col", DataType::Utf8, true).with_metadata(text_md);
        assert_eq!(
            sql_type_from_field(&text_field, &settings).unwrap(),
            sql::SqlDataType(2004)
        );
        let binary_md = HashMap::from([
            ("logicalType".to_string(), "BINARY".to_string()),
            ("extTypeName".to_string(), "GEOGRAPHY".to_string()),
            ("extTypeUnderlyingType".to_string(), "binary".to_string()),
            (
                "conciseSqlType".to_string(),
                sql::SqlDataType::EXT_BINARY.0.to_string(),
            ),
        ]);
        let binary_field = Field::new("col", DataType::Binary, true).with_metadata(binary_md);
        assert_eq!(
            sql_type_from_field(&binary_field, &settings).unwrap(),
            sql::SqlDataType::EXT_BINARY
        );
        assert_eq!(
            type_name_from_field(&binary_field, &settings).unwrap(),
            "GEOGRAPHY"
        );
    }

    #[test]
    fn custom_sql_data_types_leaves_plain_binary_and_text_unchanged() {
        let settings = custom_sql_data_types();
        let binary = Field::new("col", DataType::Binary, true).with_metadata(HashMap::from([(
            "logicalType".to_string(),
            "BINARY".to_string(),
        )]));
        assert_eq!(
            sql_type_from_field(&binary, &settings).unwrap(),
            sql::SqlDataType::EXT_BINARY
        );
        let text = field_with_logical_type("TEXT", &[]);
        assert_eq!(
            sql_type_from_field(&text, &settings).unwrap(),
            sql::SqlDataType::VARCHAR
        );
        for (logical_type, vendor_code) in [
            ("ARRAY", SQL_SF_ARRAY),
            ("OBJECT", SQL_SF_OBJECT),
            ("VARIANT", SQL_SF_VARIANT),
        ] {
            let field = field_with_logical_type(logical_type, &[]);
            assert_eq!(
                sql_type_from_field(&field, &settings).unwrap(),
                vendor_code,
                "{logical_type}"
            );
        }
    }

    #[test]
    fn file_external_type_name_preserves_variant_storage_type() {
        let field = field_with_logical_type("VARIANT", &[("extTypeName", "FILE")]);
        let settings = NumericSettings::default();
        assert_eq!(
            sql_type_from_field(&field, &settings).unwrap(),
            sql::SqlDataType::VARCHAR
        );
        assert_eq!(type_name_from_field(&field, &settings).unwrap(), "FILE");
    }

    #[test]
    fn file_external_type_stays_varchar_when_custom_sql_types_are_enabled() {
        for ext_type_name in ["FILE", "file"] {
            let field = field_with_logical_type("VARIANT", &[("extTypeName", ext_type_name)]);
            let settings = NumericSettings {
                use_custom_sql_data_types: true,
                ..NumericSettings::default()
            };
            assert_eq!(
                sql_type_from_field(&field, &settings).unwrap(),
                sql::SqlDataType::VARCHAR,
                "{ext_type_name}"
            );
            assert_eq!(
                verbose_sql_type_from_field(&field, &settings).unwrap(),
                sql::SqlDataType::VARCHAR,
                "{ext_type_name}"
            );
            assert_eq!(
                type_name_from_field(&field, &settings).unwrap(),
                "FILE",
                "{ext_type_name}"
            );
        }
    }

    #[test]
    fn invented_logical_type_maps_to_sql_varchar() {
        let field = field_with_logical_type("INTERVAL", &[]);
        assert_eq!(
            sql_type_from_field(&field, &NumericSettings::default()).unwrap(),
            sql::SqlDataType::VARCHAR
        );
    }

    #[test]
    fn empty_logical_type_still_errors() {
        let field = Field::new("col", DataType::Utf8, true);
        let err = sql_type_from_field(&field, &NumericSettings::default()).unwrap_err();
        assert!(
            matches!(err, ConversionError::IncompatibleFieldMetadata { .. }),
            "expected IncompatibleFieldMetadata for missing logicalType, got: {err}"
        );
    }

    #[test]
    fn unparseable_char_length_on_unknown_type_still_errors() {
        let field = field_with_logical_type("GEOGRAPHY", &[("charLength", "not_a_number")]);
        let err = sql_type_from_field(&field, &NumericSettings::default()).unwrap_err();
        assert!(
            matches!(err, ConversionError::FieldMetadataParsing { ref key, .. } if key == "charLength"),
            "expected FieldMetadataParsing for charLength, got: {err}"
        );
    }
}

pub fn column_size_from_field(
    field: &Field,
    numeric_settings: &NumericSettings,
) -> Result<odbc_sys::ULen, ConversionError> {
    SnowflakeFieldType::from_field(field, numeric_settings).map(|ft| ft.column_size())
}

pub fn precision_from_field(
    field: &Field,
    numeric_settings: &NumericSettings,
) -> Result<odbc_sys::ULen, ConversionError> {
    SnowflakeFieldType::from_field(field, numeric_settings).map(|ft| ft.precision())
}

pub fn decimal_digits_from_field(
    field: &Field,
    numeric_settings: &NumericSettings,
) -> Result<odbc_sys::SmallInt, ConversionError> {
    SnowflakeFieldType::from_field(field, numeric_settings).map(|ft| ft.decimal_digits())
}

pub fn type_name_from_field(
    field: &Field,
    numeric_settings: &NumericSettings,
) -> Result<&'static str, ConversionError> {
    if let Some(type_name) = field.metadata().get("extTypeName") {
        if type_name.eq_ignore_ascii_case("GEOGRAPHY") {
            return Ok("GEOGRAPHY");
        }
        if type_name.eq_ignore_ascii_case("GEOMETRY") {
            return Ok("GEOMETRY");
        }
        if type_name.eq_ignore_ascii_case("FILE") {
            return Ok("FILE");
        }
    }
    SnowflakeFieldType::from_field(field, numeric_settings).map(|ft| ft.type_name())
}

pub fn local_type_name_from_field(
    field: &Field,
    numeric_settings: &NumericSettings,
) -> Result<&'static str, ConversionError> {
    if field.metadata().contains_key("extTypeName") {
        return type_name_from_field(field, numeric_settings);
    }
    SnowflakeFieldType::from_field(field, numeric_settings).map(|ft| ft.local_type_name())
}

pub fn display_size_from_field(
    field: &Field,
    numeric_settings: &NumericSettings,
) -> Result<odbc_sys::Len, ConversionError> {
    SnowflakeFieldType::from_field(field, numeric_settings).map(|ft| ft.display_size())
}

pub fn octet_length_from_field(
    field: &Field,
    numeric_settings: &NumericSettings,
) -> Result<odbc_sys::Len, ConversionError> {
    SnowflakeFieldType::from_field(field, numeric_settings).map(|ft| ft.octet_length())
}

pub fn num_prec_radix_from_field(
    field: &Field,
    numeric_settings: &NumericSettings,
) -> Result<odbc_sys::Len, ConversionError> {
    SnowflakeFieldType::from_field(field, numeric_settings).map(|ft| ft.num_prec_radix())
}

pub fn is_unsigned_from_field(
    field: &Field,
    numeric_settings: &NumericSettings,
) -> Result<bool, ConversionError> {
    SnowflakeFieldType::from_field(field, numeric_settings).map(|ft| ft.is_unsigned())
}

pub fn is_case_sensitive_from_field(
    field: &Field,
    numeric_settings: &NumericSettings,
) -> Result<bool, ConversionError> {
    SnowflakeFieldType::from_field(field, numeric_settings).map(|ft| ft.is_case_sensitive())
}

pub fn searchable_from_field(
    field: &Field,
    numeric_settings: &NumericSettings,
) -> Result<odbc_sys::Len, ConversionError> {
    SnowflakeFieldType::from_field(field, numeric_settings).map(|ft| ft.searchable())
}

pub fn literal_prefix_from_field(
    field: &Field,
    numeric_settings: &NumericSettings,
) -> Result<&'static str, ConversionError> {
    SnowflakeFieldType::from_field(field, numeric_settings).map(|ft| ft.literal_prefix())
}

pub fn literal_suffix_from_field(
    field: &Field,
    numeric_settings: &NumericSettings,
) -> Result<&'static str, ConversionError> {
    SnowflakeFieldType::from_field(field, numeric_settings).map(|ft| ft.literal_suffix())
}

#[cfg(test)]
mod char_batch_tests {
    use super::{ColumnConverter, NumericSettings, make_converter};
    use crate::api::CDataType;
    use crate::conversion::error::ConversionError;
    use crate::conversion::traits::{Binding, BindingStrides};
    use crate::conversion::warning::Warnings;
    use arrow::array::{
        Array, ArrayRef, BinaryArray, BooleanArray, Date32Array, Decimal128Array, Float64Array,
        Int32Array, Int64Array, StructArray,
    };
    use arrow::datatypes::{DataType, Field, Fields};
    use odbc_sys as sql;
    use std::collections::HashMap;
    use std::sync::Arc;

    fn number_field(scale: &str, nullable: bool) -> Field {
        let mut md = HashMap::new();
        md.insert("logicalType".to_string(), "FIXED".to_string());
        md.insert("scale".to_string(), scale.to_string());
        md.insert("precision".to_string(), "18".to_string());
        Field::new("c", DataType::Int64, nullable).with_metadata(md)
    }

    fn decimal_field(precision: u8, scale: i8, nullable: bool) -> Field {
        let mut md = HashMap::new();
        md.insert("logicalType".to_string(), "FIXED".to_string());
        md.insert("scale".to_string(), (scale as i64).to_string());
        md.insert("precision".to_string(), (precision as i64).to_string());
        Field::new("c", DataType::Decimal128(precision, scale), nullable).with_metadata(md)
    }

    fn boolean_field(nullable: bool) -> Field {
        let mut md = HashMap::new();
        md.insert("logicalType".to_string(), "BOOLEAN".to_string());
        Field::new("c", DataType::Boolean, nullable).with_metadata(md)
    }

    fn binary_field(nullable: bool) -> Field {
        let mut md = HashMap::new();
        md.insert("logicalType".to_string(), "BINARY".to_string());
        md.insert("byteLength".to_string(), "64".to_string());
        Field::new("c", DataType::Binary, nullable).with_metadata(md)
    }

    fn date_field(nullable: bool) -> Field {
        let mut md = HashMap::new();
        md.insert("logicalType".to_string(), "DATE".to_string());
        Field::new("c", DataType::Date32, nullable).with_metadata(md)
    }

    fn time_field(scale: &str, arrow_type: DataType, nullable: bool) -> Field {
        let mut md = HashMap::new();
        md.insert("logicalType".to_string(), "TIME".to_string());
        md.insert("scale".to_string(), scale.to_string());
        Field::new("c", arrow_type, nullable).with_metadata(md)
    }

    fn timestamp_field(logical: &str, scale: &str, nullable: bool) -> Field {
        let mut md = HashMap::new();
        md.insert("logicalType".to_string(), logical.to_string());
        md.insert("scale".to_string(), scale.to_string());
        // Flat Int64 (scaled epoch) encoding — the form the batched kernel reads.
        Field::new("c", DataType::Int64, nullable).with_metadata(md)
    }

    fn timestamp_struct_field(logical_type: &str, data_type: DataType) -> Field {
        let mut md = HashMap::new();
        md.insert("logicalType".to_string(), logical_type.to_string());
        md.insert("scale".to_string(), "9".to_string());
        Field::new("c", data_type, true).with_metadata(md)
    }

    fn real_field(nullable: bool) -> Field {
        let mut md = HashMap::new();
        md.insert("logicalType".to_string(), "REAL".to_string());
        Field::new("c", DataType::Float64, nullable).with_metadata(md)
    }

    /// TIMESTAMP_TZ arrives as a `Struct` (the only layout Snowflake sends), so
    /// the field's Arrow type is `Struct` — this is what routes the TZ arm to
    /// the batched struct kernel rather than the never-taken flat-`Int64` branch.
    /// Scale 0-5 uses the 2-column `{epoch: Int64, tz_offset_min: Int32}` layout.
    fn timestamp_tz_field(scale: &str, nullable: bool) -> Field {
        let children = Fields::from(vec![
            Field::new("epoch", DataType::Int64, true),
            Field::new("tz_offset", DataType::Int32, true),
        ]);
        let mut md = HashMap::new();
        md.insert("logicalType".to_string(), "TIMESTAMP_TZ".to_string());
        md.insert("scale".to_string(), scale.to_string());
        Field::new("c", DataType::Struct(children), nullable).with_metadata(md)
    }

    /// Build a 2-column TIMESTAMP_TZ `StructArray`. Each row is
    /// `Some((scaled_epoch, offset_minutes))` or `None` (a null struct row).
    /// The wire offset column is pre-biased by +1440 (as Snowflake sends it),
    /// mirroring `read_struct_timestamp_tz`'s de-bias.
    fn tz_struct_array(rows: &[Option<(i64, i32)>]) -> StructArray {
        let epochs: Vec<Option<i64>> = rows.iter().map(|r| r.map(|(e, _)| e)).collect();
        let offsets: Vec<Option<i32>> = rows.iter().map(|r| r.map(|(_, o)| o + 1440)).collect();
        let valid: Vec<bool> = rows.iter().map(|r| r.is_some()).collect();
        let epoch_col: ArrayRef = Arc::new(Int64Array::from(epochs));
        let offset_col: ArrayRef = Arc::new(Int32Array::from(offsets));
        let fields: Fields = vec![
            Arc::new(Field::new("epoch", DataType::Int64, true)),
            Arc::new(Field::new("tz_offset", DataType::Int32, true)),
        ]
        .into();
        StructArray::new(fields, vec![epoch_col, offset_col], Some(valid.into()))
    }

    fn base(buf: &mut [u8], inds: &mut [sql::Len], cell: usize) -> Binding {
        Binding {
            target_type: CDataType::Char,
            target_value_ptr: buf.as_mut_ptr() as sql::Pointer,
            buffer_length: cell as sql::Len,
            octet_length_ptr: inds.as_mut_ptr(),
            indicator_ptr: inds.as_mut_ptr(),
            ..Default::default()
        }
    }

    /// Reference per-cell run, identical to `per_cell_convert_range`, using the
    /// wrapper's `convert_arrow_value` (which delegates to the generic converter).
    fn per_cell(
        conv: &dyn ColumnConverter,
        arr: &dyn arrow::array::Array,
        cell: usize,
        buf: &mut [u8],
        inds: &mut [sql::Len],
    ) -> Vec<Result<Warnings, ConversionError>> {
        let n = arr.len();
        let b = base(buf, inds, cell);
        let strides = BindingStrides {
            bind_type: 0,
            bind_offset: 0,
        };
        let mut outs: Vec<Result<Warnings, ConversionError>> =
            (0..n).map(|_| Ok(Vec::new())).collect();
        for (i, slot) in outs.iter_mut().enumerate() {
            if slot.is_err() {
                continue;
            }
            let rb = strides.for_row(&b, i).unwrap();
            match conv.convert_arrow_value(arr, i, &rb, &mut None) {
                Ok(w) => {
                    if !w.is_empty()
                        && let Ok(e) = slot
                    {
                        e.extend(w);
                    }
                }
                Err(e) => *slot = Err(e),
            }
        }
        outs
    }

    fn batched(
        conv: &dyn ColumnConverter,
        arr: &dyn arrow::array::Array,
        cell: usize,
        buf: &mut [u8],
        inds: &mut [sql::Len],
    ) -> Vec<Result<Warnings, ConversionError>> {
        let n = arr.len();
        let b = base(buf, inds, cell);
        let mut outs: Vec<Result<Warnings, ConversionError>> =
            (0..n).map(|_| Ok(Vec::new())).collect();
        conv.convert_arrow_range(
            arr,
            0..n,
            &b,
            0,
            BindingStrides {
                bind_type: 0,
                bind_offset: 0,
            },
            &mut outs,
        );
        outs
    }

    fn scrub(s: &str) -> String {
        // drop snafu `Location { .. }` spans so error comparison ignores capture site
        let mut out = String::new();
        let mut rest = s;
        while let Some(pos) = rest.find("Location {") {
            out.push_str(&rest[..pos]);
            rest = &rest[pos..];
            match rest.find('}') {
                Some(end) => rest = &rest[end + 1..],
                None => break,
            }
        }
        out.push_str(rest);
        out
    }

    fn assert_equiv_with_converter(
        conv: &dyn ColumnConverter,
        arr: &dyn arrow::array::Array,
        cell: usize,
    ) {
        let n = arr.len();
        let (mut bp, mut ip) = (vec![0xAAu8; n * cell], vec![-9 as sql::Len; n]);
        let (mut bb, mut ib) = (vec![0xAAu8; n * cell], vec![-9 as sql::Len; n]);
        let op = per_cell(conv, arr, cell, &mut bp, &mut ip);
        let ob = batched(conv, arr, cell, &mut bb, &mut ib);
        assert_eq!(bp, bb, "value buffers differ");
        assert_eq!(ip, ib, "indicators differ");
        for (i, (a, b)) in op.iter().zip(ob.iter()).enumerate() {
            assert_eq!(
                scrub(&format!("{a:?}")),
                scrub(&format!("{b:?}")),
                "output {i}"
            );
        }
    }

    fn assert_equiv(field: &Field, arr: &dyn arrow::array::Array, cell: usize) {
        let conv = make_converter(field, &NumericSettings::default()).unwrap();
        assert_equiv_with_converter(conv.as_ref(), arr, cell);
    }

    #[test]
    fn batched_matches_per_cell_nullable_with_nulls_negatives_and_truncation() {
        let arr = Int64Array::from(vec![
            Some(0),
            Some(101),
            Some(-4599),
            Some(12345),
            None,
            Some(99_999_999_999), // 12 chars formatted -> truncates in an 8-byte cell -> 22003
            Some(7),
        ]);
        assert_equiv(&number_field("2", true), &arr, 8);
        // wide cell: no truncation, exercises the pure fast path
        assert_equiv(&number_field("2", true), &arr, 64);
        // scale 0
        assert_equiv(&number_field("0", true), &arr, 64);
    }

    #[test]
    fn batched_matches_per_cell_non_nullable_no_nulls() {
        let arr = Int64Array::from(vec![0, 5, -12, 6789, 250]);
        assert_equiv(&number_field("2", false), &arr, 64);
    }

    #[test]
    fn batched_matches_per_cell_decimal128() {
        // Decimal128 is a real Snowflake NUMBER representation and is also wired
        // through the batched converter (Decimal128Type). Verify byte-identity
        // to the generic path, including the truncation/overflow branch.
        let arr = Decimal128Array::from(vec![
            Some(0i128),
            Some(101),
            Some(-4599),
            Some(1_234_567_890_123_456i128),
            None,
            Some(7),
        ])
        .with_precision_and_scale(38, 2)
        .unwrap();
        assert_equiv(&decimal_field(38, 2, true), &arr, 64);
        // small cell -> exercises truncation + whole-digits 22003 error path
        assert_equiv(&decimal_field(38, 2, true), &arr, 8);
    }

    #[test]
    fn batched_matches_per_cell_binary_with_nulls_and_truncation() {
        let arr = BinaryArray::from(vec![
            Some(&b""[..]),
            Some(&b"\x00\x01\xAB\xFF"[..]),
            None,
            Some(&b"Snowflake"[..]),
        ]);
        assert_equiv(&binary_field(true), &arr, 64);
        // Odd payload capacity exercises truncation midway through a byte.
        assert_equiv(&binary_field(true), &arr, 6);
        // A one-byte cell can only hold the NUL terminator.
        assert_equiv(&binary_field(true), &arr, 1);
    }

    /// Independent oracle: assert the batched path writes the exact bytes,
    /// NUL terminator, and indicators for known inputs — not just parity with
    /// the per-cell path. An equivalence-only test would pass even if a bug
    /// shared by both paths produced wrong-but-identical output.
    #[test]
    fn batched_writes_expected_text_indicators_and_nul() {
        let arr = Int64Array::from(vec![Some(0), Some(101), Some(-4599), None, Some(250)]);
        let conv = make_converter(&number_field("2", true), &NumericSettings::default()).unwrap();
        let cell = 16;
        let n = arr.len();
        let (mut buf, mut inds) = (vec![0xAAu8; n * cell], vec![-9 as sql::Len; n]);
        let outs = batched(conv.as_ref(), &arr, cell, &mut buf, &mut inds);

        // scale 2: value/100 with two fractional digits.
        let expected = ["0.00", "1.01", "-45.99", "", "2.50"];
        for (i, exp) in expected.iter().enumerate() {
            if arr.is_null(i) {
                assert_eq!(inds[i], -1, "row {i}: null cell must set SQL_NULL_DATA");
                continue;
            }
            let cell_bytes = &buf[i * cell..(i + 1) * cell];
            assert_eq!(&cell_bytes[..exp.len()], exp.as_bytes(), "row {i} text");
            assert_eq!(cell_bytes[exp.len()], 0, "row {i} NUL terminator");
            assert_eq!(inds[i], exp.len() as sql::Len, "row {i} indicator");
            assert!(
                outs[i].as_ref().unwrap().is_empty(),
                "row {i} unexpected warnings"
            );
        }
    }

    /// A non-nullable column that unexpectedly carries a null must be declined
    /// (return `false`) so the caller falls back to the generic per-cell path,
    /// rather than the batched path inventing a null indicator.
    #[test]
    fn batched_declines_non_nullable_column_carrying_nulls() {
        use arrow::datatypes::Int64Type;
        let arr = Int64Array::from(vec![Some(1), None, Some(3)]);
        let cell = 16;
        let n = arr.len();
        let (mut buf, mut inds) = (vec![0u8; n * cell], vec![0 as sql::Len; n]);
        let b = base(&mut buf, &mut inds, cell);
        let mut outs: Vec<Result<Warnings, ConversionError>> =
            (0..n).map(|_| Ok(Vec::new())).collect();
        let took = crate::conversion::batch::convert_char_range(
            &crate::conversion::number::NumberCharKernel::<Int64Type> {
                scale: 2,
                _phantom: std::marker::PhantomData,
            },
            false, // non-nullable
            &arr,
            0..n,
            &b,
            0,
            BindingStrides {
                bind_type: 0,
                bind_offset: 0,
            },
            &mut outs,
        );
        assert!(
            !took,
            "must decline so the caller falls back to the generic path"
        );
    }

    /// A first-row binding-pointer overflow must be declined so overflow is
    /// still reported per row by the generic path, exactly as before.
    #[test]
    fn batched_declines_on_first_row_stride_overflow() {
        use arrow::datatypes::Int64Type;
        let arr = Int64Array::from(vec![Some(1), Some(2)]);
        let cell = 16;
        let n = arr.len();
        let (mut buf, mut inds) = (vec![0u8; n * cell], vec![0 as sql::Len; n]);
        let b = base(&mut buf, &mut inds, cell);
        let mut outs: Vec<Result<Warnings, ConversionError>> =
            (0..n).map(|_| Ok(Vec::new())).collect();
        // Row-wise stride of usize::MAX with a non-zero start row overflows the
        // very first `for_row` pointer computation.
        let took = crate::conversion::batch::convert_char_range(
            &crate::conversion::number::NumberCharKernel::<Int64Type> {
                scale: 2,
                _phantom: std::marker::PhantomData,
            },
            true,
            &arr,
            0..n,
            &b,
            2, // out_row_start: 2 * usize::MAX overflows
            BindingStrides {
                bind_type: usize::MAX,
                bind_offset: 0,
            },
            &mut outs,
        );
        assert!(!took, "first-row stride overflow must decline");
    }

    /// `out_row_start != 0` (a mid-block sub-range) must offset where each row
    /// lands: range row `k` writes to bound slot `out_row_start + k`, leaving
    /// earlier slots untouched.
    #[test]
    fn batched_honors_out_row_start_offset() {
        use arrow::datatypes::Int64Type;
        let arr = Int64Array::from(vec![Some(11), Some(22)]);
        let cell = 8;
        let slots = 4;
        let (mut buf, mut inds) = (vec![0xAAu8; slots * cell], vec![-9 as sql::Len; slots]);
        let b = base(&mut buf, &mut inds, cell);
        let n = arr.len();
        let mut outs: Vec<Result<Warnings, ConversionError>> =
            (0..n).map(|_| Ok(Vec::new())).collect();
        let took = crate::conversion::batch::convert_char_range(
            &crate::conversion::number::NumberCharKernel::<Int64Type> {
                scale: 0, // scale 0
                _phantom: std::marker::PhantomData,
            },
            true,
            &arr,
            0..n,
            &b,
            2, // out_row_start
            BindingStrides {
                bind_type: 0,
                bind_offset: 0,
            },
            &mut outs,
        );
        assert!(took);
        // Rows landed at slots 2 and 3.
        assert_eq!(&buf[2 * cell..2 * cell + 2], b"11");
        assert_eq!(&buf[3 * cell..3 * cell + 2], b"22");
        assert_eq!(inds[2], 2);
        assert_eq!(inds[3], 2);
        // Slots before out_row_start are untouched.
        assert!(
            buf[0..2 * cell].iter().all(|&x| x == 0xAA),
            "slots before out_row_start must be untouched"
        );
    }

    /// A row already carrying an error (as an earlier column in the same
    /// segment would leave it) must be skipped, not overwritten — the batched
    /// path preserves the "first error aborts the row" contract.
    #[test]
    fn batched_skips_rows_already_in_error() {
        use arrow::datatypes::Int64Type;
        let arr = Int64Array::from(vec![Some(1), Some(2), Some(3)]);
        let cell = 16;
        let n = arr.len();
        let (mut buf, mut inds) = (vec![0xAAu8; n * cell], vec![-9 as sql::Len; n]);
        let b = base(&mut buf, &mut inds, cell);
        let mut outs: Vec<Result<Warnings, ConversionError>> =
            (0..n).map(|_| Ok(Vec::new())).collect();
        // Pre-seed row 1 with an error, as an earlier column would.
        outs[1] = Err(crate::conversion::error::MissingFieldMetadataSnafu {
            key: "x".to_string(),
            field_name: "c".to_string(),
        }
        .build());

        let took = crate::conversion::batch::convert_char_range(
            &crate::conversion::number::NumberCharKernel::<Int64Type> {
                scale: 0,
                _phantom: std::marker::PhantomData,
            },
            true,
            &arr,
            0..n,
            &b,
            0,
            BindingStrides {
                bind_type: 0,
                bind_offset: 0,
            },
            &mut outs,
        );
        assert!(took);
        assert!(outs[1].is_err(), "pre-existing error must be preserved");
        // The errored row's buffer slot is left untouched, neighbors converted.
        assert!(
            buf[cell..2 * cell].iter().all(|&x| x == 0xAA),
            "errored row buffer must be untouched"
        );
        assert_eq!(&buf[0..1], b"1");
        assert_eq!(&buf[2 * cell..2 * cell + 1], b"3");
    }

    fn assert_declines_non_nullable_with_nulls<K: crate::conversion::batch::CharKernel>(
        kernel: &K,
        arr: &K::Array,
    ) {
        let cell = 16;
        let n = arr.len();
        let (mut buf, mut inds) = (vec![0u8; n * cell], vec![0 as sql::Len; n]);
        let b = base(&mut buf, &mut inds, cell);
        let mut outs: Vec<Result<Warnings, ConversionError>> =
            (0..n).map(|_| Ok(Vec::new())).collect();
        let took = crate::conversion::batch::convert_char_range(
            kernel,
            false,
            arr,
            0..n,
            &b,
            0,
            BindingStrides {
                bind_type: 0,
                bind_offset: 0,
            },
            &mut outs,
        );
        assert!(
            !took,
            "must decline so the caller falls back to the generic path"
        );
    }

    fn assert_declines_first_row_stride_overflow<K: crate::conversion::batch::CharKernel>(
        kernel: &K,
        arr: &K::Array,
    ) {
        let cell = 16;
        let n = arr.len();
        let (mut buf, mut inds) = (vec![0u8; n * cell], vec![0 as sql::Len; n]);
        let b = base(&mut buf, &mut inds, cell);
        let mut outs: Vec<Result<Warnings, ConversionError>> =
            (0..n).map(|_| Ok(Vec::new())).collect();
        let took = crate::conversion::batch::convert_char_range(
            kernel,
            true,
            arr,
            0..n,
            &b,
            2,
            BindingStrides {
                bind_type: usize::MAX,
                bind_offset: 0,
            },
            &mut outs,
        );
        assert!(!took, "first-row stride overflow must decline");
    }

    // ---- BOOLEAN --------------------------------------------------------

    #[test]
    fn batched_matches_per_cell_boolean() {
        let arr = BooleanArray::from(vec![Some(true), Some(false), None, Some(true)]);
        assert_equiv(&boolean_field(true), &arr, 8);
        // tiny 1-byte cell: "1"/"0" is a single byte, so the NUL terminator has
        // no room -> 22003 truncation on every non-null row; both paths agree.
        assert_equiv(&boolean_field(true), &arr, 1);
        let arr_nn = BooleanArray::from(vec![true, false, true]);
        assert_equiv(&boolean_field(false), &arr_nn, 8);
    }

    #[test]
    fn boolean_direct_writer_shared_octet_and_indicator_pointer_ends_at_length() {
        let arr = BooleanArray::from(vec![true, false]);
        let conv = make_converter(&boolean_field(false), &NumericSettings::default()).unwrap();
        let cell = 8;
        let n = arr.len();
        let (mut buf, mut inds) = (vec![0xAAu8; n * cell], vec![-9 as sql::Len; n]);
        let outs = batched(conv.as_ref(), &arr, cell, &mut buf, &mut inds);

        for out in &outs {
            assert!(out.is_ok());
        }
        assert_eq!(&buf[0..2], b"1\0");
        assert_eq!(inds[0], 1);
        assert_eq!(&buf[cell..cell + 2], b"0\0");
        assert_eq!(inds[1], 1);
    }

    #[test]
    fn boolean_direct_writer_null_cell_sets_sql_null_data_and_leaves_value_untouched() {
        let arr = BooleanArray::from(vec![Some(true), None, Some(false)]);
        let conv = make_converter(&boolean_field(true), &NumericSettings::default()).unwrap();
        let cell = 8;
        let n = arr.len();
        let (mut buf, mut inds) = (vec![0xAAu8; n * cell], vec![-9 as sql::Len; n]);
        let outs = batched(conv.as_ref(), &arr, cell, &mut buf, &mut inds);

        assert!(outs[1].is_ok());
        assert_eq!(inds[1], crate::api::SQL_NULL_DATA);
        assert_eq!(
            &buf[cell..cell + 2],
            [0xAA, 0xAA],
            "null cell value bytes must be untouched"
        );
    }

    #[test]
    fn batched_declines_boolean_non_nullable_with_nulls() {
        let arr = BooleanArray::from(vec![Some(true), None, Some(false)]);
        assert_declines_non_nullable_with_nulls(
            &crate::conversion::boolean::BooleanCharKernel,
            &arr,
        );
    }

    #[test]
    fn batched_declines_boolean_on_first_row_stride_overflow() {
        let arr = BooleanArray::from(vec![true, false]);
        assert_declines_first_row_stride_overflow(
            &crate::conversion::boolean::BooleanCharKernel,
            &arr,
        );
    }

    #[test]
    fn boolean_direct_writer_honors_row_stride_offset_and_existing_errors() {
        #[repr(C)]
        struct Row {
            value: [u8; 2],
            octet_length: sql::Len,
            indicator: sql::Len,
        }

        let arr = BooleanArray::from(vec![true, false, true]);
        let conv = make_converter(&boolean_field(false), &NumericSettings::default()).unwrap();
        let mut rows: Vec<Row> = (0..4)
            .map(|_| Row {
                value: [0xAA; 2],
                octet_length: -9,
                indicator: -9,
            })
            .collect();
        let binding = Binding {
            target_type: CDataType::Char,
            target_value_ptr: rows[0].value.as_mut_ptr() as sql::Pointer,
            buffer_length: 2,
            octet_length_ptr: &mut rows[0].octet_length,
            indicator_ptr: &mut rows[0].indicator,
            ..Default::default()
        };
        let mut outputs: Vec<Result<Warnings, ConversionError>> =
            (0..arr.len()).map(|_| Ok(Vec::new())).collect();
        outputs[0] = Err(crate::conversion::error::MissingFieldMetadataSnafu {
            key: "existing".to_string(),
            field_name: "earlier_column".to_string(),
        }
        .build());

        conv.convert_arrow_range(
            &arr,
            0..arr.len(),
            &binding,
            1,
            BindingStrides {
                bind_type: std::mem::size_of::<Row>(),
                bind_offset: 0,
            },
            &mut outputs,
        );

        assert_eq!(rows[0].value, [0xAA; 2]);
        assert_eq!(rows[1].value, [0xAA; 2]);
        assert_eq!(rows[1].octet_length, -9);
        assert_eq!(rows[1].indicator, -9);
        assert!(outputs[0].is_err());
        assert_eq!(rows[2].value, *b"0\0");
        assert_eq!(rows[2].octet_length, 1);
        assert_eq!(rows[2].indicator, 0);
        assert_eq!(rows[3].value, *b"1\0");
        assert_eq!(rows[3].octet_length, 1);
        assert_eq!(rows[3].indicator, 0);
    }

    // ---- DATE -----------------------------------------------------------

    fn days_since_epoch(year: i32, month: u32, day: u32) -> i32 {
        use chrono::NaiveDate;
        let epoch = NaiveDate::from_ymd_opt(1970, 1, 1).unwrap();
        let target = NaiveDate::from_ymd_opt(year, month, day).unwrap();
        (target - epoch).num_days() as i32
    }

    #[test]
    fn batched_matches_per_cell_date() {
        let arr = Date32Array::from(vec![
            Some(days_since_epoch(2026, 4, 12)),
            Some(days_since_epoch(1, 1, 1)),
            None,
            Some(days_since_epoch(9999, 12, 31)),
            Some(0), // 1970-01-01
        ]);
        assert_equiv(&date_field(true), &arr, 16);
        // cell < 11 -> pre-write buffer guard fires identically on both paths.
        assert_equiv(&date_field(true), &arr, 8);
    }

    #[test]
    fn batched_matches_per_cell_date_out_of_sql_range() {
        // A day count whose year is < 1 must surface DatetimeOutOfSqlRange
        // (22008) from validate on both paths.
        let arr = Date32Array::from(vec![Some(days_since_epoch(1, 1, 1) - 1), Some(0)]);
        assert_equiv(&date_field(true), &arr, 16);
    }

    #[test]
    fn batched_declines_date_non_nullable_with_nulls() {
        let arr = Date32Array::from(vec![Some(0), None, Some(1)]);
        assert_declines_non_nullable_with_nulls(&crate::conversion::date::DateCharKernel, &arr);
    }

    #[test]
    fn batched_declines_date_on_first_row_stride_overflow() {
        let arr = Date32Array::from(vec![Some(0), Some(1)]);
        assert_declines_first_row_stride_overflow(&crate::conversion::date::DateCharKernel, &arr);
    }

    // ---- TIME -----------------------------------------------------------

    #[test]
    fn batched_matches_per_cell_time_int64() {
        // scale 9: raw = seconds*1e9 + nanos.
        let s = 1_000_000_000i64;
        let arr = Int64Array::from(vec![
            Some(0),                      // 00:00:00
            Some(3661 * s + 123_456_789), // 01:01:01.123456789
            None,
            Some(86_399 * s),               // 23:59:59
            Some(45_015 * s + 900_000_000), // 12:30:15.9
        ]);
        assert_equiv(&time_field("9", DataType::Int64, true), &arr, 32);
        // cell < 9 -> pre-write buffer guard fires identically.
        assert_equiv(&time_field("9", DataType::Int64, true), &arr, 8);
    }

    #[test]
    fn batched_matches_per_cell_time_int32() {
        // scale 0 fits in Int32: raw = seconds.
        let arr = Int32Array::from(vec![Some(0), Some(3661), None, Some(86_399)]);
        assert_equiv(&time_field("0", DataType::Int32, true), &arr, 32);
        let arr_nn = Int32Array::from(vec![0, 3661, 86_399]);
        assert_equiv(&time_field("0", DataType::Int32, false), &arr_nn, 32);
    }

    #[test]
    fn batched_matches_per_cell_time_decode_failure() {
        let negative = Int64Array::from(vec![Some(0), Some(-1)]);
        assert_equiv(&time_field("9", DataType::Int64, true), &negative, 32);

        let bad_scale = Int64Array::from(vec![Some(0)]);
        assert_equiv(&time_field("10", DataType::Int64, true), &bad_scale, 32);

        let overflow = Int32Array::from(vec![Some(0), Some(86_400)]);
        assert_equiv(&time_field("0", DataType::Int32, true), &overflow, 32);
    }

    #[test]
    fn batched_declines_time_non_nullable_with_nulls() {
        use arrow::datatypes::Int64Type;
        let arr = Int64Array::from(vec![Some(0), None, Some(3_661_000_000_000)]);
        assert_declines_non_nullable_with_nulls(
            &crate::conversion::time::TimeCharKernel::<Int64Type> {
                scale: 9,
                _phantom: std::marker::PhantomData,
            },
            &arr,
        );
    }

    #[test]
    fn batched_declines_time_on_first_row_stride_overflow() {
        use arrow::datatypes::Int64Type;
        let arr = Int64Array::from(vec![Some(0), Some(3_661_000_000_000)]);
        assert_declines_first_row_stride_overflow(
            &crate::conversion::time::TimeCharKernel::<Int64Type> {
                scale: 9,
                _phantom: std::marker::PhantomData,
            },
            &arr,
        );
    }

    // ---- TIMESTAMP_NTZ / _LTZ ------------------------------------------

    #[test]
    fn batched_matches_per_cell_timestamp_ntz() {
        // scale 0 -> raw is epoch seconds.
        let arr = Int64Array::from(vec![
            Some(0),             // 1970-01-01 00:00:00
            Some(1_767_225_600), // 2026-01-01 00:00:00
            None,
            Some(-62_135_596_800), // 0001-01-01 00:00:00 (SQL lower bound)
        ]);
        assert_equiv(&timestamp_field("TIMESTAMP_NTZ", "0", true), &arr, 32);
        // cell < 20 -> pre-write buffer guard fires identically.
        assert_equiv(&timestamp_field("TIMESTAMP_NTZ", "0", true), &arr, 16);
    }

    #[test]
    fn batched_matches_per_cell_timestamp_ltz_with_fraction() {
        // scale 3 -> raw is epoch millis; exercises the fractional render.
        let arr = Int64Array::from(vec![
            Some(1_767_225_600_123), // 2026-01-01 00:00:00.123
            None,
            Some(0),
        ]);
        assert_equiv(&timestamp_field("TIMESTAMP_LTZ", "3", true), &arr, 32);
    }

    #[test]
    fn batched_matches_per_cell_timestamp_out_of_sql_range() {
        // An epoch far beyond year 9999 must surface DatetimeOutOfSqlRange
        // (22008) from check_sql_year on both paths.
        let arr = Int64Array::from(vec![Some(300_000_000_000i64), Some(0)]);
        assert_equiv(&timestamp_field("TIMESTAMP_NTZ", "0", true), &arr, 32);
    }

    #[test]
    fn batched_declines_timestamp_non_nullable_with_nulls() {
        let arr = Int64Array::from(vec![Some(0), None, Some(1_767_225_600)]);
        assert_declines_non_nullable_with_nulls(
            &crate::conversion::timestamp::TimestampCharKernel { scale: 0 },
            &arr,
        );
    }

    #[test]
    fn batched_declines_timestamp_on_first_row_stride_overflow() {
        let arr = Int64Array::from(vec![Some(0), Some(1_767_225_600)]);
        assert_declines_first_row_stride_overflow(
            &crate::conversion::timestamp::TimestampCharKernel { scale: 0 },
            &arr,
        );
    }

    fn ntz_ltz_struct_field(logical: &str, nullable: bool) -> Field {
        let children = Fields::from(vec![
            Field::new("epoch", DataType::Int64, true),
            Field::new("fraction", DataType::Int32, true),
        ]);
        let mut md = HashMap::new();
        md.insert("logicalType".to_string(), logical.to_string());
        md.insert("scale".to_string(), "9".to_string());
        Field::new("c", DataType::Struct(children), nullable).with_metadata(md)
    }

    fn ntz_struct_array(rows: &[Option<(i64, i32)>]) -> StructArray {
        let epochs: Vec<Option<i64>> = rows.iter().map(|r| r.map(|(e, _)| e)).collect();
        let fractions: Vec<Option<i32>> = rows.iter().map(|r| r.map(|(_, f)| f)).collect();
        let valid: Vec<bool> = rows.iter().map(|r| r.is_some()).collect();
        let epoch_col: ArrayRef = Arc::new(Int64Array::from(epochs));
        let fraction_col: ArrayRef = Arc::new(Int32Array::from(fractions));
        let fields: Fields = vec![
            Arc::new(Field::new("epoch", DataType::Int64, true)),
            Arc::new(Field::new("fraction", DataType::Int32, true)),
        ]
        .into();
        StructArray::new(fields, vec![epoch_col, fraction_col], Some(valid.into()))
    }

    #[test]
    fn batched_matches_per_cell_timestamp_ntz_struct_encoded() {
        let arr = ntz_struct_array(&[
            Some((0, 0)),
            Some((1_767_225_600, 123_000_000)),
            None,
            Some((-62_135_596_800, 0)),
        ]);
        assert_equiv(&ntz_ltz_struct_field("TIMESTAMP_NTZ", true), &arr, 32);
    }

    #[test]
    fn batched_matches_per_cell_timestamp_ltz_struct_encoded() {
        let arr = ntz_struct_array(&[
            Some((0, 0)),
            Some((1_767_225_600, 123_000_000)),
            None,
            Some((-62_135_596_800, 0)),
        ]);
        assert_equiv(&ntz_ltz_struct_field("TIMESTAMP_LTZ", true), &arr, 32);
    }

    // ---- REAL -----------------------------------------------------------

    #[test]
    fn batched_matches_per_cell_real() {
        let arr = Float64Array::from(vec![
            Some(0.0),
            Some(-0.0),
            Some(1.0),
            Some(-12345.6789),
            None,
            Some(0.1),
            Some(f64::INFINITY),
            Some(f64::NEG_INFINITY),
            Some(f64::NAN),
        ]);
        // wide cell: full Display output, exercises the fast path.
        assert_equiv(&real_field(true), &arr, 64);
        let arr_nn = Float64Array::from(vec![0.0, 1.5, -2.5, 1e20]);
        assert_equiv(&real_field(false), &arr_nn, 64);
    }

    #[test]
    fn batched_matches_per_cell_real_whole_digit_overflow() {
        // A value whose whole-digit part cannot fit the cell must surface the
        // 22003 NumericValueOutOfRange on both paths (not a silent truncation).
        let arr = Float64Array::from(vec![Some(123_456_789.0), Some(1.0)]);
        assert_equiv(&real_field(true), &arr, 4);
    }

    #[test]
    fn batched_matches_per_cell_real_fractional_truncation_no_overflow() {
        let arr = Float64Array::from(vec![Some(1.234_567_89), Some(-2.987_654_321)]);
        assert_equiv(&real_field(true), &arr, 4);
    }

    #[test]
    fn batched_declines_real_non_nullable_with_nulls() {
        let arr = Float64Array::from(vec![Some(1.0), None, Some(3.0)]);
        assert_declines_non_nullable_with_nulls(&crate::conversion::real::RealCharKernel, &arr);
    }

    #[test]
    fn batched_declines_real_on_first_row_stride_overflow() {
        let arr = Float64Array::from(vec![Some(1.0), Some(2.0)]);
        assert_declines_first_row_stride_overflow(&crate::conversion::real::RealCharKernel, &arr);
    }

    // ---- TIMESTAMP_TZ ---------------------------------------------------
    //
    // TZ is the only kernel whose `Array` is a `StructArray` (not a flat
    // primitive), so these tests exercise the struct-encoded batched path —
    // the layout Snowflake actually sends. `NumericSettings::tz_offset_format()`
    // is hard-wired to `None`, so `make_converter` can only build the kernel in
    // its bare-UTC ("Mode None") rendering; `tz_kernel_converter` below
    // constructs the `Some(fmt)` offset-suffix pairing directly (bypassing
    // `make_converter`) so that rendering gets the same per-cell/batched
    // equivalence coverage as the reachable production path.

    fn tz_kernel_converter(
        scale: u32,
        tz_offset_format: Option<crate::conversion::timestamp::TzOffsetFormat>,
        nullable: bool,
    ) -> Box<dyn ColumnConverter> {
        let snowflake_type = crate::conversion::timestamp::SnowflakeTimestampTz {
            scale,
            tz_offset_format,
        };
        let inner: Box<dyn ColumnConverter> = if nullable {
            Box::new(crate::conversion::Converter {
                snowflake_type: crate::conversion::nullable::Nullable {
                    value: snowflake_type,
                },
                _phantom: std::marker::PhantomData::<fn() -> StructArray>,
            })
        } else {
            Box::new(crate::conversion::Converter {
                snowflake_type,
                _phantom: std::marker::PhantomData::<fn() -> StructArray>,
            })
        };
        Box::new(crate::conversion::batch::CharBatchConverter {
            inner,
            kernel: crate::conversion::timestamp::TimestampTzCharKernel {
                scale,
                tz_offset_format,
            },
            nullable,
        })
    }

    #[test]
    fn batched_matches_per_cell_timestamp_tz_with_offset_suffix() {
        let arr = tz_struct_array(&[
            Some((0, 0)),
            Some((1_767_225_600, 330)),
            None,
            Some((-62_135_596_800, -480)),
        ]);
        let conv = tz_kernel_converter(
            0,
            Some(crate::conversion::timestamp::TzOffsetFormat::Colon),
            true,
        );
        assert_equiv_with_converter(conv.as_ref(), &arr, 32);
    }

    #[test]
    fn batched_matches_per_cell_timestamp_tz() {
        // scale 0 -> epoch seconds. Offsets are ignored in the bare-UTC render
        // (both paths format `value.utc`), but a non-zero offset is included to
        // prove the de-bias + drop is identical on both sides.
        let arr = tz_struct_array(&[
            Some((0, 0)),                  // 1970-01-01 00:00:00
            Some((1_767_225_600, 330)),    // 2026-01-01 00:00:00 UTC (offset +05:30 dropped)
            None,                          // null struct row
            Some((-62_135_596_800, -480)), // 0001-01-01 00:00:00 (SQL lower bound)
        ]);
        assert_equiv(&timestamp_tz_field("0", true), &arr, 32);
        // cell < 20 -> pre-write buffer guard fires identically on both paths.
        assert_equiv(&timestamp_tz_field("0", true), &arr, 16);
    }

    #[test]
    fn batched_matches_per_cell_timestamp_tz_non_nullable() {
        let arr = tz_struct_array(&[Some((0, 0)), Some((1_767_225_600, -120))]);
        assert_equiv(&timestamp_tz_field("0", false), &arr, 32);
    }

    #[test]
    fn batched_matches_per_cell_timestamp_tz_out_of_sql_range() {
        // An epoch far beyond year 9999 must surface DatetimeOutOfSqlRange
        // (22008) from check_sql_year on both paths.
        let arr = tz_struct_array(&[Some((300_000_000_000i64, 0)), Some((0, 0))]);
        assert_equiv(&timestamp_tz_field("0", true), &arr, 32);
    }

    #[test]
    fn batched_declines_timestamp_tz_non_nullable_with_nulls() {
        let arr = tz_struct_array(&[Some((0, 0)), None, Some((1_767_225_600, 0))]);
        assert_declines_non_nullable_with_nulls(
            &crate::conversion::timestamp::TimestampTzCharKernel {
                scale: 0,
                tz_offset_format: None,
            },
            &arr,
        );
    }

    #[test]
    fn batched_declines_timestamp_tz_on_first_row_stride_overflow() {
        let arr = tz_struct_array(&[Some((0, 0)), Some((1_767_225_600, 0))]);
        assert_declines_first_row_stride_overflow(
            &crate::conversion::timestamp::TimestampTzCharKernel {
                scale: 0,
                tz_offset_format: None,
            },
            &arr,
        );
    }

    #[test]
    fn batched_matches_per_cell_timestamp_struct_layouts() {
        let epoch: ArrayRef = Arc::new(Int64Array::from(vec![
            Some(-1),
            Some(0),
            Some(1_700_000_000),
            Some(253_402_300_799),
        ]));
        let fraction: ArrayRef = Arc::new(Int32Array::from(vec![
            Some(999_999_999),
            Some(0),
            Some(123_456_789),
            Some(0),
        ]));
        let epoch_field = Arc::new(Field::new("epoch", DataType::Int64, false));
        let fraction_field = Arc::new(Field::new("fraction", DataType::Int32, false));
        let ntz = StructArray::from(vec![
            (Arc::clone(&epoch_field), Arc::clone(&epoch)),
            (Arc::clone(&fraction_field), Arc::clone(&fraction)),
        ]);
        assert_equiv(
            &timestamp_struct_field("TIMESTAMP_NTZ", ntz.data_type().clone()),
            &ntz,
            64,
        );

        let offset: ArrayRef = Arc::new(Int32Array::from(vec![
            Some(1_440),
            Some(1_110),
            Some(1_770),
            Some(1_440),
        ]));
        let tz = StructArray::from(vec![
            (epoch_field, epoch),
            (fraction_field, fraction),
            (
                Arc::new(Field::new("tz_offset", DataType::Int32, false)),
                offset,
            ),
        ]);
        assert_equiv(
            &timestamp_struct_field("TIMESTAMP_TZ", tz.data_type().clone()),
            &tz,
            64,
        );
    }
}
