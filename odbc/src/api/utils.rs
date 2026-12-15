use crate::api::encoding::{OdbcEncoding, write_string_bytes, write_string_chars};
use crate::api::error::{
    ConversionSnafu, InvalidBufferLengthSnafu, InvalidDescriptorIndexSnafu, NullPointerSnafu,
    OdbcRuntimeSnafu, StatementNotExecutedSnafu,
};
use crate::api::runtime::global;
use crate::api::{DescField, OdbcResult, StatementState, stmt_from_handle};
use crate::conversion::warning::Warnings;
use crate::conversion::{
    column_size_from_field, decimal_digits_from_field, display_size_from_field,
    is_case_sensitive_from_field, is_unsigned_from_field, literal_prefix_from_field,
    literal_suffix_from_field, local_type_name_from_field, num_prec_radix_from_field,
    octet_length_from_field, precision_from_field, searchable_from_field, sql_type_from_field,
    type_name_from_field, verbose_sql_type_from_field,
};
use arrow::array::RecordBatchReader;
use odbc_sys as sql;
use sf_core::protobuf::generated::database_driver_v1::{
    ConfigSetting, ConnectionGetParameterRequest, ConnectionHandle, config_setting,
};
use snafu::ResultExt;
use tracing;

/// LIKE-pattern escape character used across the ODBC catalog functions.
///
/// Wrapper-owned (matches Snowflake's `\`) so the catalog paths do not reach
/// into `sf_core`'s GetObjects internals for a single constant.
pub(crate) const ESCAPE_CHAR: char = '\\';

/// Reads a `ConfigSetting` session-parameter value as a boolean.
///
/// ODBC preserves its historical boolean parsing: native `bool_value` and a
/// case-insensitive `string_value` of `"true"` are true. Strings such as
/// `"1"` or `"on"` and every other value type default to false. This is
/// intentionally narrower than `Setting::coerce_bool` and the PUT/GET session
/// parameter coercion.
pub(crate) fn get_session_parameter(
    conn_handle: &ConnectionHandle,
    key: &str,
) -> OdbcResult<Option<ConfigSetting>> {
    global().context(OdbcRuntimeSnafu)?.block_on(async |c| {
        let resp = c
            .connection_get_parameter(ConnectionGetParameterRequest {
                conn_handle: Some(*conn_handle),
                key: key.to_string(),
            })
            .await?;
        Ok(resp.typed_value)
    })
}

pub(crate) fn config_setting_bool(setting: &ConfigSetting) -> bool {
    match &setting.value {
        Some(config_setting::Value::BoolValue(b)) => *b,
        Some(config_setting::Value::StringValue(s)) => s.eq_ignore_ascii_case("true"),
        _ => false,
    }
}

pub(crate) fn config_setting_i64(setting: &ConfigSetting) -> Option<i64> {
    match &setting.value {
        Some(config_setting::Value::IntValue(i)) => Some(*i),
        Some(config_setting::Value::StringValue(s)) => s.parse().ok(),
        _ => None,
    }
}

/// Reads a `ConfigSetting` session-parameter value as a `u64`, or `None` when
/// absent/unparseable. Native `int_value` is the common case; `string_value`
/// is a fallback for any parameter still delivered/overridden as a string.
pub(crate) fn config_setting_u64(setting: &ConfigSetting) -> Option<u64> {
    match &setting.value {
        Some(config_setting::Value::IntValue(i)) => u64::try_from(*i).ok(),
        Some(config_setting::Value::StringValue(s)) => s.parse().ok(),
        _ => None,
    }
}

