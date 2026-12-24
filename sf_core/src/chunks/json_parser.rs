use std::sync::Arc;

use arrow::array::{Array, RecordBatch, RecordBatchIterator, RecordBatchReader};
use arrow::datatypes::{
    DECIMAL128_MAX_SCALE, DataType, Date32Type, Decimal128Type, Field, Fields, Float32Type,
    Int32Type, Int64Type, Schema,
};
use arrow::error::ArrowError;
use num_traits::{CheckedAdd, CheckedMul};
use snafu::ResultExt;

use super::ChunkError;
use super::error::*;
use super::prefetch::ParseChunk;
use crate::arrow_utils::{create_field, create_field_with_type};
use crate::query_types::{RowType, VectorElementType};

const MAX_FIXED_SCALE: u64 = DECIMAL128_MAX_SCALE as u64;
const MAX_TEMPORAL_SCALE: u64 = 9;

// The timezone token encodes the offset in minutes with a bias of 24 hours.
const TZ_OFFSET_BIAS_MINUTES: i32 = 1440;
const TZ_OFFSET_MAX_RAW: i32 = TZ_OFFSET_BIAS_MINUTES * 2;

#[derive(Clone)]
pub struct JsonChunkParser {
    pub row_types: Vec<RowType>,
}

/// Converts a string rowset with RowType metadata to an Arrow RecordBatchReader.
/// Null values in the rowset are preserved as Arrow nulls.
pub fn convert_string_rowset_to_arrow_reader(
    rowset: &[Vec<Option<String>>],
    row_types: &[RowType],
) -> Result<Box<dyn RecordBatchReader + Send>, ChunkError> {
    validate_column_scales(row_types).context(ChunkReadSnafu)?;
    let capacity = rowset.len().max(64);
    let mut builders: Vec<ColumnBuilder> = row_types
        .iter()
        .map(|rt| ColumnBuilder::new(rt, capacity))
        .collect();

    for row in rowset {
        for (col_idx, cell) in row.iter().enumerate() {
            match cell {
                None => builders[col_idx].push_null(),
                Some(val) => builders[col_idx]
                    .push_value(val.as_bytes())
                    .context(ChunkReadSnafu)?,
            }
        }
    }

    let batches = builders_to_batches(builders, row_types).context(ChunkReadSnafu)?;

    let schema = if let Some(batch) = batches.first() {
        batch.schema()
    } else {
        Arc::new(Schema::new(Fields::empty()))
    };

    Ok(Box::new(RecordBatchIterator::new(
        batches.into_iter().map(Ok::<RecordBatch, ArrowError>),
        schema,
    )))
}

impl ParseChunk for JsonChunkParser {
    #[tracing::instrument(
        name = "core_arrow_decode",
        target = "sf_core::perf",
        level = "trace",
        skip_all
    )]
    fn parse_chunk(&self, data: Vec<u8>) -> Result<Vec<RecordBatch>, ArrowError> {
        validate_column_scales(&self.row_types)?;
        let expected_cols = self.row_types.len();
        if expected_cols == 0 || data.is_empty() {
            return Ok(empty_batch_from_row_types(&self.row_types)?
                .into_iter()
                .collect());
        }

        let capacity_hint = data.len() / (expected_cols * 8);
        let capacity_hint = capacity_hint.max(64);

        let mut builders: Vec<ColumnBuilder> = self
            .row_types
            .iter()
            .map(|rt| ColumnBuilder::new(rt, capacity_hint))
            .collect();

        let row_count = parse_json_rows(&data, &mut builders)?;

        if row_count == 0 {
            return Ok(empty_batch_from_row_types(&self.row_types)?
                .into_iter()
                .collect());
        }

        builders_to_batches(builders, &self.row_types)
    }
}

fn validate_column_scales(row_types: &[RowType]) -> Result<(), ArrowError> {
    for (col_idx, row_type) in row_types.iter().enumerate() {
        let (scale, kind, max_scale) = match row_type {
            RowType::Fixed { scale, .. } => (scale, "NUMBER", MAX_FIXED_SCALE),
            RowType::Time { scale, .. }
            | RowType::TimestampNtz { scale, .. }
            | RowType::TimestampLtz { scale, .. }
            | RowType::TimestampTz { scale, .. } => (scale, "temporal", MAX_TEMPORAL_SCALE),
            _ => continue,
        };
        if *scale > max_scale {
            return Err(ArrowError::InvalidArgumentError(format!(
                "Column {col_idx} has invalid {kind} scale; expected 0..={max_scale}",
            )));
        }
    }
    Ok(())
}

/// Scans JSON chunk bytes, dispatching each cell directly to column builders.
///
/// A Snowflake JSON result chunk is a sequence of row arrays separated by
/// commas, with NO outer brackets and NO guaranteed newline delimiters — the
/// whole chunk is typically a single line, e.g.
/// `[ "v1", "v2", null ], [ "v3", "v4", null ], ...`. We therefore delimit
/// rows by scanning for top-level `[...]` arrays (tracking bracket depth and
/// skipping brackets that appear inside JSON strings) rather than splitting on
/// `\n`. This also tolerates the legacy newline-delimited shape.
fn parse_json_rows(data: &[u8], builders: &mut [ColumnBuilder]) -> Result<usize, ArrowError> {
    let mut row_count: usize = 0;

    let mut depth: i32 = 0;
    let mut row_start: Option<usize> = None;
    let mut in_string = false;
    let mut escaped = false;

    for (i, &b) in data.iter().enumerate() {
        if in_string {
            if escaped {
                escaped = false;
            } else if b == b'\\' {
                escaped = true;
            } else if b == b'"' {
                in_string = false;
            }
            continue;
        }

        match b {
            b'"' => in_string = true,
            b'[' => {
                if depth == 0 {
                    row_start = Some(i);
                }
                depth += 1;
            }
            b']' => {
                depth -= 1;
                if depth == 0 {
                    if let Some(start) = row_start.take() {
                        scan_json_row(&data[start..=i], builders)?;
                        row_count += 1;
                    }
                } else if depth < 0 {
                    return Err(ArrowError::InvalidArgumentError(
                        "Malformed JSON chunk: unbalanced ']'".to_string(),
                    ));
                }
            }
            _ => {}
        }
    }

    Ok(row_count)
}

/// Parses a single JSON row `["v1","v2",null]` from raw bytes.
/// Uses sonic-rs SIMD-accelerated parsing when available, falls back to serde_json.
fn scan_json_row(line: &[u8], builders: &mut [ColumnBuilder]) -> Result<(), ArrowError> {
    #[cfg(feature = "sonic-json")]
    {
        scan_json_row_sonic(line, builders)
    }
    #[cfg(not(feature = "sonic-json"))]
    {
        scan_json_row_serde(line, builders)
    }
}

#[cfg(feature = "sonic-json")]
fn scan_json_row_sonic(line: &[u8], builders: &mut [ColumnBuilder]) -> Result<(), ArrowError> {
    use sonic_rs::JsonValueTrait;

    let expected_cols = builders.len();
    let mut col_idx = 0;
    for elem in sonic_rs::to_array_iter(line) {
        let value = elem.map_err(|e| {
            // The parser's error includes a snippet of the result row.
            ArrowError::ExternalError(
                format!(
                    "Cannot parse JSON row at line {} column {}",
                    e.line(),
                    e.column()
                )
                .into(),
            )
        })?;
        if col_idx >= expected_cols {
            return Err(ArrowError::InvalidArgumentError(format!(
                "Row has more columns than expected ({expected_cols})",
            )));
        }
        if value.is_null() {
            builders[col_idx].push_null();
        } else if let Some(s) = value.as_str() {
            builders[col_idx].push_value(s.as_bytes())?;
        } else {
            return Err(ArrowError::InvalidArgumentError(format!(
                "Expected string or null at column {col_idx}",
            )));
        }
        col_idx += 1;
    }

    if col_idx < expected_cols {
        return Err(ArrowError::InvalidArgumentError(format!(
            "Expected {expected_cols} columns but got {col_idx}",
        )));
    }

    Ok(())
}

#[cfg(not(feature = "sonic-json"))]
fn scan_json_row_serde(line: &[u8], builders: &mut [ColumnBuilder]) -> Result<(), ArrowError> {
    let arr: Vec<serde_json::Value> =
        serde_json::from_slice(line).map_err(|e| ArrowError::ExternalError(Box::new(e)))?;

    let expected_cols = builders.len();
    if arr.len() > expected_cols {
        return Err(ArrowError::InvalidArgumentError(format!(
            "Row has more columns than expected ({expected_cols})",
        )));
    }
    if arr.len() < expected_cols {
        return Err(ArrowError::InvalidArgumentError(format!(
            "Expected {expected_cols} columns but got {}",
            arr.len(),
        )));
    }

    for (col_idx, value) in arr.iter().enumerate() {
        if value.is_null() {
            builders[col_idx].push_null();
        } else if let Some(s) = value.as_str() {
            builders[col_idx].push_value(s.as_bytes())?;
        } else {
            return Err(ArrowError::InvalidArgumentError(format!(
                "Expected string or null at column {col_idx}",
            )));
        }
    }

    Ok(())
}

/// i64 fast-path storage for FIXED columns. Promotes to Decimal128 only when an
/// unscaled value cannot fit in i64.
pub(super) enum FixedStorage {
    /// All values so far fit in i64. Builder appends directly to Arrow buffer.
    I64 {
        builder: arrow::array::PrimitiveBuilder<Int64Type>,
    },
    /// At least one value exceeded i64 range.
    I128 {
        builder: arrow::array::PrimitiveBuilder<Decimal128Type>,
    },
}

pub(super) enum VectorValuesBuilder {
    Int32(arrow::array::PrimitiveBuilder<Int32Type>),
    Float32(arrow::array::PrimitiveBuilder<Float32Type>),
}

impl VectorValuesBuilder {
    fn finish(self) -> Arc<dyn Array> {
        match self {
            VectorValuesBuilder::Int32(mut b) => Arc::new(b.finish()),
            VectorValuesBuilder::Float32(mut b) => Arc::new(b.finish()),
        }
    }
}

/// i64 fast-path storage for INTERVAL DAY TO SECOND columns. Falls back to Decimal128
/// when a nanosecond value exceeds i64 range (>106,751 days).
pub(super) enum IntervalDaySecondStorage {
    /// All values so far fit in i64 nanoseconds.
    I64 {
        builder: arrow::array::PrimitiveBuilder<Int64Type>,
    },
    /// At least one value exceeded i64 range.
    I128 {
        builder: arrow::array::PrimitiveBuilder<Decimal128Type>,
    },
}

pub(super) fn convert_i64_to_decimal128(
    builder: &mut arrow::array::PrimitiveBuilder<Int64Type>,
) -> arrow::array::PrimitiveBuilder<Decimal128Type> {
    let arr = builder.finish();
    let mut decimal_builder =
        arrow::array::PrimitiveBuilder::<Decimal128Type>::with_capacity(builder.capacity());
    for i in 0..arr.len() {
        if arr.is_null(i) {
            decimal_builder.append_null();
        } else {
            decimal_builder.append_value(arr.value(i) as i128);
        }
    }
    decimal_builder
}

