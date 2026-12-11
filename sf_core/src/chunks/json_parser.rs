use std::borrow::Cow;
use std::sync::Arc;

use arrow::array::{Array, RecordBatch, RecordBatchIterator, RecordBatchReader};
use arrow::datatypes::{
    DataType, Date32Type, Decimal128Type, Field, Fields, Float32Type, Int32Type, Int64Type, Schema,
};
use arrow::error::ArrowError;
use snafu::ResultExt;

use super::ChunkError;
use super::error::*;
use super::prefetch::ParseChunk;
use crate::arrow_utils::{create_field, create_field_with_type};
use crate::query_types::{RowType, VectorElementType};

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
    let capacity = rowset.len().max(64);
    let mut builders: Vec<ColumnBuilder> = row_types
        .iter()
        .map(|rt| ColumnBuilder::new(rt, capacity))
        .collect();

    for row in rowset {
        if row.len() != builders.len() {
            return Err(column_count_error(builders.len(), row.len())).context(ChunkReadSnafu);
        }
        for (builder, cell) in builders.iter_mut().zip(row) {
            match cell {
                None => builder.push_null(),
                Some(val) => builder.push_value(val).context(ChunkReadSnafu)?,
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
    fn parse_chunk(
        &self,
        data: Vec<u8>,
        expected_rows: Option<i32>,
    ) -> Result<Vec<RecordBatch>, ArrowError> {
        let expected_cols = self.row_types.len();
        // Checked before the builders exist: a VECTOR column reserves its whole
        // dimension per row of capacity. A chunk with rows stops this scan at
        // its first bracket.
        if data.iter().copied().all(is_row_padding) {
            check_row_count(expected_rows, 0)?;
            return Ok(empty_batch_from_row_types(&self.row_types)?
                .into_iter()
                .collect());
        }
        // A DatabaseFetchChunk request that omits `columns` reaches here with rows
        // and no builders to decode them into.
        if expected_cols == 0 {
            return Err(malformed("chunk has data but no column metadata"));
        }

        // The body length overestimates wide rows badly, and a VECTOR column
        // multiplies the estimate by its dimension. Builders grow, so a wrong
        // advertised count still ends in the mismatch error below.
        let mut capacity_hint = (data.len() / (expected_cols * 8)).max(64);
        if let Some(rows) = expected_rows.and_then(|rows| usize::try_from(rows).ok()) {
            capacity_hint = capacity_hint.min(rows);
        }

        let mut builders: Vec<ColumnBuilder> = self
            .row_types
            .iter()
            .map(|rt| ColumnBuilder::new(rt, capacity_hint))
            .collect();

        let (row_count, replaced_rows) = parse_json_rows(&data, &mut builders)?;
        check_row_count(expected_rows, row_count)?;

        let batches = builders_to_batches(builders, &self.row_types)?;
        // Last, so a chunk that is rejected and downloaded again warns once.
        if replaced_rows > 0 {
            tracing::warn!(
                replaced_rows,
                row_count,
                "Replaced invalid UTF-8 in a JSON result chunk with U+FFFD"
            );
        }
        Ok(batches)
    }
}

fn malformed(detail: impl std::fmt::Display) -> ArrowError {
    ArrowError::JsonError(format!("Malformed JSON chunk: {detail}"))
}

fn check_row_count(expected_rows: Option<i32>, row_count: usize) -> Result<(), ArrowError> {
    match expected_rows {
        Some(expected_rows) if usize::try_from(expected_rows).ok() != Some(row_count) => {
            Err(malformed(format_args!(
                "expected {expected_rows} rows but got {row_count}"
            )))
        }
        _ => Ok(()),
    }
}

fn row_syntax_error(e: impl std::fmt::Display) -> ArrowError {
    ArrowError::JsonError(e.to_string())
}

fn column_count_error(expected: usize, actual: usize) -> ArrowError {
    ArrowError::JsonError(if actual > expected {
        format!("Row has more columns than expected ({expected})")
    } else {
        format!("Expected {expected} columns but got {actual}")
    })
}

/// Bytes allowed between rows that neither separate nor start one.
fn is_row_padding(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\r' | b'\n')
}

/// Scans JSON chunk bytes, dispatching each cell directly to column builders.
///
/// A Snowflake JSON result chunk is a sequence of row arrays separated by
/// commas, with NO outer brackets and NO guaranteed newline delimiters — the
/// whole chunk is typically a single line, e.g.
/// `[ "v1", "v2", null ], [ "v3", "v4", null ], ...`. We therefore delimit
/// rows by scanning for top-level `[...]` arrays (tracking bracket depth and
/// skipping brackets that appear inside JSON strings) rather than splitting on
/// `\n`. This also tolerates the legacy newline-delimited shape and a single
/// trailing comma, but requires a comma or newline between rows and rejects
/// leading or repeated commas.
///
/// Invalid UTF-8 inside a row is replaced with U+FFFD, as gosnowflake does.
/// Rows are scanned on the original bytes and replaced one at a time, so
/// reported offsets are offsets into `data` and a chunk full of invalid bytes
/// never exists in memory in its expanded form.
///
/// Returns the number of rows, and how many of them had bytes replaced.
fn parse_json_rows(
    data: &[u8],
    builders: &mut [ColumnBuilder],
) -> Result<(usize, usize), ArrowError> {
    enum DelimiterState {
        RowOnly,
        CommaOnly,
        RowOrComma,
    }

    let mut row_count: usize = 0;
    let mut replaced_rows: usize = 0;

    let mut depth: i32 = 0;
    let mut row_start: Option<usize> = None;
    let mut in_string = false;
    let mut escaped = false;
    let mut delimiter = DelimiterState::RowOnly;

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

        if depth == 0 {
            match b {
                b',' if !matches!(delimiter, DelimiterState::RowOnly) => {
                    delimiter = DelimiterState::RowOnly;
                    continue;
                }
                b'\n' => {
                    if matches!(delimiter, DelimiterState::CommaOnly) {
                        delimiter = DelimiterState::RowOrComma;
                    }
                    continue;
                }
                b'[' if !matches!(delimiter, DelimiterState::CommaOnly) => {}
                b' ' | b'\t' | b'\r' => continue,
                _ => {
                    return Err(malformed(format_args!("unexpected byte at offset {i}")));
                }
            }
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
                if depth == 0
                    && let Some(start) = row_start.take()
                {
                    let row = String::from_utf8_lossy(&data[start..=i]);
                    if matches!(row, Cow::Owned(_)) {
                        replaced_rows += 1;
                    }
                    scan_json_row(&row, builders)?;
                    row_count += 1;
                    delimiter = DelimiterState::CommaOnly;
                }
            }
            _ => {}
        }
    }

    if depth != 0 {
        return Err(malformed("truncated row"));
    }

    Ok((row_count, replaced_rows))
}