/// Reads a `ConfigSetting` session-parameter value as a string, or `None` for
/// anything unset/non-string (matching the historical "unrecognised value
/// collapses to None" fall-through for string-typed parameters like
/// `TIMESTAMP_TZ_OUTPUT_FORMAT`).
pub(crate) fn config_setting_string(setting: &ConfigSetting) -> Option<String> {
    match &setting.value {
        Some(config_setting::Value::StringValue(s)) => Some(s.clone()),
        _ => None,
    }
}
/// Logs `"{name}: exit"` at TRACE when dropped — pair with a matching
/// `tracing::trace!("{name}: entry")` at the top of a public wrapper API
/// function so a single call can be traced end to end.
pub(crate) struct ApiExitLog(pub(crate) &'static str);

impl Drop for ApiExitLog {
    fn drop(&mut self) {
        tracing::trace!("{}: exit", self.0);
    }
}

/// Process a catalog function string argument according to SQL_ATTR_METADATA_ID rules.
///
/// When `metadata_id` is `true`, the argument is treated as a case-insensitive identifier:
/// - `None` (NULL pointer) → `HY009` (`InvalidUseOfNullPointer`): identifier is required.
/// - Trailing spaces are stripped.
/// - The string is folded to uppercase.
///
/// When `metadata_id` is `false` (default), the argument is treated as an ordinary search
/// pattern and returned unchanged; `None` means "match all" (no filter applied).
///
/// Catalog functions must call this for every string argument except `TableType` in
/// `SQLTables` (which is always treated as an ordinary argument per the ODBC spec).
#[allow(dead_code)] // Used by catalog functions (SQLTables, SQLColumns, …) not yet implemented
pub(crate) fn process_catalog_arg(
    arg: Option<&str>,
    metadata_id: bool,
) -> OdbcResult<Option<String>> {
    match (arg, metadata_id) {
        (None, true) => NullPointerSnafu.fail(),
        (None, false) => Ok(None),
        (Some(s), true) => Ok(Some(s.trim_end().to_uppercase())),
        (Some(s), false) => Ok(Some(s.to_string())),
    }
}

/// Converts a pattern-value (PV) catalog function argument to a core search pattern.
///
/// Ordinary arguments (OA) such as `SQLColumns` `CatalogName` use
/// [`ordinary_catalog_arg_to_pattern`] instead.
///
/// Pattern mode (metadata_id=false, ODBC default): pass through verbatim.
///   NULL → None (no filter); non-NULL → Some(as-is, app's wildcards carry core semantics).
///
/// Identifier mode (metadata_id=true):
///   NULL → HY009 (NullPointer error)
///   Quoted: strip surrounding `"`, collapse `""` → `"`, then escape `%`/`_`/`\` for core.
///   Unquoted: trim trailing blanks, uppercase, then escape `%`/`_`/`\` → `\%`/`\_`/`\\`.
///
/// In both modes, empty string passes through (core yields empty result per policy).
pub(crate) fn catalog_arg_to_pattern(
    arg: Option<&str>,
    metadata_id: bool,
) -> OdbcResult<Option<String>> {
    match (arg, metadata_id) {
        (None, true) => NullPointerSnafu.fail(),
        (None, false) => Ok(None),
        (Some(s), false) => Ok(Some(s.to_string())),
        (Some(s), true) => {
            if s.starts_with('"') && s.ends_with('"') && s.len() >= 2 {
                let inner = &s[1..s.len() - 1];
                let literal = inner.replace("\"\"", "\"");
                Ok(Some(escape_like_wildcards(&literal)))
            } else {
                let trimmed = s.trim_end().to_uppercase();
                Ok(Some(escape_like_wildcards(&trimmed)))
            }
        }
    }
}

/// Converts an ordinary-argument (OA) catalog name to a core search pattern.
///
/// ODBC forbids a search pattern in an ordinary argument, so in pattern mode the
/// name is matched literally: `%`, `_`, and `\` are escaped. The exact value `%`
/// stays a match-all pattern, as in the 3.x driver. NULL stays `None`.
///
/// Identifier mode behaves as [`catalog_arg_to_pattern`].
pub(crate) fn ordinary_catalog_arg_to_pattern(
    arg: Option<&str>,
    metadata_id: bool,
) -> OdbcResult<Option<String>> {
    if metadata_id {
        return catalog_arg_to_pattern(arg, true);
    }
    Ok(arg.map(|s| {
        if s == "%" {
            s.to_string()
        } else {
            escape_like_wildcards(s)
        }
    }))
}

/// Escapes `%`, `_`, and `\` in a literal identifier so the core treats it as an
/// exact-match pattern via `is_exact`.
pub(crate) fn escape_like_wildcards(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 4);
    for c in s.chars() {
        if c == ESCAPE_CHAR || c == '%' || c == '_' {
            out.push(ESCAPE_CHAR);
        }
        out.push(c);
    }
    out
}

/// Get the number of result columns
pub fn num_result_cols(
    statement_handle: sql::Handle,
    column_count_ptr: *mut sql::SmallInt,
) -> OdbcResult<()> {
    tracing::debug!("num_result_cols called");
    let guard = stmt_from_handle(statement_handle)?;
    let inner = guard.inner.lock();

    if inner.state.as_ref().is_async_executing() {
        return crate::api::error::AsyncInProgressSnafu.fail();
    }

    if inner.state.as_ref().is_need_data() {
        return crate::api::error::InvalidDuringDaeSnafu.fail();
    }

    let num_cols = match inner.state.as_ref() {
        StatementState::Prepared { schema } => schema.fields().len() as sql::SmallInt,
        StatementState::QueryExecuted { reader, .. } => {
            reader.schema().fields().len() as sql::SmallInt
        }
        StatementState::Fetching { record_batch, .. } => {
            record_batch.schema().fields().len() as sql::SmallInt
        }
        StatementState::DdlExecuted { .. } | StatementState::DmlExecuted { .. } => 0,
        _ => return StatementNotExecutedSnafu.fail(),
    };

    if column_count_ptr.is_null() {
        tracing::warn!("num_result_cols: null column_count_ptr");
        return crate::api::error::NullPointerSnafu.fail();
    }
    unsafe {
        std::ptr::write(column_count_ptr, num_cols);
    }
    Ok(())
}