pub(super) enum ColumnBuilder {
    Fixed {
        scale: u32,
        precision: u64,
        storage: FixedStorage,
    },
    Text {
        builder: arrow::array::StringBuilder,
    },
    Vector {
        dimension: usize,
        values: VectorValuesBuilder,
        nulls: arrow::array::BooleanBufferBuilder,
    },
    Boolean {
        builder: arrow::array::BooleanBuilder,
    },
    Real {
        builder: arrow::array::PrimitiveBuilder<arrow::datatypes::Float64Type>,
    },
    Date {
        builder: arrow::array::PrimitiveBuilder<Date32Type>,
    },
    /// TimestampNtz/Ltz with scale <= 7: single Int64 value
    TimestampI64 {
        scale: u64,
        builder: arrow::array::PrimitiveBuilder<Int64Type>,
    },
    /// TimestampNtz/Ltz with scale > 7: struct(epoch, fraction)
    TimestampStruct {
        scale: u64,
        epoch_builder: arrow::array::PrimitiveBuilder<Int64Type>,
        frac_builder: arrow::array::PrimitiveBuilder<Int32Type>,
        nulls: arrow::array::BooleanBufferBuilder,
    },
    /// TimestampTz with scale <= 3: struct(combined_epoch, tz)
    TimestampTz2 {
        scale: u64,
        epoch_builder: arrow::array::PrimitiveBuilder<Int64Type>,
        tz_builder: arrow::array::PrimitiveBuilder<Int32Type>,
        nulls: arrow::array::BooleanBufferBuilder,
    },
    /// TimestampTz with scale > 3: struct(epoch, fraction, tz)
    TimestampTz3 {
        scale: u64,
        epoch_builder: arrow::array::PrimitiveBuilder<Int64Type>,
        frac_builder: arrow::array::PrimitiveBuilder<Int32Type>,
        tz_builder: arrow::array::PrimitiveBuilder<Int32Type>,
        nulls: arrow::array::BooleanBufferBuilder,
    },
    TimeI32 {
        scale: u64,
        builder: arrow::array::PrimitiveBuilder<Int32Type>,
    },
    TimeI64 {
        scale: u64,
        builder: arrow::array::PrimitiveBuilder<Int64Type>,
    },
    Binary {
        builder: arrow::array::BinaryBuilder,
    },
    Decfloat {
        exp_builder: arrow::array::PrimitiveBuilder<arrow::datatypes::Int16Type>,
        mant_builder: arrow::array::BinaryBuilder,
        nulls: arrow::array::BooleanBufferBuilder,
    },
    IntervalYearMonth {
        builder: arrow::array::PrimitiveBuilder<Int64Type>,
    },
    IntervalDaySecond {
        storage: IntervalDaySecondStorage,
    },
}

impl ColumnBuilder {
    pub(super) fn new(row_type: &RowType, capacity: usize) -> Self {
        match row_type {
            RowType::Fixed {
                scale, precision, ..
            } => ColumnBuilder::Fixed {
                scale: *scale as u32,
                precision: *precision,
                storage: FixedStorage::I64 {
                    builder: arrow::array::PrimitiveBuilder::<Int64Type>::with_capacity(capacity),
                },
            },
            RowType::Text { .. }
            | RowType::Variant { .. }
            | RowType::Object { .. }
            | RowType::Array { .. }
            | RowType::Map { .. }
            | RowType::File { .. }
            | RowType::IpAddress { .. } => ColumnBuilder::Text {
                builder: arrow::array::StringBuilder::with_capacity(capacity, capacity * 8),
            },
            RowType::Geography { representation, .. }
            | RowType::Geometry { representation, .. } => match representation {
                crate::query_types::GeoRepresentation::Text => ColumnBuilder::Text {
                    builder: arrow::array::StringBuilder::with_capacity(capacity, capacity * 8),
                },
                crate::query_types::GeoRepresentation::Binary => ColumnBuilder::Binary {
                    builder: arrow::array::BinaryBuilder::with_capacity(capacity, capacity * 16),
                },
            },
            RowType::Vector {
                dimension,
                element_type,
                ..
            } => {
                // Snowflake bounds VECTOR dimension at 4096, so the multiplication
                // fits in usize on all supported platforms.
                let elem_capacity = capacity.saturating_mul(*dimension);
                let values = match element_type {
                    VectorElementType::Int32 => VectorValuesBuilder::Int32(
                        arrow::array::PrimitiveBuilder::with_capacity(elem_capacity),
                    ),
                    VectorElementType::Float32 => VectorValuesBuilder::Float32(
                        arrow::array::PrimitiveBuilder::with_capacity(elem_capacity),
                    ),
                };
                ColumnBuilder::Vector {
                    dimension: *dimension,
                    values,
                    nulls: arrow::array::BooleanBufferBuilder::new(capacity),
                }
            }
            RowType::Boolean { .. } => ColumnBuilder::Boolean {
                builder: arrow::array::BooleanBuilder::with_capacity(capacity),
            },
            RowType::Real { .. } => ColumnBuilder::Real {
                builder: arrow::array::PrimitiveBuilder::with_capacity(capacity),
            },
            RowType::Date { .. } => ColumnBuilder::Date {
                builder: arrow::array::PrimitiveBuilder::with_capacity(capacity),
            },
            RowType::TimestampNtz { scale, .. } | RowType::TimestampLtz { scale, .. } => {
                if *scale <= 7 {
                    ColumnBuilder::TimestampI64 {
                        scale: *scale,
                        builder: arrow::array::PrimitiveBuilder::with_capacity(capacity),
                    }
                } else {
                    ColumnBuilder::TimestampStruct {
                        scale: *scale,
                        epoch_builder: arrow::array::PrimitiveBuilder::with_capacity(capacity),
                        frac_builder: arrow::array::PrimitiveBuilder::with_capacity(capacity),
                        nulls: arrow::array::BooleanBufferBuilder::new(capacity),
                    }
                }
            }
            RowType::TimestampTz { scale, .. } => {
                if *scale <= 3 {
                    ColumnBuilder::TimestampTz2 {
                        scale: *scale,
                        epoch_builder: arrow::array::PrimitiveBuilder::with_capacity(capacity),
                        tz_builder: arrow::array::PrimitiveBuilder::with_capacity(capacity),
                        nulls: arrow::array::BooleanBufferBuilder::new(capacity),
                    }
                } else {
                    ColumnBuilder::TimestampTz3 {
                        scale: *scale,
                        epoch_builder: arrow::array::PrimitiveBuilder::with_capacity(capacity),
                        frac_builder: arrow::array::PrimitiveBuilder::with_capacity(capacity),
                        tz_builder: arrow::array::PrimitiveBuilder::with_capacity(capacity),
                        nulls: arrow::array::BooleanBufferBuilder::new(capacity),
                    }
                }
            }
            RowType::Time { scale, .. } => {
                if *scale <= 4 {
                    ColumnBuilder::TimeI32 {
                        scale: *scale,
                        builder: arrow::array::PrimitiveBuilder::with_capacity(capacity),
                    }
                } else {
                    ColumnBuilder::TimeI64 {
                        scale: *scale,
                        builder: arrow::array::PrimitiveBuilder::with_capacity(capacity),
                    }
                }
            }
            RowType::Binary { .. } => ColumnBuilder::Binary {
                builder: arrow::array::BinaryBuilder::with_capacity(capacity, capacity * 16),
            },
            RowType::Decfloat { .. } => ColumnBuilder::Decfloat {
                exp_builder: arrow::array::PrimitiveBuilder::with_capacity(capacity),
                mant_builder: arrow::array::BinaryBuilder::with_capacity(capacity, capacity * 8),
                nulls: arrow::array::BooleanBufferBuilder::new(capacity),
            },
            RowType::IntervalYearMonth { .. } => ColumnBuilder::IntervalYearMonth {
                builder: arrow::array::PrimitiveBuilder::with_capacity(capacity),
            },
            RowType::IntervalDaySecond { precision, .. } => {
                // Snowflake uses different physical representations:
                // 1. Compound intervals (DAY TO SECOND family, precision >= 147):
                //    - Default DAY TO SECOND (precision=153): Decimal128 -> ms in numpy
                //    - Reduced DAY(3) TO SECOND (precision=147): Int64 -> ns in numpy
                // 2. Simple intervals (DAY, HOUR, etc., precision < 100):
                //    - Use value-based promotion (Int64 → Decimal128 on overflow)

                if *precision >= 147 {
                    // Compound interval: precision-based choice
                    if *precision >= 150 {
                        // High precision (default): Decimal128 for ms resolution
                        ColumnBuilder::IntervalDaySecond {
                            storage: IntervalDaySecondStorage::I128 {
                                builder: arrow::array::PrimitiveBuilder::with_capacity(capacity),
                            },
                        }
                    } else {
                        // Low precision (reduced): Int64 for ns resolution
                        ColumnBuilder::IntervalDaySecond {
                            storage: IntervalDaySecondStorage::I64 {
                                builder: arrow::array::PrimitiveBuilder::with_capacity(capacity),
                            },
                        }
                    }
                } else {
                    // Simple interval: start with Int64, will promote if needed
                    ColumnBuilder::IntervalDaySecond {
                        storage: IntervalDaySecondStorage::I64 {
                            builder: arrow::array::PrimitiveBuilder::with_capacity(capacity),
                        },
                    }
                }
            }
        }
    }

    pub(super) fn push_null(&mut self) {
        match self {
            ColumnBuilder::Fixed { storage, .. } => match storage {
                FixedStorage::I64 { builder } => builder.append_null(),
                FixedStorage::I128 { builder } => builder.append_null(),
            },
            ColumnBuilder::Text { builder, .. } => builder.append_null(),
            ColumnBuilder::Vector {
                dimension,
                values,
                nulls,
            } => {
                push_vector_placeholders(values, *dimension);
                nulls.append(false);
            }
            ColumnBuilder::Boolean { builder } => builder.append_null(),
            ColumnBuilder::Real { builder } => builder.append_null(),
            ColumnBuilder::Date { builder } => builder.append_null(),
            ColumnBuilder::TimestampI64 { builder, .. } => builder.append_null(),
            ColumnBuilder::TimestampStruct {
                epoch_builder,
                frac_builder,
                nulls,
                ..
            } => {
                epoch_builder.append_value(0);
                frac_builder.append_value(0);
                nulls.append(false);
            }
            ColumnBuilder::TimestampTz2 {
                epoch_builder,
                tz_builder,
                nulls,
                ..
            } => {
                epoch_builder.append_value(0);
                tz_builder.append_value(0);
                nulls.append(false);
            }
            ColumnBuilder::TimestampTz3 {
                epoch_builder,
                frac_builder,
                tz_builder,
                nulls,
                ..
            } => {
                epoch_builder.append_value(0);
                frac_builder.append_value(0);
                tz_builder.append_value(0);
                nulls.append(false);
            }
            ColumnBuilder::TimeI32 { builder, .. } => builder.append_null(),
            ColumnBuilder::TimeI64 { builder, .. } => builder.append_null(),
            ColumnBuilder::Binary { builder } => builder.append_null(),
            ColumnBuilder::Decfloat {
                exp_builder,
                mant_builder,
                nulls,
            } => {
                exp_builder.append_value(0);
                mant_builder.append_value(&[] as &[u8]);
                nulls.append(false);
            }
            ColumnBuilder::IntervalYearMonth { builder } => builder.append_null(),
            ColumnBuilder::IntervalDaySecond { storage } => match storage {
                IntervalDaySecondStorage::I64 { builder } => builder.append_null(),
                IntervalDaySecondStorage::I128 { builder } => builder.append_null(),
            },
        }
    }