/// Parses a single JSON row `["v1","v2",null]` from validated UTF-8.
/// Uses sonic-rs SIMD-accelerated parsing when available, falls back to serde_json.
fn scan_json_row(line: &str, builders: &mut [ColumnBuilder]) -> Result<(), ArrowError> {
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
fn scan_json_row_sonic(line: &str, builders: &mut [ColumnBuilder]) -> Result<(), ArrowError> {
    use sonic_rs::JsonValueTrait;

    let expected_cols = builders.len();
    let mut col_idx = 0;
    for elem in sonic_rs::to_array_iter(line) {
        let value = elem.map_err(row_syntax_error)?;
        if col_idx >= expected_cols {
            return Err(column_count_error(expected_cols, col_idx + 1));
        }
        if value.is_null() {
            builders[col_idx].push_null();
        } else if let Some(s) = value.as_str() {
            builders[col_idx].push_value(s)?;
        } else if value.is_str() {
            // The lazy iterator accepts the string's extent and defers its
            // escapes, so a bad escape shows up as a string with no value.
            return Err(ArrowError::JsonError(format!(
                "Invalid string escape at column {col_idx}",
            )));
        } else {
            return Err(ArrowError::JsonError(format!(
                "Expected string or null at column {col_idx}",
            )));
        }
        col_idx += 1;
    }

    if col_idx < expected_cols {
        return Err(column_count_error(expected_cols, col_idx));
    }

    Ok(())
}

#[cfg(not(feature = "sonic-json"))]
fn scan_json_row_serde(line: &str, builders: &mut [ColumnBuilder]) -> Result<(), ArrowError> {
    let arr: Vec<serde_json::Value> = serde_json::from_str(line).map_err(row_syntax_error)?;

    if arr.len() != builders.len() {
        return Err(column_count_error(builders.len(), arr.len()));
    }

    for (col_idx, value) in arr.iter().enumerate() {
        if value.is_null() {
            builders[col_idx].push_null();
        } else if let Some(s) = value.as_str() {
            builders[col_idx].push_value(s)?;
        } else {
            return Err(ArrowError::JsonError(format!(
                "Expected string or null at column {col_idx}",
            )));
        }
    }

    Ok(())
}

/// Storage for FIXED columns, chosen from the column's declared precision.
pub(super) enum FixedStorage {
    /// Precision of at most 18 digits: every value fits in i64.
    I64 {
        builder: arrow::array::PrimitiveBuilder<Int64Type>,
    },
    /// Precision above 18 digits.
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
        /// `10^precision`: the first unscaled magnitude the column cannot hold.
        limit: u128,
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
                limit: u32::try_from(*precision)
                    .ok()
                    .and_then(|precision| 10u128.checked_pow(precision))
                    .unwrap_or(u128::MAX),
                // Chosen from the declared precision, never from the values, so
                // every chunk of a result has the same type for the column.
                storage: if *precision <= MAX_I64_FIXED_PRECISION {
                    FixedStorage::I64 {
                        builder: arrow::array::PrimitiveBuilder::with_capacity(capacity),
                    }
                } else {
                    FixedStorage::I128 {
                        builder: arrow::array::PrimitiveBuilder::with_capacity(capacity),
                    }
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
                let elem_capacity = capacity
                    .saturating_mul(*dimension)
                    .min(MAX_VECTOR_RESERVED_VALUES);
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

    pub(super) fn push_value(&mut self, text: &str) -> Result<(), ArrowError> {
        let cell = text.as_bytes();
        match self {
            ColumnBuilder::Fixed {
                scale,
                precision,
                limit,
                storage,
            } => match storage {
                FixedStorage::I64 { builder } => {
                    // A malformed short cell falls through to the checked parser
                    // for its error.
                    let v = if cell.len() <= 18
                        && let Some(v) = parse_i64_fixed(cell, *scale)
                    {
                        i128::from(v)
                    } else {
                        parse_i128_from_bytes(cell, *scale)?
                    };
                    check_fixed_precision(v, *limit, *precision, text)?;
                    // Within a precision of at most 18 digits, so it fits.
                    builder.append_value(v as i64);
                }
                FixedStorage::I128 { builder } => {
                    let v = parse_i128_from_bytes(cell, *scale)?;
                    check_fixed_precision(v, *limit, *precision, text)?;
                    builder.append_value(v);
                }
            },
            ColumnBuilder::Text { builder, .. } => {
                // Replaced bytes triple in size, so a chunk under the download
                // cap can still outgrow the builder's 32-bit offsets, which it
                // reports by panicking.
                if builder.values_slice().len() + text.len() > i32::MAX as usize {
                    return Err(ArrowError::InvalidArgumentError(
                        "text column holds more than 2 GiB in one chunk".into(),
                    ));
                }
                builder.append_value(text)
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
                let v = match cell {
                    b"true" | b"TRUE" | b"True" | b"1" => true,
                    b"false" | b"FALSE" | b"False" | b"0" => false,
                    _ => {
                        let s = String::from_utf8_lossy(cell);
                        if s.eq_ignore_ascii_case("true") {
                            true
                        } else if s.eq_ignore_ascii_case("false") {
                            false
                        } else {
                            return Err(ArrowError::InvalidArgumentError(format!(
                                "Cannot parse boolean: {s}",
                            )));
                        }
                    }
                };
                builder.append_value(v);
            }
            ColumnBuilder::Real { builder } => {
                let v: f64 = text.parse().map_err(|e: std::num::ParseFloatError| {
                    ArrowError::ExternalError(Box::new(e))
                })?;
                builder.append_value(v);
            }
            ColumnBuilder::Date { builder } => {
                let v = parse_i32_from_bytes(cell)?;
                builder.append_value(v);
            }
            ColumnBuilder::TimestampI64 { scale, builder } => {
                let (epoch, frac) = parse_epoch_fraction(cell, *scale)?;
                builder.append_value(scaled_epoch(epoch, frac, *scale, cell)?);
            }
            ColumnBuilder::TimestampStruct {
                scale,
                epoch_builder,
                frac_builder,
                nulls,
            } => {
                let (epoch, frac) = parse_epoch_fraction(cell, *scale)?;
                epoch_builder.append_value(epoch);
                frac_builder.append_value(frac * 10i32.pow((9 - *scale) as u32));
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
                epoch_builder.append_value(scaled_epoch(epoch, frac, *scale, cell)?);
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
                frac_builder.append_value(frac * 10i32.pow((9 - *scale) as u32));
                tz_builder.append_value(tz);
                nulls.append(true);
            }
            ColumnBuilder::TimeI32 { scale, builder } => {
                let (secs, frac) = parse_time_of_day(cell, *scale)?;
                // Under a day of seconds at a scale of at most 4, so it fits.
                builder.append_value(secs as i32 * 10i32.pow(*scale as u32) + frac);
            }
            ColumnBuilder::TimeI64 { scale, builder } => {
                let (secs, frac) = parse_time_of_day(cell, *scale)?;
                builder.append_value(scaled_epoch(secs, frac, *scale, cell)?);
            }
            ColumnBuilder::Binary { builder } => {
                let v = hex::decode(text).map_err(|e| ArrowError::ExternalError(Box::new(e)))?;
                builder.append_value(v);
            }
            ColumnBuilder::Decfloat {
                exp_builder,
                mant_builder,
                nulls,
            } => {
                let (exp, mantissa) = parse_decfloat_str(text)?;
                exp_builder.append_value(exp);
                mant_builder.append_value(mantissa);
                nulls.append(true);
            }
            ColumnBuilder::IntervalYearMonth { builder } => {
                let months = parse_int_bytes::<i64>(cell)?;
                builder.append_value(months);
            }
            ColumnBuilder::IntervalDaySecond { storage } => match storage {
                // Compound intervals with high precision always use Decimal128
                IntervalDaySecondStorage::I128 { builder } => {
                    let nanoseconds = parse_int_bytes::<i128>(cell)?;
                    builder.append_value(nanoseconds);
                }
                // Low-precision compound intervals and simple intervals use Int64,
                // with promotion to Decimal128 if value exceeds i64 range
                IntervalDaySecondStorage::I64 { builder } => {
                    let nanoseconds_i128 = parse_int_bytes::<i128>(cell)?;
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
                ..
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
                        .map_err(|e| ArrowError::ExternalError(Box::new(e)))?;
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
                    dt => {
                        return Err(ArrowError::InvalidArgumentError(format!(
                            "Unsupported data type {dt:?} for timestamp struct"
                        )));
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
                    dt => {
                        return Err(ArrowError::InvalidArgumentError(format!(
                            "Unsupported data type {dt:?} for timestamp_tz"
                        )));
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
                    dt => {
                        return Err(ArrowError::InvalidArgumentError(format!(
                            "Unsupported data type {dt:?} for timestamp_tz"
                        )));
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
                    dt => {
                        return Err(ArrowError::InvalidArgumentError(format!(
                            "Unsupported data type {dt:?} for decfloat"
                        )));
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
    let (fields, arrays): (Vec<_>, Vec<_>) = builders
        .into_iter()
        .zip(row_types.iter())
        .map(|(builder, row_type)| builder.into_field_and_array(row_type))
        .collect::<Result<Vec<_>, _>>()?
        .into_iter()
        .unzip();

    let schema = Arc::new(Schema::new(fields));
    let batch = RecordBatch::try_new(schema, arrays)?;
    Ok(vec![batch])
}

/// Finishes unused builders rather than deriving fields from `row_types`, so an
/// empty chunk has the schema of a chunk with rows: a FIXED column's physical
/// type is the builder's choice.
fn empty_batch_from_row_types(row_types: &[RowType]) -> Result<Vec<RecordBatch>, ArrowError> {
    if row_types.is_empty() {
        return Ok(vec![RecordBatch::new_empty(Arc::new(Schema::empty()))]);
    }
    let builders = row_types
        .iter()
        .map(|rt| ColumnBuilder::new(rt, 0))
        .collect();
    builders_to_batches(builders, row_types)
}

/// Appends `dimension` placeholder elements to the child buffer of a VECTOR column.
/// Used when the outer list element is NULL: the FixedSizeList layout still reserves
/// `dimension` child slots per outer row, and the outer null buffer masks them out.
/// The placeholder value (zero) is never read — it just keeps the child buffer aligned.
fn push_vector_placeholders(values: &mut VectorValuesBuilder, dimension: usize) {
    match values {
        VectorValuesBuilder::Int32(builder) => {
            builder.append_values(&vec![0; dimension], &vec![true; dimension])
        }
        VectorValuesBuilder::Float32(builder) => {
            builder.append_values(&vec![0.0; dimension], &vec![true; dimension])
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
    let elems: Vec<serde_json::Value> =
        serde_json::from_slice(cell).map_err(|e| ArrowError::ExternalError(Box::new(e)))?;
    if elems.len() != dimension {
        return Err(ArrowError::InvalidArgumentError(format!(
            "VECTOR expected {dimension} elements, got {}",
            elems.len()
        )));
    }
    // VECTOR(INT) elements are i32 and VECTOR(FLOAT) elements are f32 on the server
    // side, so these narrowing casts are lossless for conformant server output.
    match values {
        VectorValuesBuilder::Int32(builder) => {
            for elem in elems {
                let v = elem.as_i64().ok_or_else(|| {
                    ArrowError::InvalidArgumentError(
                        "VECTOR(INT) element must be a JSON integer".to_string(),
                    )
                })?;
                builder.append_value(v as i32);
            }
        }
        VectorValuesBuilder::Float32(builder) => {
            for elem in elems {
                let v = elem.as_f64().ok_or_else(|| {
                    ArrowError::InvalidArgumentError(
                        "VECTOR(FLOAT) element must be a JSON number".to_string(),
                    )
                })?;
                builder.append_value(v as f32);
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

    let lowered = v.to_lowercase();
    let (coeff_str, exp_offset) = match lowered.split_once('e') {
        Some((c, e)) => {
            let exp: i16 = e
                .parse()
                .map_err(|e: std::num::ParseIntError| ArrowError::ExternalError(Box::new(e)))?;
            (c, exp)
        }
        None => (v, 0_i16),
    };

    let negative = coeff_str.starts_with('-');
    let abs_coeff = coeff_str.trim_start_matches('-');

    let (int_part, frac_part) = match abs_coeff.split_once('.') {
        Some((i, f)) => (i, f),
        None => (abs_coeff, ""),
    };

    let digits = format!("{int_part}{frac_part}");
    let frac_len = frac_part.len() as i16;

    let mut mantissa: i128 = digits
        .parse()
        .map_err(|e: std::num::ParseIntError| ArrowError::ExternalError(Box::new(e)))?;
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

/// The widest FIXED column whose every value fits in i64.
const MAX_I64_FIXED_PRECISION: u64 = 18;

/// Cap on the child values a VECTOR column reserves up front (4 MiB of them).
const MAX_VECTOR_RESERVED_VALUES: usize = 1 << 20;

fn out_of_range(what: &str, cell: &[u8]) -> ArrowError {
    ArrowError::InvalidArgumentError(format!(
        "{what} out of range: {:?}",
        String::from_utf8_lossy(cell),
    ))
}

/// `epoch * 10^scale + frac`, the single-integer form of a timestamp or time.
fn scaled_epoch(epoch: i64, frac: i32, scale: u64, cell: &[u8]) -> Result<i64, ArrowError> {
    u32::try_from(scale)
        .ok()
        .and_then(|scale| 10i64.checked_pow(scale))
        .and_then(|unit| epoch.checked_mul(unit))
        .and_then(|scaled| scaled.checked_add(i64::from(frac)))
        .ok_or_else(|| out_of_range("timestamp", cell))
}

fn parse_time_of_day(cell: &[u8], scale: u64) -> Result<(i64, i32), ArrowError> {
    let (secs, frac) = parse_epoch_fraction(cell, scale)?;
    if !(0..86_400).contains(&secs) {
        return Err(out_of_range("time of day", cell));
    }
    Ok((secs, frac))
}

fn check_fixed_precision(
    unscaled: i128,
    limit: u128,
    precision: u64,
    cell: &str,
) -> Result<(), ArrowError> {
    if unscaled.unsigned_abs() >= limit {
        return Err(ArrowError::InvalidArgumentError(format!(
            "numeric value exceeds precision {precision}: {cell:?}",
        )));
    }
    Ok(())
}

/// Appends decimal digits to `value` without branching on each one; `bad` is
/// set when a byte is not a digit, and the value is then meaningless.
#[inline]
fn append_digits(digits: &[u8], mut value: i64, bad: &mut bool) -> i64 {
    for &b in digits {
        let digit = b.wrapping_sub(b'0');
        *bad |= digit > 9;
        value = value.wrapping_mul(10).wrapping_add(digit as i64);
    }
    value
}

/// Fast i64 parser for FIXED cells of at most 18 bytes, whose digits fit in
/// i64. `None` sends the cell to the checked parser: it has no digits, has a
/// byte that should be a digit and is not, or does not fit once scaled.
#[inline]
fn parse_i64_fixed(bytes: &[u8], scale: u32) -> Option<i64> {
    let (negative, unsigned) = match bytes.split_first() {
        Some((b'-', rest)) => (true, rest),
        _ => (false, bytes),
    };
    let mut bad = false;
    let abs = if scale == 0 {
        bad |= unsigned.is_empty();
        append_digits(unsigned, 0, &mut bad)
    } else {
        let (int_part, frac_part) = match memchr::memchr(b'.', unsigned) {
            Some(pos) => (&unsigned[..pos], &unsigned[pos + 1..]),
            None => (unsigned, &[] as &[u8]),
        };
        bad |= int_part.is_empty() && frac_part.is_empty();
        let abs_int = append_digits(int_part, 0, &mut bad);
        let take = frac_part.len().min(scale as usize);
        let frac = append_digits(&frac_part[..take], 0, &mut bad);
        // Digits past the scale are dropped, but only digits.
        append_digits(&frac_part[take..], 0, &mut bad);
        let frac_scaled = frac.checked_mul(10i64.checked_pow(scale - take as u32)?)?;
        abs_int
            .checked_mul(10i64.checked_pow(scale)?)?
            .checked_add(frac_scaled)?
    };
    (!bad).then(|| if negative { -abs } else { abs })
}

#[inline]
fn parse_i128_from_bytes(bytes: &[u8], scale: u32) -> Result<i128, ArrowError> {
    let too_wide = || {
        ArrowError::InvalidArgumentError(format!(
            "numeric value does not fit 38 digits at scale {scale}: {:?}",
            String::from_utf8_lossy(bytes),
        ))
    };
    let (int_part, frac_part) = match memchr::memchr(b'.', bytes) {
        Some(pos) if scale != 0 => (&bytes[..pos], &bytes[pos + 1..]),
        _ => (bytes, &[] as &[u8]),
    };
    let negative = !int_part.is_empty() && int_part[0] == b'-';
    let digits = if negative { &int_part[1..] } else { int_part };
    // Every 38-digit number fits in i128; the unchecked accumulation and
    // fraction padding below rely on it.
    if digits.len() > 38 || scale > 38 {
        return Err(too_wide());
    }
    if scale == 0 {
        return parse_int_bytes::<i128>(bytes);
    }
    if digits.is_empty() && frac_part.is_empty() {
        return Err(ArrowError::InvalidArgumentError(
            "empty numeric value".into(),
        ));
    }
    let abs_int: i128 = parse_uint_bytes(digits)?;

    let frac_scaled: i128 = if frac_part.is_empty() {
        0
    } else {
        let scale_usize = scale as usize;
        if frac_part.len() >= scale_usize {
            parse_uint_bytes(fraction_within_scale(frac_part, scale_usize)?)?
        } else {
            let base: i128 = parse_uint_bytes(frac_part)?;
            base * 10i128.pow((scale_usize - frac_part.len()) as u32)
        }
    };

    let unscaled = 10i128
        .checked_pow(scale)
        .and_then(|unit| abs_int.checked_mul(unit))
        .and_then(|scaled| scaled.checked_add(frac_scaled))
        .ok_or_else(too_wide)?;
    Ok(if negative { -unscaled } else { unscaled })
}

/// The first `scale` digits of a fraction at least that long. Digits past the
/// scale are dropped, but only digits.
#[inline]
fn fraction_within_scale(frac_part: &[u8], scale: usize) -> Result<&[u8], ArrowError> {
    let (kept, dropped) = frac_part.split_at(scale);
    if !dropped.iter().all(u8::is_ascii_digit) {
        return Err(ArrowError::InvalidArgumentError(format!(
            "invalid digit in numeric value: {:?}",
            String::from_utf8_lossy(frac_part),
        )));
    }
    Ok(kept)
}

#[inline]
fn parse_int_bytes<T>(bytes: &[u8]) -> Result<T, ArrowError>
where
    T: From<u8>
        + std::ops::Mul<Output = T>
        + std::ops::Add<Output = T>
        + std::ops::Neg<Output = T>
        + Copy,
{
    let (negative, digits) = match bytes.split_first() {
        Some((b'-', rest)) => (true, rest),
        _ => (false, bytes),
    };
    if digits.is_empty() {
        return Err(ArrowError::InvalidArgumentError(
            "empty numeric value".into(),
        ));
    }
    let v: T = parse_uint_bytes(digits)?;
    Ok(if negative { -v } else { v })
}

#[inline]
fn parse_uint_bytes<T>(bytes: &[u8]) -> Result<T, ArrowError>
where
    T: From<u8> + std::ops::Mul<Output = T> + std::ops::Add<Output = T> + Copy,
{
    // The most digits that always fit, so the accumulation below cannot wrap.
    let max_digits = match std::mem::size_of::<T>() {
        4 => 9,
        8 => 18,
        _ => 38,
    };
    if bytes.len() > max_digits {
        return Err(out_of_range("numeric value", bytes));
    }
    let ten = T::from(10u8);
    let mut result = T::from(0u8);
    for &b in bytes {
        if !b.is_ascii_digit() {
            return Err(ArrowError::InvalidArgumentError(format!(
                "invalid digit in numeric value: {:?}",
                String::from_utf8_lossy(bytes),
            )));
        }
        result = result * ten + T::from(b - b'0');
    }
    Ok(result)
}

#[inline]
fn parse_i32_from_bytes(bytes: &[u8]) -> Result<i32, ArrowError> {
    parse_int_bytes::<i32>(bytes)
}

#[inline]
fn split_tz(cell: &[u8]) -> Result<(&[u8], i32), ArrowError> {
    match memchr::memchr(b' ', cell) {
        Some(pos) => {
            let tz = parse_i32_from_bytes(&cell[pos + 1..])?;
            Ok((&cell[..pos], tz))
        }
        None => Ok((cell, 1440)),
    }
}

fn parse_epoch_fraction(bytes: &[u8], scale: u64) -> Result<(i64, i32), ArrowError> {
    // A fraction is at most nanoseconds; the i32 arithmetic below relies on it.
    if scale > 9 {
        return Err(ArrowError::InvalidArgumentError(format!(
            "unsupported fractional-second scale {scale}",
        )));
    }
    let negative = bytes.first() == Some(&b'-');
    let (epoch_part, frac_part) = match memchr::memchr(b'.', bytes) {
        Some(pos) => (&bytes[..pos], &bytes[pos + 1..]),
        None => (bytes, &[] as &[u8]),
    };
    let mut epoch: i64 = parse_int_bytes(epoch_part)?;
    let mut fraction: i32 = if frac_part.is_empty() {
        0
    } else {
        let scale_usize = scale as usize;
        if frac_part.len() >= scale_usize {
            parse_uint_bytes(fraction_within_scale(frac_part, scale_usize)?)?
        } else {
            let base: i32 = parse_uint_bytes(frac_part)?;
            base * 10i32.pow((scale_usize - frac_part.len()) as u32)
        }
    };
    if negative && fraction != 0 {
        epoch -= 1;
        fraction = 10i32.pow(scale as u32) - fraction;
    }
    Ok((epoch, fraction))
}

#[cfg(test)]
mod tests {
    use super::*;
    use arrow::array::{Array, BooleanArray, Float64Array, Int32Array, Int64Array, StringArray};

    fn parse(row_types: Vec<RowType>, data: &[u8]) -> Vec<RecordBatch> {
        let parser = JsonChunkParser { row_types };
        parser
            .parse_chunk(data.to_vec(), None)
            .expect("parse_chunk failed")
    }

    #[test]
    fn parse_chunk_with_row_count_rejects_mismatch() {
        let parser = JsonChunkParser {
            row_types: vec![RowType::text("t", true, 64, 256)],
        };
        for expected_rows in [-1, 0, 1, 3] {
            let err = parser
                .parse_chunk(br#"["1"],["2"]"#.to_vec(), Some(expected_rows))
                .unwrap_err();
            assert_eq!(
                err.to_string(),
                format!(
                    "Json error: Malformed JSON chunk: expected {expected_rows} rows but got 2"
                ),
            );
        }
        for expected_rows in [Some(2), None] {
            let batches = parser
                .parse_chunk(br#"["1"],["2"]"#.to_vec(), expected_rows)
                .unwrap();
            assert_eq!(batches[0].num_rows(), 2);
        }
        let batches = parser.parse_chunk(vec![], Some(0)).unwrap();
        assert_eq!(batches[0].num_rows(), 0);
        assert_eq!(
            parser.parse_chunk(vec![], Some(1)).unwrap_err().to_string(),
            "Json error: Malformed JSON chunk: expected 1 rows but got 0",
        );
    }

    #[test]
    fn empty_chunk_has_the_schema_of_a_chunk_with_rows() {
        let parser = JsonChunkParser {
            row_types: vec![
                RowType::fixed("n", true, 10, 0),
                RowType::fixed("d", true, 10, 2),
                RowType::text("t", true, 64, 256),
            ],
        };
        let with_rows = parser
            .parse_chunk(br#"["1","1.50","a"]"#.to_vec(), Some(1))
            .unwrap();
        for data in [&b""[..], b"\n"] {
            let empty = parser.parse_chunk(data.to_vec(), Some(0)).unwrap();
            assert_eq!(empty.len(), 1);
            assert_eq!(empty[0].num_rows(), 0);
            assert_eq!(empty[0].schema(), with_rows[0].schema());
        }
    }

    #[test]
    fn chunk_data_without_column_metadata_is_rejected() {
        let parser = JsonChunkParser { row_types: vec![] };
        for data in [&b"garbage"[..], br#"["1"]"#, b"[]", b" \x0c"] {
            let err = parser.parse_chunk(data.to_vec(), None).unwrap_err();
            assert_eq!(
                err.to_string(),
                "Json error: Malformed JSON chunk: chunk has data but no column metadata",
            );
        }
        for data in [&b""[..], b" \t\r\n"] {
            let batches = parser.parse_chunk(data.to_vec(), Some(0)).unwrap();
            assert_eq!(batches.iter().map(RecordBatch::num_rows).sum::<usize>(), 0);
        }
    }

    #[test]
    fn truncated_final_row_returns_error() {
        let parser = JsonChunkParser {
            row_types: vec![RowType::text("t", true, 64, 256)],
        };
        let err = parser
            .parse_chunk(br#"["1"],["2""#.to_vec(), None)
            .unwrap_err();
        assert_eq!(
            err.to_string(),
            "Json error: Malformed JSON chunk: truncated row"
        );
    }

    #[test]
    fn unterminated_string_returns_error() {
        let parser = JsonChunkParser {
            row_types: vec![RowType::text("t", true, 64, 256)],
        };
        for data in [br#"["1"],["2"#.as_slice(), br#"["ends with \"#.as_slice()] {
            let err = parser.parse_chunk(data.to_vec(), None).unwrap_err();
            assert_eq!(
                err.to_string(),
                "Json error: Malformed JSON chunk: truncated row"
            );
        }
    }

    #[test]
    fn wrong_cell_count_in_a_row_returns_error() {
        let parser = JsonChunkParser {
            row_types: vec![
                RowType::text("a", true, 64, 256),
                RowType::text("b", true, 64, 256),
            ],
        };
        for (data, message) in [
            (r#"["1"]"#, "Json error: Expected 2 columns but got 1"),
            (r#"[]"#, "Json error: Expected 2 columns but got 0"),
            (
                r#"["1","2","3"]"#,
                "Json error: Row has more columns than expected (2)",
            ),
        ] {
            assert_eq!(
                parser
                    .parse_chunk(data.as_bytes().to_vec(), None)
                    .unwrap_err()
                    .to_string(),
                message,
            );
        }
    }

    /// gosnowflake replaces a lone surrogate escape with U+FFFD; both scanners
    /// here reject it, along with every other malformed `\u` escape. An error
    /// raised by the JSON library itself is pinned by variant only, because its
    /// text belongs to the library and sonic's quotes the row.
    #[test]
    fn malformed_unicode_escapes_are_rejected() {
        let parser = JsonChunkParser {
            row_types: vec![RowType::text("t", true, 64, 256)],
        };
        for data in [
            r#"["\ud800"]"#,
            r#"["\udc00"]"#,
            r#"["\ud800\u0041"]"#,
            r#"["\uzzzz"]"#,
        ] {
            let err = parser
                .parse_chunk(data.as_bytes().to_vec(), None)
                .unwrap_err();
            #[cfg(feature = "sonic-json")]
            assert_eq!(
                err.to_string(),
                "Json error: Invalid string escape at column 0",
                "{data}",
            );
            #[cfg(not(feature = "sonic-json"))]
            assert!(matches!(err, ArrowError::JsonError(_)), "{data}: {err}");
        }
        let err = parser
            .parse_chunk(br#"["\u12"]"#.to_vec(), None)
            .unwrap_err();
        assert!(matches!(err, ArrowError::JsonError(_)), "{err}");
        let batches = parse(
            vec![RowType::text("t", true, 64, 256)],
            br#"["\ud83d\ude00"]"#,
        );
        let col = batches[0]
            .column(0)
            .as_any()
            .downcast_ref::<StringArray>()
            .unwrap();
        assert_eq!(col.value(0), "\u{1f600}");
    }

    #[test]
    fn garbage_outside_rows_returns_error() {
        let parser = JsonChunkParser {
            row_types: vec![RowType::text("t", true, 64, 256)],
        };
        for (data, offset) in [
            (br#"["1"] xyz ["2"]"#.as_slice(), 6),
            (br#""ignored",["1"]"#.as_slice(), 0),
            (br#"["1"] null"#.as_slice(), 6),
            (br#"["1"]]"#.as_slice(), 5),
        ] {
            assert_eq!(
                parser
                    .parse_chunk(data.to_vec(), None)
                    .unwrap_err()
                    .to_string(),
                format!("Json error: Malformed JSON chunk: unexpected byte at offset {offset}"),
            );
        }
    }

    #[test]
    fn invalid_top_level_commas_return_error() {
        let parser = JsonChunkParser {
            row_types: vec![RowType::text("t", true, 64, 256)],
        };
        for (data, expected_rows, offset) in [
            (r#",["1"],["2"]"#, 2, 0),
            (r#"["1"],,["2"]"#, 2, 6),
            ("[\"1\"], \n , [\"2\"]", 2, 9),
            (r#"["1"],,"#, 1, 6),
            (",", 0, 0),
            (" \n , \t ", 0, 3),
        ] {
            assert_eq!(
                parser
                    .parse_chunk(data.as_bytes().to_vec(), Some(expected_rows))
                    .unwrap_err()
                    .to_string(),
                format!("Json error: Malformed JSON chunk: unexpected byte at offset {offset}"),
            );
        }
    }

    #[test]
    fn rows_without_comma_or_newline_return_error() {
        let parser = JsonChunkParser {
            row_types: vec![RowType::text("t", true, 64, 256)],
        };
        for (data, offset) in [
            (r#"["1"]["2"]"#, 5),
            (r#"["1"] ["2"]"#, 6),
            ("[\"1\"]\t [\"2\"]", 7),
            ("\n[\"1\"][\"2\"]", 6),
            ("[\n\"1\"][\"2\"]", 6),
            ("[\"1\"]\r[\"2\"]", 6),
        ] {
            assert_eq!(
                parser
                    .parse_chunk(data.as_bytes().to_vec(), Some(2))
                    .unwrap_err()
                    .to_string(),
                format!("Json error: Malformed JSON chunk: unexpected byte at offset {offset}"),
            );
        }
    }

    #[test]
    fn supported_row_delimiters_preserve_values() {
        let parser = JsonChunkParser {
            row_types: vec![RowType::text("t", true, 64, 256)],
        };
        for data in [
            r#"["1"],["2"]"#,
            "[\"1\"]\n[\"2\"]",
            "[\"1\"]\r\n[\"2\"],\r\n",
            " \n [\"1\"] \n , \t [\"2\"] \n , \t ",
        ] {
            let batches = parser
                .parse_chunk(data.as_bytes().to_vec(), Some(2))
                .unwrap();
            let col = batches[0]
                .column(0)
                .as_any()
                .downcast_ref::<StringArray>()
                .unwrap();
            assert_eq!(col.len(), 2);
            assert_eq!(col.value(0), "1");
            assert_eq!(col.value(1), "2");
        }
        for data in ["", " \t\r\n"] {
            let batches = parser
                .parse_chunk(data.as_bytes().to_vec(), Some(0))
                .unwrap();
            assert_eq!(batches[0].num_rows(), 0);
        }
    }

    #[test]
    fn form_feed_and_bom_are_rejected() {
        let parser = JsonChunkParser {
            row_types: vec![RowType::text("t", true, 64, 256)],
        };
        for (data, offset) in [
            (b"[\"1\"]\x0c,[\"2\"]".as_slice(), 5),
            (b"\xef\xbb\xbf[\"1\"]".as_slice(), 0),
        ] {
            assert_eq!(
                parser
                    .parse_chunk(data.to_vec(), None)
                    .unwrap_err()
                    .to_string(),
                format!("Json error: Malformed JSON chunk: unexpected byte at offset {offset}"),
            );
        }
    }

    #[test]
    fn escaped_quote_and_delimiters_inside_string_preserve_value() {
        let batches = parse(
            vec![RowType::text("t", true, 64, 256)],
            br#"["a\"],b"],["next"]"#,
        );
        let col = batches[0]
            .column(0)
            .as_any()
            .downcast_ref::<StringArray>()
            .unwrap();
        assert_eq!(col.len(), 2);
        assert_eq!(col.value(0), "a\"],b");
        assert_eq!(col.value(1), "next");
    }

    #[test]
    fn nested_array_value_is_rejected() {
        let parser = JsonChunkParser {
            row_types: vec![RowType::text("t", true, 64, 256)],
        };
        assert_eq!(
            parser
                .parse_chunk(br#"[["nested"]]"#.to_vec(), None)
                .unwrap_err()
                .to_string(),
            "Json error: Expected string or null at column 0",
        );
    }

    #[test]
    fn string_rowset_wrong_cell_count_returns_error() {
        let row_types = vec![RowType::text("t", true, 64, 256)];
        for (row, message) in [
            (
                vec![Some("first".to_string()), None],
                "Json error: Row has more columns than expected (1)",
            ),
            (
                vec![Some("first".to_string()), Some("extra".to_string())],
                "Json error: Row has more columns than expected (1)",
            ),
            (vec![], "Json error: Expected 1 columns but got 0"),
        ] {
            let rowset = vec![vec![Some("full".to_string())], row];
            let Err(ChunkError::ChunkRead { source, .. }) =
                convert_string_rowset_to_arrow_reader(&rowset, &row_types)
            else {
                panic!("expected a column-count error");
            };
            assert_eq!(source.to_string(), message);
        }
    }

    #[test]
    fn invalid_utf8_outside_strings_is_rejected() {
        let parser = JsonChunkParser {
            row_types: vec![RowType::text("t", true, 64, 256)],
        };
        // The offset counts original bytes: the replaced row before it is two
        // bytes longer once `\xff` becomes U+FFFD.
        for (data, message) in [
            (
                b"[\"\xff\"]\xff".as_slice(),
                "Json error: Malformed JSON chunk: unexpected byte at offset 5",
            ),
            (
                b"[\"\xff\"],\xff[\"1\"]".as_slice(),
                "Json error: Malformed JSON chunk: unexpected byte at offset 6",
            ),
        ] {
            assert_eq!(
                parser
                    .parse_chunk(data.to_vec(), None)
                    .unwrap_err()
                    .to_string(),
                message,
            );
        }
        // Inside a row the byte becomes U+FFFD, which the JSON library rejects
        // with its own message.
        let err = parser
            .parse_chunk(b"[\xff\"1\"]".to_vec(), None)
            .unwrap_err();
        assert!(matches!(err, ArrowError::JsonError(_)), "{err}");
    }

    #[test]
    fn malformed_numeric_cells_are_rejected() {
        // The scaled parsers report the part of the cell they could not read.
        for (row_type, data, digits) in [
            (
                RowType::fixed("n", true, 10, 0),
                b"[\"1x\"]".as_slice(),
                "1x",
            ),
            (
                RowType::fixed("n", true, 10, 2),
                b"[\"1.23x\"]".as_slice(),
                "23x",
            ),
            (
                RowType::fixed("n", true, 10, 2),
                b"[\"1.2399\"]".as_slice(),
                "",
            ),
            (
                RowType::fixed("n", true, 38, 18),
                b"[\"1.\xff\"]".as_slice(),
                "\u{fffd}",
            ),
            (
                RowType::timestamp_ntz("ts", true, 3),
                b"[\"1609459200.123\xff\"]".as_slice(),
                "123\u{fffd}",
            ),
            (
                RowType::fixed("n", true, 10, 0),
                b"[\"1\xff\"]".as_slice(),
                "1\u{fffd}",
            ),
            (
                RowType::fixed("n", true, 10, 2),
                b"[\"1.\xff\"]".as_slice(),
                "\u{fffd}",
            ),
            (
                RowType::fixed("n", true, 10, 2),
                b"[\"1.23\xff\"]".as_slice(),
                "23\u{fffd}",
            ),
        ] {
            let parser = JsonChunkParser {
                row_types: vec![row_type],
            };
            let parsed = parser.parse_chunk(data.to_vec(), None);
            // Extra digits past the scale are still dropped.
            if digits.is_empty() {
                let batches = parsed.unwrap();
                let col = batches[0]
                    .column(0)
                    .as_any()
                    .downcast_ref::<Int64Array>()
                    .unwrap();
                assert_eq!(col.value(0), 123);
                continue;
            }
            assert_eq!(
                parsed.unwrap_err().to_string(),
                format!("Invalid argument error: invalid digit in numeric value: {digits:?}"),
            );
        }
    }

    #[test]
    fn fixed_column_type_follows_the_declared_precision() {
        // The same value in every column: the type must not depend on it.
        for (precision, small, large) in [
            (18, "1", "999999999999999999"),
            (19, "1", "9999999999999999999"),
            (38, "1", "10000000000000000000"),
        ] {
            let parser = JsonChunkParser {
                row_types: vec![RowType::fixed("n", true, precision, 0)],
            };
            let schemas: Vec<_> = [format!(r#"["{small}"]"#), format!(r#"["{large}"]"#)]
                .into_iter()
                .map(|chunk| parser.parse_chunk(chunk.into_bytes(), Some(1)).unwrap()[0].schema())
                .chain([parser.parse_chunk(vec![], Some(0)).unwrap()[0].schema()])
                .collect();
            let expected = if precision <= 18 {
                DataType::Int64
            } else {
                DataType::Decimal128(precision as u8, 0)
            };
            for schema in schemas {
                assert_eq!(
                    schema.field(0).data_type(),
                    &expected,
                    "precision {precision}"
                );
            }
        }
    }

    #[test]
    fn temporal_cells_outside_their_range_are_rejected() {
        for (row_type, cell, message) in [
            (
                RowType::time("t", true, 0),
                "4294967297",
                "time of day out of range: \"4294967297\"",
            ),
            (
                RowType::time("t", true, 0),
                "86400",
                "time of day out of range: \"86400\"",
            ),
            (
                RowType::time("t", true, 9),
                "-0.5",
                "time of day out of range: \"-0.5\"",
            ),
            (
                RowType::timestamp_ntz("ts", true, 3),
                "18446744073709552",
                "timestamp out of range: \"18446744073709552\"",
            ),
            (
                RowType::timestamp_tz("ts", true, 3),
                "18446744073709552 1440",
                "timestamp out of range: \"18446744073709552 1440\"",
            ),
            (
                RowType::timestamp_ntz("ts", true, 0),
                "18446744073709551617",
                "numeric value out of range: \"18446744073709551617\"",
            ),
            (
                RowType::date("d", true),
                "4294967297",
                "numeric value out of range: \"4294967297\"",
            ),
            (
                RowType::timestamp_ntz("ts", true, 10),
                "1.1",
                "unsupported fractional-second scale 10",
            ),
        ] {
            let parser = JsonChunkParser {
                row_types: vec![row_type],
            };
            assert_eq!(
                parser
                    .parse_chunk(format!(r#"["{cell}"]"#).into_bytes(), None)
                    .unwrap_err()
                    .to_string(),
                format!("Invalid argument error: {message}"),
            );
        }
        // The last instant of a day, and a pre-epoch fraction, still decode.
        for (row_type, cell) in [
            (RowType::time("t", true, 9), "86399.999999999"),
            (RowType::time("t", true, 0), "86399"),
            (RowType::timestamp_ntz("ts", true, 3), "-1.5"),
        ] {
            let batches = parse(vec![row_type], format!(r#"["{cell}"]"#).as_bytes());
            assert_eq!(batches[0].num_rows(), 1, "{cell}");
        }
    }

    #[test]
    fn numeric_cells_without_digits_are_rejected() {
        for scale in [0, 2] {
            let parser = JsonChunkParser {
                row_types: vec![RowType::fixed("n", true, 10, scale)],
            };
            for data in [r#"[""]"#, r#"["-"]"#] {
                assert_eq!(
                    parser
                        .parse_chunk(data.as_bytes().to_vec(), None)
                        .unwrap_err()
                        .to_string(),
                    "Invalid argument error: empty numeric value",
                    "{data} at scale {scale}",
                );
            }
        }
    }

    #[test]
    fn short_fixed_cell_that_overflows_i64_once_scaled_is_promoted() {
        let batches = parse(vec![RowType::fixed("n", true, 38, 18)], br#"["10.5"]"#);
        let col = batches[0]
            .column(0)
            .as_any()
            .downcast_ref::<arrow::array::Decimal128Array>()
            .unwrap();
        assert_eq!(col.value(0), 10_500_000_000_000_000_000);
    }

    #[test]
    fn fixed_cell_outside_the_declared_precision_is_rejected() {
        for (precision, scale, cell) in [
            (38, 37, "10"),
            (38, 37, "-10"),
            (10, 0, "10000000000"),
            (10, 2, "100000000.00"),
            (20, 0, "100000000000000000000"),
        ] {
            let parser = JsonChunkParser {
                row_types: vec![RowType::fixed("n", true, precision, scale)],
            };
            assert_eq!(
                parser
                    .parse_chunk(format!(r#"["{cell}"]"#).into_bytes(), None)
                    .unwrap_err()
                    .to_string(),
                format!(
                    "Invalid argument error: numeric value exceeds precision {precision}: {cell:?}"
                ),
            );
        }
        // The largest magnitudes each column can hold.
        for (precision, scale, cell) in [
            (38, 37, "9.9999999999999999999999999999999999999"),
            (10, 0, "-9999999999"),
            (10, 2, "99999999.99"),
        ] {
            let batches = parse(
                vec![RowType::fixed("n", true, precision, scale)],
                format!(r#"["{cell}"]"#).as_bytes(),
            );
            assert_eq!(batches[0].num_rows(), 1, "{cell}");
        }
    }

    #[test]
    fn fixed_cell_wider_than_38_digits_is_rejected() {
        // 2^128 + 1, which wraps to 1 in an unchecked i128 accumulation.
        const WRAPS_TO_ONE: &str = "340282366920938463463374607431768211457";
        for (scale, cell) in [
            (37, "100".to_string()),
            (40, "0.1".to_string()),
            (2, format!("{WRAPS_TO_ONE}.0")),
            (0, WRAPS_TO_ONE.to_string()),
            (0, format!("-{WRAPS_TO_ONE}")),
        ] {
            let parser = JsonChunkParser {
                row_types: vec![RowType::fixed("n", true, 38, scale)],
            };
            assert_eq!(
                parser
                    .parse_chunk(format!(r#"["{cell}"]"#).into_bytes(), None)
                    .unwrap_err()
                    .to_string(),
                format!(
                    "Invalid argument error: numeric value does not fit 38 digits at scale {scale}: {cell:?}"
                ),
            );
        }
    }

    #[test]
    fn invalid_utf8_is_replaced() {
        let batches = parse(
            vec![RowType::text("t", true, 64, 256)],
            b"[\"a\xffb\"],[\"\xc3\"],[\"valid\"]",
        );
        let col = batches[0]
            .column(0)
            .as_any()
            .downcast_ref::<StringArray>()
            .unwrap();
        assert_eq!(col.len(), 3);
        assert_eq!(col.value(0), "a\u{fffd}b");
        assert_eq!(col.value(1), "\u{fffd}");
        assert_eq!(col.value(2), "valid");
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
        let data = b"[\"3.14\"],\n[\"-0.01\"],\n[null],\n";
        let batches = parse(rt, data);
        let col = batches[0]
            .column(0)
            .as_any()
            .downcast_ref::<Int64Array>()
            .unwrap();
        assert_eq!(col.value(0), 314);
        assert_eq!(col.value(1), -1);
        assert!(col.is_null(2));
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
    fn date_values() {
        let rt = vec![RowType::date("d", true)];
        let data = b"[\"19000\"],\n[null],\n[\"0\"],\n";
        let batches = parse(rt, data);
        let col = batches[0]
            .column(0)
            .as_any()
            .downcast_ref::<arrow::array::PrimitiveArray<arrow::datatypes::Date32Type>>()
            .unwrap();
        assert_eq!(col.value(0), 19000);
        assert!(col.is_null(1));
        assert_eq!(col.value(2), 0);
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
        let result = parser.parse_chunk(b"[\"only_one\"],\n".to_vec(), None);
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
    fn vector_dimension_mismatch_is_error() {
        let rt = vec![RowType::vector(
            "v",
            false,
            3,
            crate::query_types::VectorElementType::Int32,
        )];
        let data = b"[\"[1,2]\"],\n";
        let parser = JsonChunkParser { row_types: rt };
        let result = parser.parse_chunk(data.to_vec(), None);
        assert!(result.is_err());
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
        let result = parser.parse_chunk(b"[\"[1,\\\"foo\\\"]\"],\n".to_vec(), None);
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
        let result = parser.parse_chunk(b"[\"not-json\"],\n".to_vec(), None);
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