/// Get the number of affected rows
pub fn row_count(statement_handle: sql::Handle, row_count_ptr: *mut sql::Len) -> OdbcResult<()> {
    tracing::debug!("row_count called");
    let guard = stmt_from_handle(statement_handle)?;
    let inner = guard.inner.lock();

    if inner.state.as_ref().is_need_data() {
        return crate::api::error::InvalidDuringDaeSnafu.fail();
    }

    let row_count = match inner.state.as_ref() {
        StatementState::QueryExecuted { rows_affected, .. }
        | StatementState::Fetching { rows_affected, .. } => rows_affected.unwrap_or(0) as sql::Len,
        StatementState::DmlExecuted { rows_affected, .. } => *rows_affected as sql::Len,
        StatementState::DdlExecuted { .. } => -1,
        _ => return StatementNotExecutedSnafu.fail(),
    };

    if row_count_ptr.is_null() {
        tracing::warn!("row_count: null row_count_ptr");
        return crate::api::error::NullPointerSnafu.fail();
    }
    unsafe {
        std::ptr::write(row_count_ptr, row_count);
    }
    Ok(())
}

/// Get a column attribute (SQLColAttribute / SQLColAttributes)
#[allow(clippy::too_many_arguments)]
pub fn col_attribute<E: OdbcEncoding>(
    statement_handle: sql::Handle,
    column_number: sql::USmallInt,
    field_identifier: sql::USmallInt,
    character_attribute_ptr: *mut E::Char,
    buffer_length: sql::SmallInt,
    string_length_ptr: *mut sql::SmallInt,
    numeric_attribute_ptr: *mut sql::Len,
    warnings: &mut Warnings,
) -> OdbcResult<()> {
    tracing::debug!(
        "col_attribute: column_number={}, field_identifier={}",
        column_number,
        field_identifier
    );
    let guard = stmt_from_handle(statement_handle)?;
    let inner = guard.inner.lock();

    if inner.state.as_ref().is_need_data() {
        return crate::api::error::InvalidDuringDaeSnafu.fail();
    }

    let schema = match inner.state.as_ref() {
        StatementState::Prepared { schema } => schema.clone(),
        StatementState::QueryExecuted { reader, .. } => reader.schema(),
        StatementState::Fetching { record_batch, .. } => record_batch.schema(),
        _ => return StatementNotExecutedSnafu.fail(),
    };

    let desc_field = DescField::try_from(field_identifier as i16)?;

    // SQL_DESC_COUNT / SQL_COLUMN_COUNT don't require a valid column number
    if matches!(desc_field, DescField::Count | DescField::ColumnCount) {
        write_numeric(numeric_attribute_ptr, schema.fields().len() as sql::Len);
        return Ok(());
    }

    // Validate column number (1-based)
    if column_number < 1 || (column_number as usize - 1) >= schema.fields().len() {
        return InvalidDescriptorIndexSnafu {
            number: column_number as sql::SmallInt,
        }
        .fail();
    }
    let column_index = (column_number - 1) as usize;
    let field = schema.field(column_index);
    let dbc = guard.conn()?;
    let numeric_settings = dbc.connection.lock().numeric_settings;

    match compute_ird_field(field, desc_field, &numeric_settings)? {
        IrdFieldValue::SmallInt(v) => write_numeric(numeric_attribute_ptr, v as sql::Len),
        IrdFieldValue::Integer(v) => write_numeric(numeric_attribute_ptr, v as sql::Len),
        IrdFieldValue::Len(v) => write_numeric(numeric_attribute_ptr, v),
        IrdFieldValue::Str(s) => {
            write_string_bytes::<E>(
                s,
                character_attribute_ptr,
                buffer_length,
                string_length_ptr,
                Some(warnings),
            );
        }
    }

    Ok(())
}

fn write_numeric(ptr: *mut sql::Len, value: sql::Len) {
    if !ptr.is_null() {
        unsafe { std::ptr::write(ptr, value) };
    }
}

/// Result of computing an IRD record field value from Arrow metadata.
///
/// Variants match the C type that `SQLGetDescField` writes for each IRD field
/// (per the ODBC spec table), so the descriptor path writes exactly the right
/// number of bytes.  `SQLColAttribute` widens everything to `SQLLEN`.
pub(crate) enum IrdFieldValue<'a> {
    SmallInt(sql::SmallInt),
    Integer(sql::Integer),
    Len(sql::Len),
    Str(&'a str),
}

pub(crate) fn compute_ird_name(field: &arrow::datatypes::Field) -> &str {
    field.name()
}

pub(crate) fn compute_ird_verbose_type(
    field: &arrow::datatypes::Field,
    numeric_settings: &crate::conversion::NumericSettings,
) -> OdbcResult<sql::SmallInt> {
    let t = verbose_sql_type_from_field(field, numeric_settings).context(ConversionSnafu)?;
    Ok(t.0)
}