    pub(super) fn push_value(&mut self, cell: &[u8]) -> Result<(), ArrowError> {
        match self {
            ColumnBuilder::Fixed { scale, storage, .. } => match storage {
                // Start with i64 for compactness. On the first value that overflows i64,
                // promote the entire column to Decimal128 and stay there for all
                // subsequent values in this chunk.
                FixedStorage::I64 { builder } => {
                    let v128 = parse_fixed_from_bytes(cell, *scale, true)?;
                    if let Ok(v) = i64::try_from(v128) {
                        builder.append_value(v);
                    } else {
                        let mut decimal_builder = convert_i64_to_decimal128(builder);
                        decimal_builder.append_value(v128);
                        *storage = FixedStorage::I128 {
                            builder: decimal_builder,
                        };
                    }
                }
                FixedStorage::I128 { builder } => {
                    let v = parse_fixed_from_bytes(cell, *scale, false)?;
                    builder.append_value(v);
                }
            },
            ColumnBuilder::Text { builder, .. } => {
                let s = std::str::from_utf8(cell)
                    .map_err(|e| ArrowError::ExternalError(Box::new(e)))?;
                builder.append_value(s);
            }
            ColumnBuilder::Vector {
                dimension,
                values,
                nulls,
            } => {
                push_vector_value(cell, *dimension, values)?;
                nulls.append(true);
            }
            ColumnBuilder::Boolean { builder } => {
                let v = if cell == b"1" || cell.eq_ignore_ascii_case(b"true") {
                    true
                } else if cell == b"0" || cell.eq_ignore_ascii_case(b"false") {
                    false
                } else {
                    return Err(ArrowError::InvalidArgumentError(
                        "Cannot parse BOOLEAN value".into(),
                    ));
                };
                builder.append_value(v);
            }
            ColumnBuilder::Real { builder } => {
                let s = std::str::from_utf8(cell)
                    .map_err(|e| ArrowError::ExternalError(Box::new(e)))?;
                let v: f64 = s.parse().map_err(|e: std::num::ParseFloatError| {
                    ArrowError::ExternalError(Box::new(e))
                })?;
                if !v.is_finite() {
                    // Rust also parses overflowing decimal literals as infinity.
                    let unsigned = s.strip_prefix(['+', '-']).unwrap_or(s);
                    if !unsigned.eq_ignore_ascii_case("inf")
                        && !unsigned.eq_ignore_ascii_case("infinity")
                        && !unsigned.eq_ignore_ascii_case("nan")
                    {
                        return Err(ArrowError::InvalidArgumentError(
                            "REAL value overflows its numeric range".into(),
                        ));
                    }
                }
                builder.append_value(v);
            }
            ColumnBuilder::Date { builder } => {
                builder.append_value(parse_cell_int(cell)?);
            }
            ColumnBuilder::TimestampI64 { scale, builder } => {
                let (epoch, frac) = parse_epoch_fraction(cell, *scale)?;
                builder.append_value(scale_epoch(epoch, frac, *scale)?);
            }
            ColumnBuilder::TimestampStruct {
                scale,
                epoch_builder,
                frac_builder,
                nulls,
            } => {
                let (epoch, frac) = parse_epoch_fraction(cell, *scale)?;
                epoch_builder.append_value(epoch);
                frac_builder.append_value(frac * 10i32.pow((MAX_TEMPORAL_SCALE - *scale) as u32));
                nulls.append(true);
            }
            ColumnBuilder::TimestampTz2 {
                scale,
                epoch_builder,
                tz_builder,
                nulls,
            } => {
                let (epoch_part, tz) = split_tz(cell)?;
                let (epoch, frac) = parse_epoch_fraction(epoch_part, *scale)?;
                epoch_builder.append_value(scale_epoch(epoch, frac, *scale)?);
                tz_builder.append_value(tz);
                nulls.append(true);
            }
            ColumnBuilder::TimestampTz3 {
                scale,
                epoch_builder,
                frac_builder,
                tz_builder,
                nulls,
            } => {
                let (epoch_part, tz) = split_tz(cell)?;
                let (epoch, frac) = parse_epoch_fraction(epoch_part, *scale)?;
                epoch_builder.append_value(epoch);
                frac_builder.append_value(frac * 10i32.pow((MAX_TEMPORAL_SCALE - *scale) as u32));
                tz_builder.append_value(tz);
                nulls.append(true);
            }
            ColumnBuilder::TimeI32 { scale, builder } => {
                let time = parse_time(cell, *scale)?;
                builder
                    .append_value(i32::try_from(time).map_err(|_| numeric_value_out_of_range())?);
            }
            ColumnBuilder::TimeI64 { scale, builder } => {
                builder.append_value(parse_time(cell, *scale)?);
            }
            ColumnBuilder::Binary { builder } => {
                let s = std::str::from_utf8(cell)
                    .map_err(|e| ArrowError::ExternalError(Box::new(e)))?;
                let v = hex::decode(s).map_err(|e| match e {
                    hex::FromHexError::InvalidHexCharacter { index, .. } => {
                        ArrowError::ExternalError(
                            format!("Invalid hex digit in BINARY value at position {index}").into(),
                        )
                    }
                    _ => ArrowError::ExternalError(Box::new(e)),
                })?;
                builder.append_value(v);
            }
            ColumnBuilder::Decfloat {
                exp_builder,
                mant_builder,
                nulls,
            } => {
                let s = std::str::from_utf8(cell)
                    .map_err(|e| ArrowError::ExternalError(Box::new(e)))?;
                let (exp, mantissa) = parse_decfloat_str(s)?;
                exp_builder.append_value(exp);
                mant_builder.append_value(mantissa);
                nulls.append(true);
            }
            ColumnBuilder::IntervalYearMonth { builder } => {
                let months = parse_cell_int::<i64>(cell)?;
                builder.append_value(months);
            }
            ColumnBuilder::IntervalDaySecond { storage } => match storage {
                // Compound intervals with high precision always use Decimal128
                IntervalDaySecondStorage::I128 { builder } => {
                    let nanoseconds = parse_cell_int::<i128>(cell)?;
                    builder.append_value(nanoseconds);
                }
                // Low-precision compound intervals and simple intervals use Int64,
                // with promotion to Decimal128 if value exceeds i64 range
                IntervalDaySecondStorage::I64 { builder } => {
                    let nanoseconds_i128 = parse_cell_int::<i128>(cell)?;
                    if let Ok(nanoseconds_i64) = i64::try_from(nanoseconds_i128) {
                        builder.append_value(nanoseconds_i64);
                    } else {
                        // Value exceeds i64, promote to Decimal128
                        let mut decimal_builder = convert_i64_to_decimal128(builder);
                        decimal_builder.append_value(nanoseconds_i128);
                        *storage = IntervalDaySecondStorage::I128 {
                            builder: decimal_builder,
                        };
                    }
                }
            },
        }
        Ok(())
    }

    pub(super) fn into_field_and_array(
        self,
        row_type: &RowType,
    ) -> Result<(Field, Arc<dyn Array>), ArrowError> {
        let err = |e: crate::arrow_utils::ArrowUtilsError| ArrowError::ExternalError(Box::new(e));
        match self {
            ColumnBuilder::Fixed {
                storage,
                precision,
                scale,
            } => match storage {
                FixedStorage::I64 { mut builder, .. } => {
                    let arr = builder.finish();
                    Ok((
                        create_field_with_type(row_type, Some(DataType::Int64)).map_err(err)?,
                        Arc::new(arr),
                    ))
                }
                FixedStorage::I128 { mut builder } => {
                    let arr = builder
                        .finish()
                        .with_precision_and_scale(precision as u8, scale as i8)
                        .map_err(|_| {
                            ArrowError::ExternalError(
                                "Invalid precision or scale for NUMBER column".into(),
                            )
                        })?;
                    Ok((
                        create_field_with_type(
                            row_type,
                            Some(DataType::Decimal128(precision as u8, scale as i8)),
                        )
                        .map_err(err)?,
                        Arc::new(arr),
                    ))
                }
            },
            ColumnBuilder::Text { mut builder, .. } => Ok((
                create_field(row_type).map_err(err)?,
                Arc::new(builder.finish()),
            )),
            ColumnBuilder::Vector {
                dimension,
                values,
                mut nulls,
            } => {
                let field = create_field(row_type).map_err(err)?;
                let DataType::FixedSizeList(child_field, _) = field.data_type() else {
                    unreachable!("create_field on RowType::Vector always yields FixedSizeList");
                };
                let child_field = Arc::clone(child_field);
                let values_arr = values.finish();
                let null_buf = arrow::buffer::NullBuffer::new(nulls.finish());
                let list = arrow::array::FixedSizeListArray::try_new(
                    child_field,
                    dimension as i32,
                    values_arr,
                    Some(null_buf),
                )?;
                Ok((field, Arc::new(list)))
            }
            ColumnBuilder::Boolean { mut builder } => Ok((
                create_field(row_type).map_err(err)?,
                Arc::new(builder.finish()),
            )),
            ColumnBuilder::Real { mut builder } => Ok((
                create_field(row_type).map_err(err)?,
                Arc::new(builder.finish()),
            )),
            ColumnBuilder::Date { mut builder } => Ok((
                create_field(row_type).map_err(err)?,
                Arc::new(builder.finish()),
            )),
            ColumnBuilder::TimestampI64 { mut builder, .. } => Ok((
                create_field(row_type).map_err(err)?,
                Arc::new(builder.finish()),
            )),
            ColumnBuilder::TimestampStruct {
                mut epoch_builder,
                mut frac_builder,
                mut nulls,
                ..
            } => {
                let field = create_field(row_type).map_err(err)?;
                let struct_fields = match field.data_type() {
                    DataType::Struct(f) => f.clone(),
                    _ => {
                        return Err(ArrowError::InvalidArgumentError(
                            "Expected a struct for TIMESTAMP column".into(),
                        ));
                    }
                };
                let epoch_arr: Arc<dyn Array> = Arc::new(epoch_builder.finish());
                let frac_arr: Arc<dyn Array> = Arc::new(frac_builder.finish());
                let null_buf = arrow::buffer::NullBuffer::new(nulls.finish());
                let struct_arr = arrow::array::StructArray::new(
                    struct_fields,
                    vec![epoch_arr, frac_arr],
                    Some(null_buf),
                );
                Ok((field, Arc::new(struct_arr)))
            }
            ColumnBuilder::TimestampTz2 {
                mut epoch_builder,
                mut tz_builder,
                mut nulls,
                ..
            } => {
                let field = create_field(row_type).map_err(err)?;
                let struct_fields = match field.data_type() {
                    DataType::Struct(f) => f.clone(),
                    _ => {
                        return Err(ArrowError::InvalidArgumentError(
                            "Expected a struct for TIMESTAMP_TZ column".into(),
                        ));
                    }
                };
                let epoch_arr: Arc<dyn Array> = Arc::new(epoch_builder.finish());
                let tz_arr: Arc<dyn Array> = Arc::new(tz_builder.finish());
                let null_buf = arrow::buffer::NullBuffer::new(nulls.finish());
                let struct_arr = arrow::array::StructArray::new(
                    struct_fields,
                    vec![epoch_arr, tz_arr],
                    Some(null_buf),
                );
                Ok((field, Arc::new(struct_arr)))
            }
            ColumnBuilder::TimestampTz3 {
                mut epoch_builder,
                mut frac_builder,
                mut tz_builder,
                mut nulls,
                ..
            } => {
                let field = create_field(row_type).map_err(err)?;
                let struct_fields = match field.data_type() {
                    DataType::Struct(f) => f.clone(),
                    _ => {
                        return Err(ArrowError::InvalidArgumentError(
                            "Expected a struct for TIMESTAMP_TZ column".into(),
                        ));
                    }
                };
                let epoch_arr: Arc<dyn Array> = Arc::new(epoch_builder.finish());
                let frac_arr: Arc<dyn Array> = Arc::new(frac_builder.finish());
                let tz_arr: Arc<dyn Array> = Arc::new(tz_builder.finish());
                let null_buf = arrow::buffer::NullBuffer::new(nulls.finish());
                let struct_arr = arrow::array::StructArray::new(
                    struct_fields,
                    vec![epoch_arr, frac_arr, tz_arr],
                    Some(null_buf),
                );
                Ok((field, Arc::new(struct_arr)))
            }
            ColumnBuilder::TimeI32 { mut builder, .. } => Ok((
                create_field(row_type).map_err(err)?,
                Arc::new(builder.finish()),
            )),
            ColumnBuilder::TimeI64 { mut builder, .. } => Ok((
                create_field(row_type).map_err(err)?,
                Arc::new(builder.finish()),
            )),
            ColumnBuilder::Binary { mut builder } => Ok((
                create_field(row_type).map_err(err)?,
                Arc::new(builder.finish()),
            )),
            ColumnBuilder::Decfloat {
                mut exp_builder,
                mut mant_builder,
                mut nulls,
            } => {
                let field = create_field(row_type).map_err(err)?;
                let struct_fields = match field.data_type() {
                    DataType::Struct(f) => f.clone(),
                    _ => {
                        return Err(ArrowError::InvalidArgumentError(
                            "Expected a struct for DECFLOAT column".into(),
                        ));
                    }
                };
                let exp_arr: Arc<dyn Array> = Arc::new(exp_builder.finish());
                let mant_arr: Arc<dyn Array> = Arc::new(mant_builder.finish());
                let null_buf = arrow::buffer::NullBuffer::new(nulls.finish());
                let struct_arr = arrow::array::StructArray::new(
                    struct_fields,
                    vec![exp_arr, mant_arr],
                    Some(null_buf),
                );
                Ok((field, Arc::new(struct_arr)))
            }
            ColumnBuilder::IntervalYearMonth { mut builder } => Ok((
                create_field(row_type).map_err(err)?,
                Arc::new(builder.finish()),
            )),
            ColumnBuilder::IntervalDaySecond { storage } => match storage {
                IntervalDaySecondStorage::I64 { mut builder } => {
                    let arr = builder.finish();
                    Ok((
                        create_field_with_type(row_type, Some(DataType::Int64)).map_err(err)?,
                        Arc::new(arr),
                    ))
                }
                IntervalDaySecondStorage::I128 { mut builder } => {
                    // Use Decimal128(38, 0) for large interval nanosecond values
                    let arr = builder
                        .finish()
                        .with_precision_and_scale(38, 0)
                        .map_err(|e| ArrowError::ExternalError(Box::new(e)))?;
                    Ok((
                        create_field_with_type(row_type, Some(DataType::Decimal128(38, 0)))
                            .map_err(err)?,
                        Arc::new(arr),
                    ))
                }
            },
        }
    }
}

pub(super) fn builders_to_batches(
    builders: Vec<ColumnBuilder>,
    row_types: &[RowType],
) -> Result<Vec<RecordBatch>, ArrowError> {
    let mut fields = Vec::with_capacity(builders.len());
    let mut arrays = Vec::with_capacity(builders.len());
    for (builder, row_type) in builders.into_iter().zip(row_types) {
        let (field, array) = builder.into_field_and_array(row_type)?;
        fields.push(field);
        arrays.push(array);
    }

    // Arrow reports the field name when a non-nullable column contains nulls.
    for (col_idx, (field, array)) in fields.iter().zip(&arrays).enumerate() {
        if !field.is_nullable() && array.null_count() > 0 {
            return Err(ArrowError::InvalidArgumentError(format!(
                "Non-nullable column {col_idx} contains null values",
            )));
        }
    }

    let schema = Arc::new(Schema::new(fields));
    let batch = RecordBatch::try_new(schema, arrays)?;
    Ok(vec![batch])
}

fn empty_batch_from_row_types(row_types: &[RowType]) -> Result<Vec<RecordBatch>, ArrowError> {
    let err = |e: crate::arrow_utils::ArrowUtilsError| ArrowError::ExternalError(Box::new(e));
    let fields: Vec<Field> = row_types
        .iter()
        .map(|rt| create_field(rt).map_err(err))
        .collect::<Result<Vec<_>, _>>()?;
    let schema = Arc::new(Schema::new(fields));
    let batch = RecordBatch::new_empty(schema);
    Ok(vec![batch])
}

/// Appends `dimension` placeholder elements to the child buffer of a VECTOR column.
/// Used when the outer list element is NULL: the FixedSizeList layout still reserves
/// `dimension` child slots per outer row, and the outer null buffer masks them out.
/// The placeholder value (zero) is never read — it just keeps the child buffer aligned.
fn push_vector_placeholders(values: &mut VectorValuesBuilder, dimension: usize) {
    match values {
        VectorValuesBuilder::Int32(builder) => {
            builder.append_value_n(0, dimension);
        }
        VectorValuesBuilder::Float32(builder) => {
            builder.append_value_n(0.0, dimension);
        }
    }
}

/// Parses a VECTOR cell — a JSON array like `[1,2,3]` or `[1.5,2.5,3.5]` — and
/// appends its `dimension` elements to the child values builder.
fn push_vector_value(
    cell: &[u8],
    dimension: usize,
    values: &mut VectorValuesBuilder,
) -> Result<(), ArrowError> {
    let elems: Vec<serde_json::Value> = serde_json::from_slice(cell).map_err(|e| {
        // A JSON type mismatch can include the offending value.
        ArrowError::ExternalError(
            format!(
                "Cannot parse VECTOR value as a JSON array at line {} column {}",
                e.line(),
                e.column()
            )
            .into(),
        )
    })?;
    if elems.len() != dimension {
        return Err(ArrowError::InvalidArgumentError(
            "VECTOR element count does not match the declared dimension".into(),
        ));
    }
    match values {
        VectorValuesBuilder::Int32(builder) => {
            for elem in elems {
                let v = elem.as_i64().ok_or_else(|| {
                    ArrowError::InvalidArgumentError(
                        "VECTOR(INT) element must be a JSON integer".to_string(),
                    )
                })?;
                let v = i32::try_from(v).map_err(|_| {
                    ArrowError::InvalidArgumentError(
                        "VECTOR(INT) element overflows its numeric range".into(),
                    )
                })?;
                builder.append_value(v);
            }
        }
        VectorValuesBuilder::Float32(builder) => {
            for elem in elems {
                let v = elem.as_f64().ok_or_else(|| {
                    ArrowError::InvalidArgumentError(
                        "VECTOR(FLOAT) element must be a JSON number".to_string(),
                    )
                })?;
                // Check after rounding so values that round to a finite boundary still decode.
                let v = v as f32;
                if !v.is_finite() {
                    return Err(ArrowError::InvalidArgumentError(
                        "VECTOR(FLOAT) element overflows its numeric range".into(),
                    ));
                }
                builder.append_value(v);
            }
        }
    }
    Ok(())
}

/// Parses a DECFLOAT string (decimal or scientific notation) into (exponent, mantissa_bytes).
/// The mantissa is normalized by stripping trailing zeros, and the mantissa bytes are
/// minimal big-endian two's complement.
fn parse_decfloat_str(v: &str) -> Result<(i16, Vec<u8>), ArrowError> {
    if v == "0" || v == "0.0" || v == "-0" || v == "-0.0" {
        return Ok((0_i16, vec![0]));
    }

    let (coeff_str, exp_offset) = match v.find(['e', 'E']) {
        Some(idx) => {
            let exp: i16 = v[idx + 1..]
                .parse()
                .map_err(|e: std::num::ParseIntError| ArrowError::ExternalError(Box::new(e)))?;
            (&v[..idx], exp)
        }
        None => (v, 0_i16),
    };

    let negative = coeff_str.starts_with('-');
    let abs_coeff = coeff_str.trim_start_matches('-');

    let (int_part, frac_part) = match abs_coeff.split_once('.') {
        Some((i, f)) => (i, f),
        None => (abs_coeff, ""),
    };

    let frac_len = frac_part.len() as i16;

    let mut mantissa: i128 = if frac_part.is_empty() {
        int_part
            .parse()
            .map_err(|e: std::num::ParseIntError| ArrowError::ExternalError(Box::new(e)))?
    } else {
        let mut digits = String::with_capacity(int_part.len() + frac_part.len());
        digits.push_str(int_part);
        digits.push_str(frac_part);
        digits
            .parse()
            .map_err(|e: std::num::ParseIntError| ArrowError::ExternalError(Box::new(e)))?
    };
    let mut exponent: i16 = exp_offset - frac_len;

    if negative {
        mantissa = -mantissa;
    }

    if mantissa != 0 {
        while mantissa % 10 == 0 {
            mantissa /= 10;
            exponent += 1;
        }
    }

    let bytes = i128::to_be_bytes(mantissa);
    let mantissa_bytes = minimal_twos_complement(&bytes);

    Ok((exponent, mantissa_bytes))
}

/// Strips leading redundant bytes from a big-endian two's complement representation,
/// keeping the sign bit intact.
fn minimal_twos_complement(bytes: &[u8]) -> Vec<u8> {
    if bytes.is_empty() {
        return vec![0];
    }

    let is_negative = bytes[0] & 0x80 != 0;
    let pad_byte: u8 = if is_negative { 0xFF } else { 0x00 };

    let mut start = 0;
    while start < bytes.len() - 1 && bytes[start] == pad_byte {
        let next_sign = bytes[start + 1] & 0x80 != 0;
        if next_sign != is_negative {
            break;
        }
        start += 1;
    }

    bytes[start..].to_vec()
}

#[inline]
fn parse_fixed_from_bytes(bytes: &[u8], scale: u32, prefer_i64: bool) -> Result<i128, ArrowError> {
    if scale == 0 {
        return if prefer_i64 && bytes.len() <= 18 {
            parse_cell_int::<i64>(bytes).map(i128::from)
        } else {
            parse_cell_int::<i128>(bytes)
        };
    }
    let unsigned = bytes.strip_prefix(b"-");
    let negative = unsigned.is_some();
    let bytes = unsigned.unwrap_or(bytes);
    let (int_part, frac_part) = match memchr::memchr(b'.', bytes) {
        Some(pos) => (&bytes[..pos], &bytes[pos + 1..]),
        None => (bytes, &[] as &[u8]),
    };
    if int_part.is_empty() && frac_part.is_empty() {
        return Err(ArrowError::InvalidArgumentError(
            "empty numeric value".into(),
        ));
    }

    // The scale counts toward the unscaled width even when no fraction was sent.
    if prefer_i64 && int_part.len() + scale as usize <= 18 {
        parse_scaled_fixed(int_part, frac_part, negative, scale, |n| {
            10i64.checked_pow(n)
        })
        .map(i128::from)
    } else {
        parse_scaled_fixed(int_part, frac_part, negative, scale, |n| {
            10i128.checked_pow(n)
        })
    }
}

#[inline]
fn parse_scaled_fixed<T>(
    int_part: &[u8],
    frac_part: &[u8],
    negative: bool,
    scale: u32,
    pow10: impl Fn(u32) -> Option<T>,
) -> Result<T, ArrowError>
where
    T: From<u8> + CheckedMul + CheckedAdd + std::ops::Neg<Output = T>,
{
    let factor = pow10(scale).ok_or_else(numeric_value_out_of_range)?;
    let abs_int: T = parse_uint_bytes(int_part)?;
    let frac_scaled = if frac_part.is_empty() {
        T::from(0)
    } else if frac_part.len() >= scale as usize {
        parse_truncated_fraction(frac_part, scale as usize)?
    } else {
        let frac: T = parse_uint_bytes(frac_part)?;
        // The padded fraction is smaller than the scale factor.
        let padding =
            pow10(scale - frac_part.len() as u32).ok_or_else(numeric_value_out_of_range)?;
        frac * padding
    };

    let unscaled = abs_int
        .checked_mul(&factor)
        .and_then(|value| value.checked_add(&frac_scaled))
        .ok_or_else(numeric_value_out_of_range)?;
    Ok(if negative { -unscaled } else { unscaled })
}

#[inline]
fn parse_truncated_fraction<T>(bytes: &[u8], scale: usize) -> Result<T, ArrowError>
where
    T: From<u8> + CheckedMul + CheckedAdd,
{
    let (kept, discarded) = bytes.split_at(scale);
    let frac = parse_uint_bytes(kept)?;
    // Truncating digits must not hide malformed input.
    if !discarded.iter().all(u8::is_ascii_digit) {
        return Err(invalid_numeric_digit());
    }
    Ok(frac)
}