pub(crate) fn compute_ird_concise_type(
    field: &arrow::datatypes::Field,
    numeric_settings: &crate::conversion::NumericSettings,
) -> OdbcResult<sql::SmallInt> {
    let t = sql_type_from_field(field, numeric_settings).context(ConversionSnafu)?;
    Ok(t.0)
}

pub(crate) fn compute_ird_nullable(field: &arrow::datatypes::Field) -> sql::SmallInt {
    match field.metadata().get("nullable") {
        Some(v) if v == "true" => sql::Nullability::NULLABLE.0,
        Some(_) => sql::Nullability::NO_NULLS.0,
        None => {
            if field.is_nullable() {
                sql::Nullability::NULLABLE.0
            } else {
                sql::Nullability::NO_NULLS.0
            }
        }
    }
}

pub(crate) fn compute_ird_precision(
    field: &arrow::datatypes::Field,
    numeric_settings: &crate::conversion::NumericSettings,
) -> OdbcResult<sql::SmallInt> {
    let v = precision_from_field(field, numeric_settings).context(ConversionSnafu)?;
    Ok(v as sql::SmallInt)
}

pub(crate) fn compute_ird_scale(
    field: &arrow::datatypes::Field,
    numeric_settings: &crate::conversion::NumericSettings,
) -> OdbcResult<sql::SmallInt> {
    decimal_digits_from_field(field, numeric_settings).context(ConversionSnafu)
}

pub(crate) fn compute_ird_octet_length(
    field: &arrow::datatypes::Field,
    numeric_settings: &crate::conversion::NumericSettings,
) -> OdbcResult<sql::Len> {
    octet_length_from_field(field, numeric_settings).context(ConversionSnafu)
}

/// Compute the value of an IRD record field from Arrow metadata.
/// Shared logic between `SQLColAttribute` and `SQLGetDescField(IRD)`.
pub(crate) fn compute_ird_field<'a>(
    field: &'a arrow::datatypes::Field,
    desc_field: DescField,
    numeric_settings: &crate::conversion::NumericSettings,
) -> OdbcResult<IrdFieldValue<'a>> {
    use IrdFieldValue::*;
    match desc_field {
        DescField::Type => Ok(SmallInt(compute_ird_verbose_type(field, numeric_settings)?)),
        DescField::ConciseType => Ok(SmallInt(compute_ird_concise_type(field, numeric_settings)?)),
        DescField::Nullable | DescField::ColumnNullable => {
            Ok(SmallInt(compute_ird_nullable(field)))
        }
        DescField::Precision | DescField::ColumnPrecision => {
            Ok(SmallInt(compute_ird_precision(field, numeric_settings)?))
        }
        DescField::Scale | DescField::ColumnScale => {
            Ok(SmallInt(compute_ird_scale(field, numeric_settings)?))
        }
        DescField::Length => {
            let v = column_size_from_field(field, numeric_settings).context(ConversionSnafu)?;
            Ok(Len(v as sql::Len))
        }
        DescField::OctetLength | DescField::ColumnLength => {
            Ok(Len(compute_ird_octet_length(field, numeric_settings)?))
        }
        DescField::DisplaySize => {
            let v = display_size_from_field(field, numeric_settings).context(ConversionSnafu)?;
            Ok(Len(v))
        }
        DescField::NumPrecRadix => {
            let v = num_prec_radix_from_field(field, numeric_settings).context(ConversionSnafu)?;
            Ok(Integer(v as sql::Integer))
        }
        DescField::Unsigned => {
            let v = is_unsigned_from_field(field, numeric_settings).context(ConversionSnafu)?;
            Ok(SmallInt(if v { 1 } else { 0 }))
        }
        DescField::CaseSensitive => {
            let v =
                is_case_sensitive_from_field(field, numeric_settings).context(ConversionSnafu)?;
            Ok(Integer(if v { 1 } else { 0 }))
        }
        DescField::Searchable => {
            let v = searchable_from_field(field, numeric_settings).context(ConversionSnafu)?;
            Ok(SmallInt(v as sql::SmallInt))
        }
        DescField::Updatable => Ok(SmallInt(2)), // SQL_ATTR_READWRITE_UNKNOWN
        DescField::AutoUniqueValue => Ok(Integer(0)), // SQL_FALSE
        DescField::FixedPrecScale => Ok(SmallInt(0)), // SQL_FALSE
        DescField::Unnamed => Ok(SmallInt(0)),   // SQL_NAMED
        DescField::Name | DescField::ColumnName | DescField::Label | DescField::BaseColumnName => {
            Ok(Str(compute_ird_name(field)))
        }
        DescField::TableName
        | DescField::BaseTableName
        | DescField::CatalogName
        | DescField::SchemaName => Ok(Str("")),
        DescField::TypeName => {
            let name = type_name_from_field(field, numeric_settings).context(ConversionSnafu)?;
            Ok(Str(name))
        }
        DescField::LocalTypeName => {
            let name =
                local_type_name_from_field(field, numeric_settings).context(ConversionSnafu)?;
            Ok(Str(name))
        }
        DescField::LiteralPrefix => {
            let v = literal_prefix_from_field(field, numeric_settings).context(ConversionSnafu)?;
            Ok(Str(v))
        }
        DescField::LiteralSuffix => {
            let v = literal_suffix_from_field(field, numeric_settings).context(ConversionSnafu)?;
            Ok(Str(v))
        }
        _ => crate::api::error::UnknownAttributeSnafu {
            attribute: desc_field as i32,
        }
        .fail(),
    }
}