#[inline]
fn parse_uint_bytes<T>(bytes: &[u8]) -> Result<T, ArrowError>
where
    T: From<u8> + CheckedMul + CheckedAdd,
{
    let ten = T::from(10u8);
    let mut result = T::from(0u8);
    for &b in bytes {
        if !b.is_ascii_digit() {
            return Err(invalid_numeric_digit());
        }
        result = result
            .checked_mul(&ten)
            .and_then(|value| value.checked_add(&T::from(b - b'0')))
            .ok_or_else(numeric_value_out_of_range)?;
    }
    Ok(result)
}

fn invalid_numeric_digit() -> ArrowError {
    ArrowError::InvalidArgumentError("invalid digit in numeric value".into())
}

fn numeric_value_out_of_range() -> ArrowError {
    ArrowError::InvalidArgumentError("numeric value out of range".into())
}

#[inline]
fn parse_cell_int<T: std::str::FromStr<Err = std::num::ParseIntError>>(
    bytes: &[u8],
) -> Result<T, ArrowError> {
    use std::num::IntErrorKind::{NegOverflow, PosOverflow};

    if bytes.is_empty() || bytes == b"-" {
        return Err(ArrowError::InvalidArgumentError(
            "empty numeric value".into(),
        ));
    }
    match std::str::from_utf8(bytes)
        .ok()
        .filter(|text| !text.starts_with('+'))
        .map(str::parse)
    {
        Some(Ok(value)) => Ok(value),
        Some(Err(err)) if matches!(err.kind(), PosOverflow | NegOverflow) => {
            Err(numeric_value_out_of_range())
        }
        _ => Err(invalid_numeric_digit()),
    }
}

#[inline]
fn split_tz(cell: &[u8]) -> Result<(&[u8], i32), ArrowError> {
    match memchr::memchr(b' ', cell) {
        Some(pos) => {
            let tz = parse_cell_int(&cell[pos + 1..])?;
            if !(0..=TZ_OFFSET_MAX_RAW).contains(&tz) {
                return Err(ArrowError::InvalidArgumentError(
                    "TIMESTAMP_TZ offset out of range".into(),
                ));
            }
            Ok((&cell[..pos], tz))
        }
        None => Ok((cell, TZ_OFFSET_BIAS_MINUTES)),
    }
}

fn parse_epoch_fraction(bytes: &[u8], scale: u64) -> Result<(i64, i32), ArrowError> {
    let negative = bytes.first() == Some(&b'-');
    let (epoch_part, frac_part) = match memchr::memchr(b'.', bytes) {
        Some(pos) => (&bytes[..pos], &bytes[pos + 1..]),
        None => (bytes, &[] as &[u8]),
    };
    let mut epoch: i64 = parse_cell_int(epoch_part)?;
    let mut fraction: i32 = if frac_part.is_empty() {
        0
    } else {
        let scale_usize = scale as usize;
        if frac_part.len() >= scale_usize {
            parse_truncated_fraction(frac_part, scale_usize)?
        } else {
            let base: i32 = parse_uint_bytes(frac_part)?;
            base * 10i32.pow((scale_usize - frac_part.len()) as u32)
        }
    };
    if negative && fraction != 0 {
        epoch = epoch
            .checked_sub(1)
            .ok_or_else(numeric_value_out_of_range)?;
        fraction = 10i32.pow(scale as u32) - fraction;
    }
    Ok((epoch, fraction))
}

fn scale_epoch(seconds: i64, fraction: i32, scale: u64) -> Result<i64, ArrowError> {
    let factor = 10i64.pow(scale as u32);
    let fraction = i64::from(fraction);
    // Scaling a floor-normalized negative epoch can underflow even when adding
    // the fraction would bring the result back into range.
    let (seconds, fraction) = if seconds < 0 && fraction != 0 {
        (seconds + 1, fraction - factor)
    } else {
        (seconds, fraction)
    };
    seconds
        .checked_mul(factor)
        .and_then(|value| value.checked_add(fraction))
        .ok_or_else(numeric_value_out_of_range)
}

fn parse_time(bytes: &[u8], scale: u64) -> Result<i64, ArrowError> {
    let (seconds, fraction) = parse_epoch_fraction(bytes, scale)?;
    // Truncating fractional digits must not turn a negative time into zero.
    if !(0..86_400).contains(&seconds)
        || (bytes.starts_with(b"-") && bytes.iter().any(|byte| matches!(byte, b'1'..=b'9')))
    {
        return Err(ArrowError::InvalidArgumentError(
            "TIME value out of range".into(),
        ));
    }
    scale_epoch(seconds, fraction, scale)
}

#[cfg(test)]
mod tests {
    use super::*;
    use arrow::array::{
        Array, BooleanArray, FixedSizeListArray, Float32Array, Float64Array, Int32Array,
        Int64Array, StringArray,
    };

    fn parse(row_types: Vec<RowType>, data: &[u8]) -> Vec<RecordBatch> {
        let parser = JsonChunkParser { row_types };
        parser
            .parse_chunk(data.to_vec())
            .expect("parse_chunk failed")
    }

    #[test]
    fn fixed_integers_scale0() {
        let rt = vec![RowType::fixed("n", true, 10, 0)];
        let data = b"[\"42\"],\n[\"-7\"],\n[\"0\"],\n[null],\n";
        let batches = parse(rt, data);
        assert_eq!(batches.len(), 1);
        let col = batches[0]
            .column(0)
            .as_any()
            .downcast_ref::<Int64Array>()
            .unwrap();
        assert_eq!(col.len(), 4);
        assert_eq!(col.value(0), 42);
        assert_eq!(col.value(1), -7);
        assert_eq!(col.value(2), 0);
        assert!(col.is_null(3));
    }

    #[test]
    fn fixed_decimals_scale2() {
        let rt = vec![RowType::fixed("d", true, 10, 2)];
        let data = br#"["3.14"], ["-0.01"], ["-.5"], ["7.123"], ["4."], [null]"#;
        let batches = parse(rt, data);
        let col = batches[0]
            .column(0)
            .as_any()
            .downcast_ref::<Int64Array>()
            .unwrap();
        assert_eq!(
            col.iter().collect::<Vec<_>>(),
            [Some(314), Some(-1), Some(-50), Some(712), Some(400), None],
        );
    }