/// Describe a column in the result set (SQLDescribeCol / SQLDescribeColW).
#[allow(clippy::too_many_arguments)]
pub fn describe_col<E: OdbcEncoding>(
    statement_handle: sql::Handle,
    column_number: sql::USmallInt,
    column_name: *mut E::Char,
    buffer_length: sql::SmallInt,
    name_length_ptr: *mut sql::SmallInt,
    data_type_ptr: *mut sql::SmallInt,
    column_size_ptr: *mut sql::ULen,
    decimal_digits_ptr: *mut sql::SmallInt,
    nullable_ptr: *mut sql::SmallInt,
    warnings: &mut Warnings,
) -> OdbcResult<()> {
    tracing::debug!("describe_col: column_number={column_number}");
    let guard = stmt_from_handle(statement_handle)?;
    let inner = guard.inner.lock();

    if inner.state.as_ref().is_need_data() {
        return crate::api::error::InvalidDuringDaeSnafu.fail();
    }

    let schema = match inner.state.as_ref() {
        StatementState::QueryExecuted { reader, .. } => reader.schema(),
        StatementState::Fetching { record_batch, .. } => record_batch.schema(),
        StatementState::Prepared { schema } => schema.clone(),
        _ => return StatementNotExecutedSnafu.fail(),
    };

    if column_number < 1 || (column_number as usize - 1) >= schema.fields().len() {
        return InvalidDescriptorIndexSnafu {
            number: column_number as sql::SmallInt,
        }
        .fail();
    }
    let col_idx = (column_number - 1) as usize;

    if buffer_length < 0 {
        return InvalidBufferLengthSnafu {
            length: buffer_length as i64,
        }
        .fail();
    }

    let field = schema.field(col_idx);
    let dbc = guard.conn()?;
    let numeric_settings = dbc.connection.lock().numeric_settings;

    let name = field.name();
    write_string_chars::<E>(
        name,
        column_name,
        buffer_length,
        name_length_ptr,
        Some(warnings),
    );

    if !data_type_ptr.is_null() {
        let sql_type = sql_type_from_field(field, &numeric_settings).context(ConversionSnafu)?;
        unsafe { std::ptr::write(data_type_ptr, sql_type.0 as sql::SmallInt) };
    }

    if !column_size_ptr.is_null() {
        let col_size = column_size_from_field(field, &numeric_settings).context(ConversionSnafu)?;
        unsafe { std::ptr::write(column_size_ptr, col_size) };
    }

    if !decimal_digits_ptr.is_null() {
        let digits =
            decimal_digits_from_field(field, &numeric_settings).context(ConversionSnafu)?;
        unsafe { std::ptr::write(decimal_digits_ptr, digits) };
    }

    if !nullable_ptr.is_null() {
        unsafe { std::ptr::write(nullable_ptr, compute_ird_nullable(field)) };
    }

    Ok(())
}

// =============================================================================
/// Render a semver package version as the ODBC `MM.mm.bbbb` string that
/// `SQLGetInfo(SQL_DRIVER_VER)` must return: major and minor zero-padded to two
/// digits and the build field to four (e.g. `4.0.0` -> `04.00.0000`).
pub(crate) fn zero_padded_driver_version(version: &str) -> String {
    fn leading_number(part: Option<&str>) -> u32 {
        part.and_then(|p| p.split(|c: char| !c.is_ascii_digit()).next())
            .and_then(|digits| digits.parse::<u32>().ok())
            .unwrap_or(0)
    }
    let mut parts = version.split('.');
    let major = leading_number(parts.next());
    let minor = leading_number(parts.next());
    let build = leading_number(parts.next());
    format!("{major:02}.{minor:02}.{build:04}")
}

// Tests
// =============================================================================

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::error::OdbcError;
    use crate::api::tracing_capture::capture_messages;

    #[test]
    fn api_exit_log_emits_exit_on_drop() {
        let captured = capture_messages(|| {
            let _exit = ApiExitLog("SQLAllocHandle");
        });
        assert!(
            captured.iter().any(|m| m == "SQLAllocHandle: exit"),
            "ApiExitLog drop must emit SQLAllocHandle: exit; captured = {captured:?}"
        );
    }

    // ---- config_setting_bool ----

    #[test]
    fn config_setting_bool_preserves_odbc_coercion_rules() {
        let cases = [
            (Some(config_setting::Value::BoolValue(true)), true),
            (Some(config_setting::Value::BoolValue(false)), false),
            (
                Some(config_setting::Value::StringValue("true".to_string())),
                true,
            ),
            (
                Some(config_setting::Value::StringValue("TRUE".to_string())),
                true,
            ),
            (
                Some(config_setting::Value::StringValue("True".to_string())),
                true,
            ),
            (
                Some(config_setting::Value::StringValue("false".to_string())),
                false,
            ),
            (
                Some(config_setting::Value::StringValue("FALSE".to_string())),
                false,
            ),
            (
                Some(config_setting::Value::StringValue("False".to_string())),
                false,
            ),
            (
                Some(config_setting::Value::StringValue("1".to_string())),
                false,
            ),
            (
                Some(config_setting::Value::StringValue("0".to_string())),
                false,
            ),
            (
                Some(config_setting::Value::StringValue("yes".to_string())),
                false,
            ),
            (
                Some(config_setting::Value::StringValue("on".to_string())),
                false,
            ),
            (
                Some(config_setting::Value::StringValue("off".to_string())),
                false,
            ),
            (Some(config_setting::Value::IntValue(1)), false),
            (Some(config_setting::Value::IntValue(0)), false),
            (Some(config_setting::Value::DoubleValue(1.0)), false),
            (None, false),
        ];

        for (value, expected) in cases {
            assert_eq!(config_setting_bool(&ConfigSetting { value }), expected);
        }
    }

    // ---- config_setting_u64 ----

    #[test]
    fn config_setting_u64_reads_native_int_value() {
        let setting = ConfigSetting {
            value: Some(config_setting::Value::IntValue(65280)),
        };
        assert_eq!(config_setting_u64(&setting), Some(65280));
    }

    #[test]
    fn config_setting_u64_falls_back_to_string_value() {
        let setting = ConfigSetting {
            value: Some(config_setting::Value::StringValue("65280".to_string())),
        };
        assert_eq!(config_setting_u64(&setting), Some(65280));
    }

    #[test]
    fn config_setting_u64_none_for_unparseable_string() {
        let setting = ConfigSetting {
            value: Some(config_setting::Value::StringValue(
                "not-a-number".to_string(),
            )),
        };
        assert_eq!(config_setting_u64(&setting), None);
    }

    #[test]
    fn config_setting_u64_none_for_empty_string() {
        let setting = ConfigSetting {
            value: Some(config_setting::Value::StringValue(String::new())),
        };
        assert_eq!(config_setting_u64(&setting), None);
    }

    #[test]
    fn config_setting_u64_none_for_negative_int_value() {
        let setting = ConfigSetting {
            value: Some(config_setting::Value::IntValue(-1)),
        };
        assert_eq!(config_setting_u64(&setting), None);
    }

    #[test]
    fn config_setting_u64_none_for_double_value() {
        let setting = ConfigSetting {
            value: Some(config_setting::Value::DoubleValue(65280.0)),
        };
        assert_eq!(config_setting_u64(&setting), None);
    }

    #[test]
    fn config_setting_u64_none_when_unset() {
        let setting = ConfigSetting { value: None };
        assert_eq!(config_setting_u64(&setting), None);
    }

    // ---- config_setting_string ----

    #[test]
    fn config_setting_string_reads_native_string_value() {
        let setting = ConfigSetting {
            value: Some(config_setting::Value::StringValue(
                "YYYY-MM-DD HH24:MI:SS.FF3 TZH:TZM".to_string(),
            )),
        };
        assert_eq!(
            config_setting_string(&setting),
            Some("YYYY-MM-DD HH24:MI:SS.FF3 TZH:TZM".to_string())
        );
    }

    #[test]
    fn config_setting_string_none_for_non_string_value() {
        let setting = ConfigSetting {
            value: Some(config_setting::Value::BoolValue(true)),
        };
        assert_eq!(config_setting_string(&setting), None);
    }

    #[test]
    fn config_setting_string_none_when_unset() {
        let setting = ConfigSetting { value: None };
        assert_eq!(config_setting_string(&setting), None);
    }

    // ---- process_catalog_arg: SQL_FALSE (pattern mode) ----

    #[test]
    fn catalog_arg_none_pattern_mode_returns_none() {
        assert_eq!(process_catalog_arg(None, false).unwrap(), None);
    }

    #[test]
    fn catalog_arg_some_pattern_mode_returns_unchanged() {
        assert_eq!(
            process_catalog_arg(Some("Hello World"), false).unwrap(),
            Some("Hello World".to_string())
        );
    }

    #[test]
    fn catalog_arg_pattern_mode_preserves_trailing_spaces() {
        assert_eq!(
            process_catalog_arg(Some("hello  "), false).unwrap(),
            Some("hello  ".to_string())
        );
    }

    #[test]
    fn catalog_arg_pattern_mode_preserves_leading_spaces() {
        assert_eq!(
            process_catalog_arg(Some("  hello"), false).unwrap(),
            Some("  hello".to_string())
        );
    }

    #[test]
    fn catalog_arg_empty_string_pattern_mode() {
        assert_eq!(
            process_catalog_arg(Some(""), false).unwrap(),
            Some("".to_string())
        );
    }

    // ---- process_catalog_arg: SQL_TRUE (identifier mode) ----

    #[test]
    fn catalog_arg_none_identifier_mode_returns_hy009() {
        let result = process_catalog_arg(None, true);
        assert!(matches!(result, Err(OdbcError::NullPointer { .. })));
    }

    #[test]
    fn catalog_arg_identifier_mode_uppercases() {
        assert_eq!(
            process_catalog_arg(Some("hello"), true).unwrap(),
            Some("HELLO".to_string())
        );
    }

    #[test]
    fn catalog_arg_identifier_mode_strips_trailing_spaces() {
        assert_eq!(
            process_catalog_arg(Some("  foo  "), true).unwrap(),
            Some("  FOO".to_string())
        );
    }

    #[test]
    fn catalog_arg_identifier_mode_preserves_leading_spaces() {
        assert_eq!(
            process_catalog_arg(Some("  hello"), true).unwrap(),
            Some("  HELLO".to_string())
        );
    }

    #[test]
    fn catalog_arg_empty_string_identifier_mode() {
        assert_eq!(
            process_catalog_arg(Some(""), true).unwrap(),
            Some("".to_string())
        );
    }

    #[test]
    fn catalog_arg_only_spaces_identifier_mode_strips_all() {
        assert_eq!(
            process_catalog_arg(Some("   "), true).unwrap(),
            Some("".to_string())
        );
    }

    #[test]
    fn catalog_arg_mixed_case_identifier_mode() {
        assert_eq!(
            process_catalog_arg(Some("MyTable"), true).unwrap(),
            Some("MYTABLE".to_string())
        );
    }

    // ---- process_catalog_arg: Unicode uppercasing ----

    #[test]
    fn catalog_arg_identifier_mode_uppercases_accented_latin() {
        // Basic Latin accented characters: é → É, ñ → Ñ
        assert_eq!(
            process_catalog_arg(Some("résumé"), true).unwrap(),
            Some("RÉSUMÉ".to_string())
        );
    }

    #[test]
    fn catalog_arg_identifier_mode_uppercases_german_sharp_s() {
        // ß has no single-char uppercase in Unicode — it maps to the two-char sequence "SS"
        assert_eq!(
            process_catalog_arg(Some("straße"), true).unwrap(),
            Some("STRASSE".to_string())
        );
    }

    #[test]
    fn catalog_arg_identifier_mode_uppercases_greek() {
        assert_eq!(
            process_catalog_arg(Some("ελληνικά"), true).unwrap(),
            Some("ΕΛΛΗΝΙΚΆ".to_string())
        );
    }

    #[test]
    fn catalog_arg_pattern_mode_preserves_unicode_unchanged() {
        // In pattern mode nothing should be transformed regardless of script
        assert_eq!(
            process_catalog_arg(Some("straße"), false).unwrap(),
            Some("straße".to_string())
        );
    }

    // ---- catalog_arg_to_pattern ----

    #[test]
    fn new_pattern_mode_none_returns_none() {
        assert_eq!(catalog_arg_to_pattern(None, false).unwrap(), None);
    }

    #[test]
    fn new_pattern_mode_passes_through_verbatim() {
        assert_eq!(
            catalog_arg_to_pattern(Some("hello%_world"), false).unwrap(),
            Some("hello%_world".to_string())
        );
    }

    #[test]
    fn new_identifier_mode_none_returns_hy009() {
        let result = catalog_arg_to_pattern(None, true);
        assert!(matches!(result, Err(OdbcError::NullPointer { .. })));
    }

    #[test]
    fn new_identifier_mode_unquoted_uppercases_and_escapes_wildcards() {
        assert_eq!(
            catalog_arg_to_pattern(Some("hello%world"), true).unwrap(),
            Some("HELLO\\%WORLD".to_string())
        );
    }

    #[test]
    fn new_identifier_mode_unquoted_trims_trailing() {
        assert_eq!(
            catalog_arg_to_pattern(Some("FOO  "), true).unwrap(),
            Some("FOO".to_string())
        );
    }

    #[test]
    fn new_identifier_mode_quoted_strips_quotes_and_escapes() {
        // "hello%world" → strip quotes → hello%world → escape → hello\%world
        assert_eq!(
            catalog_arg_to_pattern(Some("\"hello%world\""), true).unwrap(),
            Some("hello\\%world".to_string())
        );
    }

    #[test]
    fn new_identifier_mode_quoted_collapses_double_quotes() {
        // "he""llo" → strip outer → he""llo → collapse → he"llo → escape → he"llo
        assert_eq!(
            catalog_arg_to_pattern(Some("\"he\"\"llo\""), true).unwrap(),
            Some("he\"llo".to_string())
        );
    }

    #[test]
    fn new_identifier_mode_quoted_preserves_case() {
        // Quoted identifiers keep their case
        assert_eq!(
            catalog_arg_to_pattern(Some("\"MixedCase\""), true).unwrap(),
            Some("MixedCase".to_string())
        );
    }

    #[test]
    fn new_identifier_mode_unquoted_escapes_backslash() {
        assert_eq!(
            catalog_arg_to_pattern(Some("foo\\bar"), true).unwrap(),
            Some("FOO\\\\BAR".to_string())
        );
    }

    #[test]
    fn ordinary_catalog_pattern_mode_escapes_wildcards() {
        assert_eq!(
            ordinary_catalog_arg_to_pattern(Some("SQLCOLS_DB"), false).unwrap(),
            Some("SQLCOLS\\_DB".to_string())
        );
        assert_eq!(
            ordinary_catalog_arg_to_pattern(Some("SNOW%"), false).unwrap(),
            Some("SNOW\\%".to_string())
        );
        assert_eq!(
            ordinary_catalog_arg_to_pattern(Some("SQLCOLS\\_DB"), false).unwrap(),
            Some("SQLCOLS\\\\\\_DB".to_string())
        );
        assert_eq!(
            ordinary_catalog_arg_to_pattern(Some(""), false).unwrap(),
            Some(String::new())
        );
    }

    #[test]
    fn ordinary_catalog_pattern_mode_keeps_match_all_and_null() {
        assert_eq!(
            ordinary_catalog_arg_to_pattern(Some("%"), false).unwrap(),
            Some("%".to_string())
        );
        assert_eq!(ordinary_catalog_arg_to_pattern(None, false).unwrap(), None);
    }

    #[test]
    fn ordinary_catalog_identifier_mode_matches_catalog_arg_to_pattern() {
        for arg in ["sqlcols_db", "\"Mixed_Case\"", "%", "FOO  "] {
            assert_eq!(
                ordinary_catalog_arg_to_pattern(Some(arg), true).unwrap(),
                catalog_arg_to_pattern(Some(arg), true).unwrap(),
                "{arg}"
            );
        }
        assert!(matches!(
            ordinary_catalog_arg_to_pattern(None, true),
            Err(OdbcError::NullPointer { .. })
        ));
    }

    #[test]
    fn connection_context_catalog_with_underscore_is_escaped_for_exact_match() {
        let db = "SNOWFLAKE_SAMPLE_DATA";
        let escaped = escape_like_wildcards(db);
        assert_eq!(escaped, "SNOWFLAKE\\_SAMPLE\\_DATA");

        // resolve_null_catalog_to_connection_context returns the escaped form;
        // pattern mode passes it through unchanged to the core.
        let pattern = catalog_arg_to_pattern(Some(&escaped), false)
            .unwrap()
            .expect("pattern");
        assert_eq!(pattern, escaped);

        // Without escaping, the bare name would reach the core as a pattern containing
        // wildcards and is_exact() would fail, falling through to IN ACCOUNT.
        assert_eq!(
            catalog_arg_to_pattern(Some(db), false).unwrap(),
            Some(db.to_string())
        );
    }

    #[test]
    fn escape_like_wildcards_escapes_percent_and_backslash() {
        assert_eq!(escape_like_wildcards("DB%1"), "DB\\%1");
        assert_eq!(escape_like_wildcards("A\\B"), "A\\\\B");
    }

    #[test]
    fn zero_padded_driver_version_matches_legacy_mm_mm_bbbb_format() {
        // The reference driver reported SQL_DRIVER_VER as `MM.mm.bbbb`
        // (##.##.#### per the ODBC spec); the crate's semver is zero-padded to
        // match.
        assert_eq!(zero_padded_driver_version("4.0.0"), "04.00.0000");
        assert_eq!(zero_padded_driver_version("3.17.0"), "03.17.0000");
        assert_eq!(zero_padded_driver_version("12.34.5678"), "12.34.5678");
    }

    #[test]
    fn zero_padded_driver_version_ignores_prerelease_and_missing_fields() {
        // Pre-release / build metadata on a component contributes only its
        // leading digits, and absent components default to zero.
        assert_eq!(zero_padded_driver_version("4.0.0-rc1"), "04.00.0000");
        assert_eq!(zero_padded_driver_version("4.1.2+build.9"), "04.01.0002");
        assert_eq!(zero_padded_driver_version("4"), "04.00.0000");
        assert_eq!(zero_padded_driver_version(""), "00.00.0000");
    }
}