    #[test_case::test_case(0, "340282366920938463463374607431768211457" ; "integer_digits")]
    #[test_case::test_case(2, "340282366920938463463374607431768211457.00" ; "scaled_digits")]
    #[test_case::test_case(38, "2" ; "scale_multiplication")]
    #[test_case::test_case(1, "17014118346046923173168730371588410572.8" ; "fraction_addition")]
    fn fixed_rejects_overflow(scale: u64, cell: &str) {
        let parser = JsonChunkParser {
            row_types: vec![RowType::fixed("n", true, 38, scale)],
        };
        let result = parser.parse_chunk(format!(r#"["{cell}"]"#).into_bytes());
        assert!(
            matches!(result, Err(ArrowError::InvalidArgumentError(_))),
            "expected NUMBER overflow, got {result:?}",
        );
    }

    #[test_case::test_case(4_294_967_296, br#"[null,"1"]"# ; "truncating_scale")]
    #[test_case::test_case(4_294_967_296, b"" ; "truncating_scale_empty")]
    #[test_case::test_case(39, br#"[null,"1"]"# ; "unsupported_scale")]
    #[test_case::test_case(39, b"" ; "unsupported_scale_empty")]
    fn remote_chunk_rejects_invalid_fixed_scale(scale: u64, data: &[u8]) {
        let parser = JsonChunkParser {
            row_types: vec![
                RowType::boolean("b", true),
                RowType::fixed("n", true, 38, scale),
            ],
        };
        let error = parser.parse_chunk(data.to_vec()).unwrap_err();
        assert_scale_error(error, 1, "NUMBER", 38);
    }

    #[test_case::test_case(4_294_967_296, true ; "truncating_scale")]
    #[test_case::test_case(4_294_967_296, false ; "truncating_scale_empty")]
    #[test_case::test_case(39, true ; "unsupported_scale")]
    #[test_case::test_case(39, false ; "unsupported_scale_empty")]
    fn inline_rowset_rejects_invalid_fixed_scale(scale: u64, has_row: bool) {
        let row_types = [RowType::fixed("n", true, 38, scale)];
        let rowset = if has_row {
            vec![vec![Some("1".to_owned())]]
        } else {
            vec![]
        };
        match convert_string_rowset_to_arrow_reader(&rowset, &row_types) {
            Err(ChunkError::ChunkRead { source, .. }) => {
                assert_scale_error(source, 0, "NUMBER", 38)
            }
            Err(error) => panic!("expected a chunk read error, got {error:?}"),
            Ok(_) => panic!("accepted invalid FIXED scale {scale}"),
        }
    }

    #[test_case::test_case(0, 1, "1", 1 ; "integer")]
    #[test_case::test_case(18, 1, "1", 1_000_000_000_000_000_000 ; "scale_above_precision")]
    #[test_case::test_case(38, 38, "0.1", 10i128.pow(37) ; "max_decimal_scale")]
    fn supported_fixed_scales_preserve_values(scale: u64, precision: u64, cell: &str, value: i128) {
        let row_types = vec![RowType::fixed("n", true, precision, scale)];
        let rowset = [vec![Some(cell.to_owned())]];
        let inline = convert_string_rowset_to_arrow_reader(&rowset, &row_types)
            .unwrap()
            .next()
            .unwrap()
            .unwrap();
        let batches = parse(row_types, format!(r#"["{cell}"]"#).as_bytes());
        assert_eq!(inline, batches[0]);

        let column = inline.column(0).as_any();
        if scale == 38 {
            let column = column
                .downcast_ref::<arrow::array::Decimal128Array>()
                .unwrap();
            assert_eq!(column.data_type(), &DataType::Decimal128(38, 38));
            assert_eq!(column.value(0), value);
        } else {
            let column = column.downcast_ref::<Int64Array>().unwrap();
            assert_eq!(i128::from(column.value(0)), value);
        }
    }

    #[test]
    fn fixed_rejects_malformed_integer_cells() {
        let parser = JsonChunkParser {
            row_types: vec![RowType::fixed("n", true, 38, 0)],
        };
        let accepted: Vec<_> = [
            r#"["1a"]"#,
            r#"[""]"#,
            r#"["-"]"#,
            r#"["99999999999999999999"], ["-"]"#,
        ]
        .into_iter()
        .filter(|data| {
            !matches!(
                parser.parse_chunk(data.as_bytes().to_vec()),
                Err(ArrowError::InvalidArgumentError(_))
            )
        })
        .collect();
        assert!(accepted.is_empty(), "malformed chunks: {accepted:?}");
    }

    #[test]
    fn fixed_rejects_malformed_fractional_cells() {
        let parser = JsonChunkParser {
            row_types: vec![RowType::fixed("n", true, 38, 2)],
        };
        let accepted: Vec<_> = ["1.a", "1.23a", "1.23.4", ".", "-.", "", "-"]
            .into_iter()
            .flat_map(|cell| {
                // Exercise both before and after the column has promoted to Decimal128.
                [
                    format!(r#"["{cell}"]"#),
                    format!(r#"["9999999999999999999"], ["{cell}"]"#),
                ]
            })
            .filter(|data| {
                !matches!(
                    parser.parse_chunk(data.as_bytes().to_vec()),
                    Err(ArrowError::InvalidArgumentError(_))
                )
            })
            .collect();
        assert!(accepted.is_empty(), "malformed chunks: {accepted:?}");
    }

    #[test]
    fn fixed_scale_can_promote_a_short_cell() {
        let rt = vec![RowType::fixed("n", true, 38, 18)];
        let batches = parse(rt, br#"["10"]"#);
        let col = batches[0]
            .column(0)
            .as_any()
            .downcast_ref::<arrow::array::Decimal128Array>()
            .unwrap();
        assert_eq!(col.data_type(), &DataType::Decimal128(38, 18));
        assert_eq!(col.value(0), 10_000_000_000_000_000_000);
    }

    #[test]
    fn fixed_scale_promotion_preserves_earlier_rows() {
        let rt = vec![RowType::fixed("n", true, 38, 18)];
        let batches = parse(
            rt,
            br#"["-0.1"], [null], ["1"], ["10"], ["0.1234567890123456789"]"#,
        );
        let col = batches[0]
            .column(0)
            .as_any()
            .downcast_ref::<arrow::array::Decimal128Array>()
            .unwrap();
        assert_eq!(
            col.iter().collect::<Vec<_>>(),
            [
                Some(-100_000_000_000_000_000),
                None,
                Some(1_000_000_000_000_000_000),
                Some(10_000_000_000_000_000_000),
                Some(123_456_789_012_345_678),
            ],
        );
    }

    #[test]
    fn fixed_i64_to_i128_promotion() {
        let rt = vec![RowType::fixed("big", true, 38, 0)];
        let data = b"[\"5\"],\n[\"99999999999999999999\"],\n[null],\n";
        let batches = parse(rt, data);
        let col = batches[0]
            .column(0)
            .as_any()
            .downcast_ref::<arrow::array::Decimal128Array>()
            .unwrap();
        assert_eq!(col.len(), 3);
        assert_eq!(col.value(0), 5);
        assert_eq!(col.value(1), 99999999999999999999i128);
        assert!(col.is_null(2));
    }

    #[test]
    fn text_values_and_nulls() {
        let rt = vec![RowType::text("t", true, 64, 256)];
        let data = b"[\"hello\"],\n[null],\n[\"world\"],\n";
        let batches = parse(rt, data);
        let col = batches[0]
            .column(0)
            .as_any()
            .downcast_ref::<StringArray>()
            .unwrap();
        assert_eq!(col.value(0), "hello");
        assert!(col.is_null(1));
        assert_eq!(col.value(2), "world");
    }

    #[test]
    fn ip_address_values_stay_canonical_text() {
        let rt = vec![RowType::ip_address("ip", true)];
        let data = b"[\"192.168.0.1\"],\n[null],\n[\"2001:db8::1\"],\n";
        let batches = parse(rt, data);
        let field = batches[0].schema().field(0).clone();
        assert_eq!(
            field.metadata().get("logicalType"),
            Some(&"IPADDRESS".to_string())
        );
        let col = batches[0]
            .column(0)
            .as_any()
            .downcast_ref::<StringArray>()
            .unwrap();
        assert_eq!(col.value(0), "192.168.0.1");
        assert!(col.is_null(1));
        assert_eq!(col.value(2), "2001:db8::1");
    }

    #[test]
    fn single_line_comma_separated_rows() {
        // Real Snowflake JSON result chunks are a single line of comma-separated
        // row arrays with NO newline delimiters and spaces inside the arrays.
        // The parser must emit every row, not just the first.
        let rt = vec![
            RowType::text("name", true, 64, 256),
            RowType::text("size", true, 64, 256),
        ];
        let data = br#"[ "a/f0.csv", "32" ], [ "a/f1.csv", "64" ], [ "a/f2.csv", null ]"#;
        let batches = parse(rt, data);
        let total: usize = batches.iter().map(|b| b.num_rows()).sum();
        assert_eq!(total, 3, "all single-line rows must be parsed");
        let names = batches[0]
            .column(0)
            .as_any()
            .downcast_ref::<StringArray>()
            .unwrap();
        assert_eq!(names.value(0), "a/f0.csv");
        assert_eq!(names.value(1), "a/f1.csv");
        assert_eq!(names.value(2), "a/f2.csv");
        let sizes = batches[0]
            .column(1)
            .as_any()
            .downcast_ref::<StringArray>()
            .unwrap();
        assert_eq!(sizes.value(0), "32");
        assert_eq!(sizes.value(1), "64");
        assert!(sizes.is_null(2));
    }

    #[test]
    fn brackets_inside_string_values_do_not_split_rows() {
        // A `]` or `[` inside a quoted value must not be treated as a row
        // boundary by the depth scanner.
        let rt = vec![RowType::text("t", true, 64, 256)];
        let data = br#"[ "a]b[c" ], [ "x,y]z" ]"#;
        let batches = parse(rt, data);
        let col = batches[0]
            .column(0)
            .as_any()
            .downcast_ref::<StringArray>()
            .unwrap();
        assert_eq!(col.len(), 2);
        assert_eq!(col.value(0), "a]b[c");
        assert_eq!(col.value(1), "x,y]z");
    }

    #[test]
    fn boolean_values() {
        let rt = vec![RowType::boolean("b", true)];
        let data = b"[\"true\"],\n[\"false\"],\n[\"1\"],\n[\"0\"],\n[null],\n";
        let batches = parse(rt, data);
        let col = batches[0]
            .column(0)
            .as_any()
            .downcast_ref::<BooleanArray>()
            .unwrap();
        assert!(col.value(0));
        assert!(!col.value(1));
        assert!(col.value(2));
        assert!(!col.value(3));
        assert!(col.is_null(4));
    }

    #[test]
    fn real_values() {
        let rt = vec![RowType::real("r", true)];
        let data = b"[\"1.5\"],\n[\"-2.25\"],\n[null],\n";
        let batches = parse(rt, data);
        let col = batches[0]
            .column(0)
            .as_any()
            .downcast_ref::<Float64Array>()
            .unwrap();
        assert!((col.value(0) - 1.5).abs() < f64::EPSILON);
        assert!((col.value(1) + 2.25).abs() < f64::EPSILON);
        assert!(col.is_null(2));
    }

    #[test]
    fn real_rejects_overflow_but_preserves_explicit_non_finite_values() {
        let row_types = vec![RowType::real("r", true)];
        let batches = parse(
            row_types.clone(),
            br#"["inf"], ["+INF"], ["-iNF"], ["Infinity"], ["+iNfInItY"], ["-INFINITY"],
                ["NaN"], ["+nAn"], ["-NAN"], ["1.7976931348623157e308"], ["-1.7976931348623157e308"]"#,
        );
        let col = batches[0]
            .column(0)
            .as_any()
            .downcast_ref::<Float64Array>()
            .unwrap();
        assert_eq!(
            &col.values()[..6],
            &[
                f64::INFINITY,
                f64::INFINITY,
                f64::NEG_INFINITY,
                f64::INFINITY,
                f64::INFINITY,
                f64::NEG_INFINITY,
            ],
        );
        assert!(col.values()[6..9].iter().all(|v| v.is_nan()));
        assert_eq!(&col.values()[9..], &[f64::MAX, -f64::MAX]);

        let parser = JsonChunkParser { row_types };
        let results = [br#"["1e309"]"#.as_slice(), br#"["-1e309"]"#]
            .map(|data| parser.parse_chunk(data.to_vec()));
        assert!(
            results
                .iter()
                .all(|result| matches!(result, Err(ArrowError::InvalidArgumentError(_)))),
            "expected REAL overflow errors, got {results:?}",
        );
    }

    #[test]
    fn time_rejects_wrapping_seconds() {
        let parser = JsonChunkParser {
            row_types: vec![RowType::time("t", true, 0)],
        };
        let result = parser.parse_chunk(br#"["4294967297"]"#.to_vec());
        assert!(
            matches!(result, Err(ArrowError::InvalidArgumentError(_))),
            "expected 4294967297 to fail for TIME(0), got {result:?}",
        );
    }

    #[test]
    fn time_values_preserve_scale() {
        let data = br#"["0"], ["86399"], ["86399.999999999"], ["0.0075"], ["12.4"], ["-0.000"]"#;
        for (scale, expected) in [
            (0, [0, 86_399, 86_399, 0, 12, 0]),
            (3, [0, 86_399_000, 86_399_999, 7, 12_400, 0]),
            (
                9,
                [
                    0,
                    86_399_000_000_000,
                    86_399_999_999_999,
                    7_500_000,
                    12_400_000_000,
                    0,
                ],
            ),
        ] {
            let batches = parse(vec![RowType::time("t", true, scale)], data);
            let col = batches[0].column(0).as_any();
            let actual: Vec<i64> = if scale == 9 {
                col.downcast_ref::<Int64Array>().unwrap().values().to_vec()
            } else {
                col.downcast_ref::<Int32Array>()
                    .unwrap()
                    .values()
                    .iter()
                    .copied()
                    .map(i64::from)
                    .collect()
            };
            assert_eq!(actual, expected, "TIME({scale})");
        }
    }

    #[test_case::test_case(0 ; "seconds")]
    #[test_case::test_case(3 ; "milliseconds")]
    #[test_case::test_case(9 ; "nanoseconds")]
    fn time_rejects_out_of_range(scale: u64) {
        let parser = JsonChunkParser {
            row_types: vec![RowType::time("t", true, scale)],
        };
        for cell in ["86400", "-1", "-0.0000000001"] {
            assert!(
                matches!(
                    parser.parse_chunk(format!(r#"["{cell}"]"#).into_bytes()),
                    Err(ArrowError::InvalidArgumentError(_))
                ),
                "expected {cell} to fail for TIME({scale})",
            );
        }
    }

    #[test_case::test_case(RowType::date("d", true), "4294967297" ; "date_days")]
    #[test_case::test_case(RowType::timestamp_ntz("ts", true, 3), "9223372036854776" ; "ntz_scale_multiplication")]
    #[test_case::test_case(RowType::timestamp_ltz("ts", true, 3), "9223372036854775.808" ; "ltz_fraction_addition")]
    #[test_case::test_case(RowType::timestamp_tz("ts", true, 3), "9223372036854776 1440" ; "tz_scale_multiplication")]
    #[test_case::test_case(RowType::timestamp_ntz("ts", true, 9), "18446744073709551617" ; "ntz_struct_seconds")]
    #[test_case::test_case(RowType::timestamp_ltz("ts", true, 9), "-9223372036854775808.000000001" ; "ltz_struct_fraction_below_minimum")]
    #[test_case::test_case(RowType::timestamp_tz("ts", true, 9), "0 4294967297" ; "tz_struct_offset")]
    fn temporal_cells_reject_overflow(row_type: RowType, cell: &str) {
        let parser = JsonChunkParser {
            row_types: vec![row_type],
        };
        assert!(
            matches!(
                parser.parse_chunk(format!(r#"["{cell}"]"#).into_bytes()),
                Err(ArrowError::InvalidArgumentError(_))
            ),
            "expected {cell} to fail",
        );
    }

    #[test_case::test_case(RowType::date("d", true), &["-", ""] ; "date_days")]
    #[test_case::test_case(RowType::time("t", true, 0), &["-", ""] ; "time_seconds")]
    #[test_case::test_case(RowType::timestamp_ntz("ts", true, 0), &["-", ""] ; "ntz_epoch")]
    #[test_case::test_case(RowType::timestamp_ltz("ts", true, 9), &["-.1", ".1", "18446744073709551617"] ; "ltz_epoch")]
    #[test_case::test_case(RowType::timestamp_tz("ts", true, 9), &["- 1440", " 1440", "18446744073709551617 1440"] ; "tz_epoch")]
    #[test_case::test_case(RowType::timestamp_tz("ts", true, 3), &["0 -", "0 "] ; "tz_offset")]
    #[test_case::test_case(RowType::time("t", true, 0), &["1.-", "1.1-"] ; "time_discarded_fraction")]
    #[test_case::test_case(RowType::timestamp_ntz("ts", true, 3), &["1.000-", "1.000x"] ; "timestamp_discarded_fraction")]
    #[test_case::test_case(RowType::interval_year_month("i", true, 4, 0), &["-", "", "18446744073709551617"] ; "interval_year_month")]
    #[test_case::test_case(RowType::interval_day_second("i", true, 153, 9), &["-", "", "340282366920938463463374607431768211457"] ; "interval_day_second")]
    fn temporal_cells_reject_malformed_parts(row_type: RowType, cells: &[&str]) {
        let parser = JsonChunkParser {
            row_types: vec![row_type],
        };
        for cell in cells {
            let result = parser.parse_chunk(format!(r#"["{cell}"]"#).into_bytes());
            assert!(
                matches!(result, Err(ArrowError::InvalidArgumentError(_))),
                "expected {cell:?} to fail, got {result:?}",
            );
        }
    }

    #[test_case::test_case(RowType::time("t", true, 10), "1.1" ; "time")]
    #[test_case::test_case(RowType::timestamp_ntz("ntz", true, 10), "1.1" ; "ntz")]
    #[test_case::test_case(RowType::timestamp_ltz("ltz", true, 10), "1.1" ; "ltz")]
    #[test_case::test_case(RowType::timestamp_tz("tz", true, 10), "1.1 1500" ; "tz")]
    fn remote_chunk_rejects_invalid_temporal_scale(row_type: RowType, cell: &str) {
        let parser = JsonChunkParser {
            row_types: vec![row_type],
        };
        for data in [format!(r#"["{cell}"]"#).into_bytes(), vec![]] {
            let error = parser.parse_chunk(data).unwrap_err();
            assert_scale_error(error, 0, "temporal", 9);
        }
    }

    #[test_case::test_case(RowType::time("t", true, 10), "1.1" ; "time")]
    #[test_case::test_case(RowType::timestamp_ntz("ntz", true, 10), "1.1" ; "ntz")]
    #[test_case::test_case(RowType::timestamp_ltz("ltz", true, 10), "1.1" ; "ltz")]
    #[test_case::test_case(RowType::timestamp_tz("tz", true, 10), "1.1 1500" ; "tz")]
    fn inline_rowset_rejects_invalid_temporal_scale(row_type: RowType, cell: &str) {
        for rowset in [vec![vec![Some(cell.to_owned())]], vec![]] {
            let result =
                convert_string_rowset_to_arrow_reader(&rowset, std::slice::from_ref(&row_type));
            match result {
                Err(ChunkError::ChunkRead { source, .. }) => {
                    assert_scale_error(source, 0, "temporal", 9);
                }
                Err(error) => panic!("expected a chunk read error, got {error:?}"),
                Ok(_) => panic!("accepted invalid temporal scale for {row_type:?}"),
            }
        }
    }

    fn assert_scale_error(error: ArrowError, col_idx: usize, kind: &str, max_scale: u64) {
        match error {
            ArrowError::InvalidArgumentError(message) => {
                assert!(
                    message.contains(&format!("Column {col_idx}"))
                        && message.contains(&format!("invalid {kind} scale"))
                        && message.contains(&format!("0..={max_scale}")),
                    "unexpected metadata error: {message}",
                );
            }
            error => panic!("expected an invalid argument error, got {error:?}"),
        }
    }

    #[test]
    fn json_result_errors_do_not_disclose_cell_values_or_column_names() {
        let name = "private_result_column";
        let cases = [
            (RowType::fixed(name, true, 38, 0), Some("12345x_number")),
            (
                RowType::fixed(name, true, 38, 2),
                Some("12345x_scaled_number"),
            ),
            (RowType::real(name, true), Some("12345x_real")),
            (RowType::boolean(name, true), Some("distinctive_boolean")),
            (RowType::date(name, true), Some("12345x_date")),
            (RowType::time(name, true, 3), Some("12345x_time")),
            (
                RowType::timestamp_ntz(name, true, 3),
                Some("12345x_timestamp_ntz"),
            ),
            (
                RowType::timestamp_ltz(name, true, 9),
                Some("12345x_timestamp_ltz"),
            ),
            (
                RowType::timestamp_tz(name, true, 9),
                Some("12345x_timestamp_tz"),
            ),
            (RowType::binary(name, true, 16, 16), Some("@1")),
            (
                RowType::interval_year_month(name, true, 4, 0),
                Some("12345x_year_month"),
            ),
            (
                RowType::interval_day_second(name, true, 153, 9),
                Some("12345x_day_second"),
            ),
            (RowType::decfloat(name, true, 38), Some("12345x_decfloat")),
            (
                RowType::vector(name, true, 2, VectorElementType::Int32),
                Some("\"distinctive_vector\""),
            ),
            (RowType::fixed(name, true, 38, 39), Some("12345")),
            (RowType::time(name, true, 10), Some("12345.6")),
            (RowType::boolean(name, false), None),
        ];
        for (row_type, cell) in cases {
            let parser = JsonChunkParser {
                row_types: vec![row_type],
            };
            let data = serde_json::to_vec(&[cell]).unwrap();
            let remote = parser.parse_chunk(data).unwrap_err();
            let inline_rowset = [vec![cell.map(str::to_owned)]];
            let inline = convert_string_rowset_to_arrow_reader(&inline_rowset, &parser.row_types)
                .err()
                .expect("inline decoder accepted invalid input");
            let ChunkError::ChunkRead { source, .. } = &inline else {
                panic!("expected a chunk read error, got {inline:?}");
            };
            for message in [remote.to_string(), inline.to_string(), source.to_string()] {
                assert!(!message.contains(name), "{message}");
                if let Some(cell) = cell {
                    assert!(!message.contains(cell), "{message}");
                }
                // The hex decoder reported just the first invalid character.
                assert!(!message.contains('@'), "{message}");
            }
        }
    }

    #[test]
    fn malformed_json_chunk_error_does_not_disclose_nearby_cells() {
        let parser = JsonChunkParser {
            row_types: vec![
                RowType::text("first", true, 8, 8),
                RowType::text("second", true, 8, 8),
            ],
        };
        let error = parser.parse_chunk(br#"["zxq","\q"]"#.to_vec()).unwrap_err();
        assert!(matches!(error, ArrowError::ExternalError(_)));
        assert!(!error.to_string().contains("zxq"), "{error}");
    }

    #[test_case::test_case(0, 1 ; "seconds")]
    #[test_case::test_case(3, 1_123 ; "milliseconds")]
    #[test_case::test_case(9, 1_123_456_789 ; "nanoseconds")]
    fn supported_temporal_scales_preserve_layout_and_precision(scale: u64, scaled: i64) {
        use arrow::array::StructArray;

        let row_types = vec![
            RowType::time("t", true, scale),
            RowType::timestamp_ntz("ntz", true, scale),
            RowType::timestamp_ltz("ltz", true, scale),
            RowType::timestamp_tz("tz", true, scale),
        ];
        let cells = [
            "1.123456789",
            "1.123456789",
            "1.123456789",
            "1.123456789 1500",
        ];
        let data = serde_json::to_vec(&cells).unwrap();
        let rowset = [cells.map(|cell| Some(cell.to_owned())).to_vec()];
        let inline = convert_string_rowset_to_arrow_reader(&rowset, &row_types)
            .unwrap()
            .next()
            .unwrap()
            .unwrap();
        let batches = parse(row_types, &data);
        assert_eq!(inline, batches[0]);

        let i32_value =
            |col: &dyn Array| col.as_any().downcast_ref::<Int32Array>().unwrap().value(0);
        let i64_value =
            |col: &dyn Array| col.as_any().downcast_ref::<Int64Array>().unwrap().value(0);
        let cols = inline.columns();
        if scale == 9 {
            assert_eq!(i64_value(cols[0].as_ref()), scaled);
            for col in &cols[1..] {
                let parts = col.as_any().downcast_ref::<StructArray>().unwrap();
                assert_eq!(i64_value(parts.column(0).as_ref()), 1);
                assert_eq!(i32_value(parts.column(1).as_ref()), 123_456_789);
            }
        } else {
            assert_eq!(i64::from(i32_value(cols[0].as_ref())), scaled);
            assert_eq!(i64_value(cols[1].as_ref()), scaled);
            assert_eq!(i64_value(cols[2].as_ref()), scaled);
        }
        let tz = cols[3].as_any().downcast_ref::<StructArray>().unwrap();
        let (epoch, tz_index) = if scale == 9 { (1, 2) } else { (scaled, 1) };
        assert_eq!(i64_value(tz.column(0).as_ref()), epoch);
        assert_eq!(i32_value(tz.column(tz_index).as_ref()), 1500);
    }

    #[test]
    fn temporal_timestamp_i64_preserves_scaled_limits() {
        let batches = parse(
            vec![RowType::timestamp_ntz("ts", true, 3)],
            br#"["-9223372036854775.808"], ["9223372036854775.807"]"#,
        );
        let col = batches[0]
            .column(0)
            .as_any()
            .downcast_ref::<Int64Array>()
            .unwrap();
        assert_eq!(col.values().as_ref(), &[i64::MIN, i64::MAX]);
    }

    #[test]
    fn date_values() {
        let rt = vec![RowType::date("d", true)];
        let data = b"[\"19000\"],\n[null],\n[\"0\"],\n[\"-1\"],\n";
        let batches = parse(rt, data);
        let col = batches[0]
            .column(0)
            .as_any()
            .downcast_ref::<arrow::array::PrimitiveArray<arrow::datatypes::Date32Type>>()
            .unwrap();
        assert_eq!(col.value(0), 19000);
        assert!(col.is_null(1));
        assert_eq!(col.value(2), 0);
        assert_eq!(col.value(3), -1);
    }

    #[test]
    fn timestamp_i64_scale3() {
        let rt = vec![RowType::timestamp_ntz("ts", true, 3)];
        let data = b"[\"1609459200.123\"],\n[null],\n";
        let batches = parse(rt, data);
        let col = batches[0]
            .column(0)
            .as_any()
            .downcast_ref::<Int64Array>()
            .unwrap();
        assert_eq!(col.value(0), 1609459200 * 1000 + 123);
        assert!(col.is_null(1));
    }

    #[test]
    fn timestamp_tz2_scale3() {
        let rt = vec![RowType::timestamp_tz("ts", true, 3)];
        let data = b"[\"1609459200.123 1500\"],\n[null],\n";
        let batches = parse(rt, data);
        let col = batches[0]
            .column(0)
            .as_any()
            .downcast_ref::<arrow::array::StructArray>()
            .unwrap();
        assert_eq!(col.len(), 2);
        assert!(!col.is_null(0));
        assert!(col.is_null(1));
        let epoch = col.column(0).as_any().downcast_ref::<Int64Array>().unwrap();
        assert_eq!(epoch.value(0), 1609459200 * 1000 + 123);
        let tz = col.column(1).as_any().downcast_ref::<Int32Array>().unwrap();
        assert_eq!(tz.value(0), 1500);
    }

    #[test_case::test_case(3, -1 ; "two_children_below_range")]
    #[test_case::test_case(3, 2881 ; "two_children_above_range")]
    #[test_case::test_case(9, -1 ; "three_children_below_range")]
    #[test_case::test_case(9, 2881 ; "three_children_above_range")]
    fn timestamp_tz_rejects_out_of_range_timezone(scale: u64, offset: i32) {
        let parser = JsonChunkParser {
            row_types: vec![RowType::timestamp_tz("ts", true, scale)],
        };
        let result = parser.parse_chunk(format!(r#"["0 {offset}"]"#).into_bytes());
        assert!(
            matches!(result, Err(ArrowError::InvalidArgumentError(_))),
            "expected an out-of-range offset error, got {result:?}",
        );
    }

    #[test_case::test_case(3, 1 ; "two_children")]
    #[test_case::test_case(9, 2 ; "three_children")]
    fn timestamp_tz_preserves_valid_timezone_tokens(scale: u64, timezone_index: usize) {
        let batches = parse(
            vec![RowType::timestamp_tz("ts", true, scale)],
            br#"["0 0"], ["0 1440"], ["0 2880"], ["0"]"#,
        );
        let column = batches[0]
            .column(0)
            .as_any()
            .downcast_ref::<arrow::array::StructArray>()
            .unwrap();
        let timezone = column
            .column(timezone_index)
            .as_any()
            .downcast_ref::<Int32Array>()
            .unwrap();
        assert_eq!(timezone.values().as_ref(), &[0, 1440, 2880, 1440]);
    }

    #[test]
    fn timestamp_tz3_pre_epoch_fraction_floors_the_epoch() {
        let rt = vec![RowType::timestamp_tz("ts", true, 9)];
        let data = b"[\"-1.250000000 1440\"],\n";
        let batches = parse(rt, data);
        let col = batches[0]
            .column(0)
            .as_any()
            .downcast_ref::<arrow::array::StructArray>()
            .unwrap();
        let epoch = col.column(0).as_any().downcast_ref::<Int64Array>().unwrap();
        let frac = col.column(1).as_any().downcast_ref::<Int32Array>().unwrap();
        assert_eq!(epoch.value(0), -2);
        assert_eq!(frac.value(0), 750_000_000);
    }

    #[test]
    fn timestamp_i64_negative_subsecond_scale3() {
        let rt = vec![RowType::timestamp_ntz("ts", true, 3)];
        let data = b"[\"-1.750\"],\n[\"-0.001\"],\n";
        let batches = parse(rt, data);
        let col = batches[0]
            .column(0)
            .as_any()
            .downcast_ref::<Int64Array>()
            .unwrap();
        assert_eq!(col.value(0), -1750);
        assert_eq!(col.value(1), -1);
    }

    #[test]
    fn timestamp_struct_negative_subsecond_scale9() {
        let rt = vec![RowType::timestamp_ntz("ts", true, 9)];
        let data = b"[\"-0.999999999\"],\n[\"-62030905199.000000001\"],\n";
        let batches = parse(rt, data);
        let col = batches[0]
            .column(0)
            .as_any()
            .downcast_ref::<arrow::array::StructArray>()
            .unwrap();
        let epoch = col.column(0).as_any().downcast_ref::<Int64Array>().unwrap();
        let frac = col.column(1).as_any().downcast_ref::<Int32Array>().unwrap();
        assert_eq!(epoch.value(0), -1);
        assert_eq!(frac.value(0), 1);
        assert_eq!(epoch.value(1), -62030905200);
        assert_eq!(frac.value(1), 999999999);
    }

    #[test]
    fn timestamp_tz2_pre_epoch_fraction_is_a_combined_scaled_epoch() {
        let rt = vec![RowType::timestamp_tz("ts", true, 3)];
        let data = b"[\"-1.250 1440\"],\n";
        let batches = parse(rt, data);
        let col = batches[0]
            .column(0)
            .as_any()
            .downcast_ref::<arrow::array::StructArray>()
            .unwrap();
        let epoch = col.column(0).as_any().downcast_ref::<Int64Array>().unwrap();
        assert_eq!(epoch.value(0), -1250);
    }

    #[test]
    fn timestamp_tz2_negative_subsecond_scale3() {
        let rt = vec![RowType::timestamp_tz("ts", true, 3)];
        let data = b"[\"-1.750 1500\"],\n";
        let batches = parse(rt, data);
        let col = batches[0]
            .column(0)
            .as_any()
            .downcast_ref::<arrow::array::StructArray>()
            .unwrap();
        let epoch = col.column(0).as_any().downcast_ref::<Int64Array>().unwrap();
        let tz = col.column(1).as_any().downcast_ref::<Int32Array>().unwrap();
        assert_eq!(epoch.value(0), -1750);
        assert_eq!(tz.value(0), 1500);
    }

    #[test]
    fn timestamp_tz2_negative_fraction_only_floors_past_zero() {
        let rt = vec![RowType::timestamp_tz("ts", true, 3)];
        let data = b"[\"-0.250 1440\"],\n";
        let batches = parse(rt, data);
        let col = batches[0]
            .column(0)
            .as_any()
            .downcast_ref::<arrow::array::StructArray>()
            .unwrap();
        let epoch = col.column(0).as_any().downcast_ref::<Int64Array>().unwrap();
        assert_eq!(epoch.value(0), -250);
    }

    #[test]
    fn timestamp_tz3_negative_subsecond_scale9() {
        let rt = vec![RowType::timestamp_tz("ts", true, 9)];
        let data = b"[\"-0.999999999 1500\"],\n";
        let batches = parse(rt, data);
        let col = batches[0]
            .column(0)
            .as_any()
            .downcast_ref::<arrow::array::StructArray>()
            .unwrap();
        let epoch = col.column(0).as_any().downcast_ref::<Int64Array>().unwrap();
        let frac = col.column(1).as_any().downcast_ref::<Int32Array>().unwrap();
        let tz = col.column(2).as_any().downcast_ref::<Int32Array>().unwrap();
        assert_eq!(epoch.value(0), -1);
        assert_eq!(frac.value(0), 1);
        assert_eq!(tz.value(0), 1500);
    }

    #[test]
    fn empty_data_returns_empty_batch() {
        let rt = vec![RowType::text("c", false, 16, 64)];
        let batches = parse(rt, b"");
        assert_eq!(batches.len(), 1);
        assert_eq!(batches[0].num_rows(), 0);
    }

    #[test]
    fn column_count_mismatch_returns_error() {
        let rt = vec![
            RowType::text("a", false, 16, 64),
            RowType::text("b", false, 16, 64),
        ];
        let parser = JsonChunkParser { row_types: rt };
        let result = parser.parse_chunk(b"[\"only_one\"],\n".to_vec());
        assert!(result.is_err());
    }

    #[test]
    fn multi_row_multi_column() {
        let rt = vec![
            RowType::text("name", false, 64, 256),
            RowType::fixed("age", true, 5, 0),
        ];
        let data = b"[\"alice\",\"30\"],\n[\"bob\",null],\n[\"carol\",\"25\"],\n";
        let batches = parse(rt, data);
        assert_eq!(batches[0].num_rows(), 3);
        let names = batches[0]
            .column(0)
            .as_any()
            .downcast_ref::<StringArray>()
            .unwrap();
        assert_eq!(names.value(0), "alice");
        assert_eq!(names.value(1), "bob");
        assert_eq!(names.value(2), "carol");
        let ages = batches[0]
            .column(1)
            .as_any()
            .downcast_ref::<Int64Array>()
            .unwrap();
        assert_eq!(ages.value(0), 30);
        assert!(ages.is_null(1));
        assert_eq!(ages.value(2), 25);
    }

    #[test]
    fn vector_int_values_and_nulls() {
        let rt = vec![RowType::vector(
            "v",
            true,
            3,
            crate::query_types::VectorElementType::Int32,
        )];
        let data = b"[\"[1,2,3]\"],\n[null],\n[\"[-5,0,7]\"],\n";
        let batches = parse(rt, data);
        assert_eq!(batches.len(), 1);
        let col = batches[0]
            .column(0)
            .as_any()
            .downcast_ref::<arrow::array::FixedSizeListArray>()
            .unwrap();
        assert_eq!(col.len(), 3);
        assert!(!col.is_null(0));
        assert!(col.is_null(1));
        assert!(!col.is_null(2));

        let row0 = col.value(0);
        let row0 = row0.as_any().downcast_ref::<Int32Array>().unwrap();
        assert_eq!(row0.values(), &[1, 2, 3]);
        let row2 = col.value(2);
        let row2 = row2.as_any().downcast_ref::<Int32Array>().unwrap();
        assert_eq!(row2.values(), &[-5, 0, 7]);
    }

    #[test]
    fn vector_float_values_and_nulls() {
        let rt = vec![RowType::vector(
            "v",
            true,
            3,
            crate::query_types::VectorElementType::Float32,
        )];
        let data = b"[\"[1.5,2.5,3.5]\"],\n[null],\n";
        let batches = parse(rt, data);
        let col = batches[0]
            .column(0)
            .as_any()
            .downcast_ref::<arrow::array::FixedSizeListArray>()
            .unwrap();
        assert_eq!(col.len(), 2);
        assert!(!col.is_null(0));
        assert!(col.is_null(1));
        let row0 = col.value(0);
        let row0 = row0
            .as_any()
            .downcast_ref::<arrow::array::Float32Array>()
            .unwrap();
        assert_eq!(row0.values(), &[1.5f32, 2.5f32, 3.5f32]);
    }

    #[test]
    fn vector_rejects_element_overflow_but_preserves_boundaries() {
        let row_types = vec![
            RowType::vector("i", true, 1, VectorElementType::Int32),
            RowType::vector("f", true, 1, VectorElementType::Float32),
        ];
        let batches = parse(
            row_types.clone(),
            br#"["[-2147483648]","[-3.4028234663852886e38]"], ["[2147483647]","[3.4028234663852886e38]"]"#,
        );
        let ints = batches[0]
            .column(0)
            .as_any()
            .downcast_ref::<FixedSizeListArray>()
            .unwrap()
            .values()
            .as_any()
            .downcast_ref::<Int32Array>()
            .unwrap();
        let floats = batches[0]
            .column(1)
            .as_any()
            .downcast_ref::<FixedSizeListArray>()
            .unwrap()
            .values()
            .as_any()
            .downcast_ref::<Float32Array>()
            .unwrap();
        assert_eq!(ints.values(), &[i32::MIN, i32::MAX]);
        assert_eq!(floats.values(), &[-f32::MAX, f32::MAX]);

        let parser = JsonChunkParser { row_types };
        let results = [
            br#"["[2147483648]",null]"#.as_slice(),
            br#"["[-2147483649]",null]"#,
            br#"[null,"[1e39]"]"#,
            br#"[null,"[-1e39]"]"#,
        ]
        .map(|data| parser.parse_chunk(data.to_vec()));
        assert!(
            results
                .iter()
                .all(|result| matches!(result, Err(ArrowError::InvalidArgumentError(_)))),
            "expected VECTOR element overflow errors, got {results:?}",
        );
    }

    #[test]
    fn vector_dimension_mismatch_is_error() {
        let rt = vec![RowType::vector(
            "v",
            false,
            3,
            crate::query_types::VectorElementType::Int32,
        )];
        let data = b"[\"[1,2]\"],\n";
        let parser = JsonChunkParser { row_types: rt };
        let error = parser.parse_chunk(data.to_vec()).unwrap_err();
        match error {
            ArrowError::InvalidArgumentError(message) => {
                assert_eq!(
                    message,
                    "VECTOR element count does not match the declared dimension"
                );
            }
            error => panic!("expected an invalid argument error, got {error:?}"),
        }
    }

    #[test]
    fn vector_int_rejects_non_integer_element() {
        let rt = vec![RowType::vector(
            "v",
            false,
            2,
            crate::query_types::VectorElementType::Int32,
        )];
        let parser = JsonChunkParser { row_types: rt };
        let result = parser.parse_chunk(b"[\"[1,\\\"foo\\\"]\"],\n".to_vec());
        assert!(result.is_err());
    }

    #[test]
    fn vector_rejects_malformed_json_cell() {
        let rt = vec![RowType::vector(
            "v",
            false,
            2,
            crate::query_types::VectorElementType::Int32,
        )];
        let parser = JsonChunkParser { row_types: rt };
        let result = parser.parse_chunk(b"[\"not-json\"],\n".to_vec());
        assert!(result.is_err());
    }

    #[test]
    fn binary_hex_values() {
        let rt = vec![RowType::binary("bin", true, 16, 16)];
        let data = b"[\"48656C6C6F\"],\n[null],\n";
        let batches = parse(rt, data);
        let col = batches[0]
            .column(0)
            .as_any()
            .downcast_ref::<arrow::array::BinaryArray>()
            .unwrap();
        assert_eq!(col.value(0), b"Hello");
        assert!(col.is_null(1));
    }
}
